//! Toss-owned range mapping. Upstream calamine remains the format parser.
use super::{CellValue, SheetData};
use crate::csv_input::CsvData;
use crate::xlsx_stream::XlsxSheet;
use calamine::{Data, Range};
use std::sync::Arc;

enum Values {
    Excel(Arc<Range<Data>>),
    Xlsx(Box<XlsxSheet>),
    Csv(Arc<CsvData>),
}

#[derive(Clone, Copy)]
pub(crate) enum RawCell<'a> {
    Text(&'a str),
    Typed(&'a Data),
}

impl Values {
    fn bounds(&self) -> Option<((u32, u32), (u32, u32))> {
        match self {
            Self::Excel(range) => range.start().zip(range.end()),
            Self::Xlsx(sheet) => sheet.bounds(),
            Self::Csv(data) => data.bounds(),
        }
    }

    fn get(&self, pos: (u32, u32)) -> Option<RawCell<'_>> {
        let value = match self {
            Self::Csv(data) => return data.get(pos.0 as usize, pos.1 as usize).map(RawCell::Text),
            Self::Excel(range) => range.get_value(pos)?,
            Self::Xlsx(sheet) => sheet.value(pos)?,
        };
        match value {
            Data::Empty => None,
            Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => Some(RawCell::Text(s)),
            other => Some(RawCell::Typed(other)),
        }
    }
}

/// Parsed values are retained and can be read one cell at a time.
/// This is not a streaming XLSX parser or a bound on calamine's allocations.
pub struct LazySheetData {
    values: Values,
    formulas: Option<Range<String>>,
    origin: (u32, u32),
    header_rows: usize,
    pub headers: Vec<String>,
    pub width: usize,
    pub height: usize,
    /// Absolute zero-based workbook coordinate of the first data cell.
    pub data_start: (u32, u32),
}

impl LazySheetData {
    pub fn from_range_with_formulas(range: Range<Data>, formulas: Option<Range<String>>) -> Self {
        Self::with_options(range, formulas, false)
    }
    pub fn with_options(
        range: Range<Data>,
        formulas: Option<Range<String>>,
        no_header: bool,
    ) -> Self {
        Self::with_shared(Arc::new(range), formulas, no_header)
    }
    pub fn with_shared(
        range: Arc<Range<Data>>,
        formulas: Option<Range<String>>,
        no_header: bool,
    ) -> Self {
        Self::from_values(Values::Excel(range), formulas, no_header)
    }

    pub(super) fn from_xlsx(sheet: XlsxSheet, no_header: bool) -> Self {
        Self::from_values(Values::Xlsx(Box::new(sheet)), None, no_header)
    }

    pub(super) fn format_headers(&mut self, workbook: &super::Workbook) {
        if self.header_rows == 0 {
            return;
        }
        let (row, start) = self.origin;
        for (col, header) in self.headers.iter_mut().enumerate() {
            let pos = (row, start + col as u32);
            if let Some(RawCell::Typed(value)) = self.values.get(pos) {
                *header = workbook.display_value(
                    row as usize,
                    pos.1 as usize,
                    &SheetData::datatype_to_cellvalue(value),
                );
            }
        }
    }

    pub(super) fn from_csv(data: Arc<CsvData>, no_header: bool) -> Self {
        Self::from_values(Values::Csv(data), None, no_header)
    }

    fn from_values(values: Values, formulas: Option<Range<String>>, no_header: bool) -> Self {
        // Include formula-only cells with missing cached values without expanding
        // or cloning the data range just to align its coordinate system.
        let bounds = [
            values.bounds(),
            formulas.as_ref().and_then(|f| f.start().zip(f.end())),
        ];
        let bounds: Vec<_> = bounds.into_iter().flatten().collect();
        let origin = bounds
            .iter()
            .map(|(a, _)| *a)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
            .unwrap_or((0, 0));
        let end = bounds
            .iter()
            .map(|(_, b)| *b)
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
            .unwrap_or(origin);
        let (total_height, width) = if bounds.is_empty() {
            (0, 0)
        } else {
            (
                (end.0 - origin.0) as usize + 1,
                (end.1 - origin.1) as usize + 1,
            )
        };
        let header_rows = usize::from(!no_header && total_height > 0);
        let headers = (0..width)
            .map(|c| {
                if header_rows == 0 {
                    column_name(origin.1 as usize + c)
                } else {
                    match values.get((origin.0, origin.1 + c as u32)) {
                        Some(RawCell::Text(text)) => text.to_owned(),
                        Some(RawCell::Typed(value)) => SheetData::cell_to_string(value),
                        None => String::new(),
                    }
                }
            })
            .collect();
        Self {
            values,
            formulas,
            origin,
            header_rows,
            headers,
            width,
            height: total_height.saturating_sub(header_rows),
            data_start: (origin.0 + header_rows as u32, origin.1),
        }
    }
    pub fn get_rows(
        &self,
        start: usize,
        count: usize,
    ) -> (Vec<Vec<CellValue>>, Vec<Vec<Option<String>>>) {
        let start = start.min(self.height);
        let end = start.saturating_add(count).min(self.height);
        let mut values = Vec::with_capacity(end - start);
        let mut formulas = Vec::with_capacity(end - start);
        for row in start..end {
            let mut cells = Vec::with_capacity(self.width);
            let mut expressions = Vec::with_capacity(self.width);
            for pos in self.row_positions(row) {
                cells.push(self.value_at(pos));
                expressions.push(self.formula_at(pos).map(str::to_owned));
            }
            values.push(cells);
            formulas.push(expressions);
        }
        (values, formulas)
    }
    pub fn to_sheet_data(self) -> SheetData {
        let (rows, formulas) = self.get_rows(0, self.height);
        SheetData {
            headers: self.headers,
            rows,
            formulas,
            width: self.width,
            height: self.height,
            data_start: self.data_start,
        }
    }

    pub(crate) fn data_start(&self) -> (usize, usize) {
        (self.data_start.0 as usize, self.data_start.1 as usize)
    }

    fn position(&self, row: usize, col: usize) -> (u32, u32) {
        (
            self.origin.0 + (row + self.header_rows) as u32,
            self.origin.1 + col as u32,
        )
    }

    fn row_positions(&self, row: usize) -> impl ExactSizeIterator<Item = (u32, u32)> + Clone {
        (0..self.width).map(move |col| self.position(row, col))
    }

    fn value_at(&self, pos: (u32, u32)) -> CellValue {
        match self.values.get(pos) {
            Some(RawCell::Text(text)) => CellValue::String(text.to_owned()),
            Some(RawCell::Typed(value)) => SheetData::datatype_to_cellvalue(value),
            None => CellValue::Empty,
        }
    }

    fn formula_at(&self, pos: (u32, u32)) -> Option<&str> {
        if let Values::Xlsx(sheet) = &self.values {
            return sheet.formula(pos);
        }
        self.formulas
            .as_ref()?
            .get_value(pos)
            .filter(|s| !s.is_empty())
            .map(String::as_str)
    }

    pub(crate) fn raw_cell(&self, row: usize, col: usize) -> Option<RawCell<'_>> {
        if row >= self.height || col >= self.width {
            return None;
        }
        self.values.get(self.position(row, col))
    }

    pub(crate) fn get_cell(&self, row: usize, col: usize) -> (Option<CellValue>, Option<&str>) {
        if row >= self.height || col >= self.width {
            return (None, None);
        }
        let pos = self.position(row, col);
        (Some(self.value_at(pos)), self.formula_at(pos))
    }

    // Formula-only cells can extend the sheet beyond the cached value range.
    pub(crate) fn raw_row(
        &self,
        row: usize,
    ) -> impl ExactSizeIterator<Item = Option<RawCell<'_>>> + Clone {
        self.row_positions(row).map(|pos| self.values.get(pos))
    }
}

pub fn column_name(mut index: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (index % 26) as u8) as char);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

#[cfg(test)]
mod sharing_tests {
    use super::*;
    #[test]
    fn csv_views_borrow_the_same_decoded_text() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/edge.csv");
        let data = Arc::new(crate::csv_input::read_with_encoding(&path, b',', None).unwrap());
        let first = LazySheetData::from_csv(data.clone(), false);
        let second = LazySheetData::from_csv(data.clone(), true);
        assert_eq!(Arc::strong_count(&data), 3);
        let Some(RawCell::Text(value)) = first.raw_cell(0, 0) else {
            panic!("missing field");
        };
        assert!(!value.is_empty());
        assert!(std::ptr::eq(value, data.get(1, 0).unwrap()));
        assert_eq!(second.height, first.height + 1);
    }

    #[test]
    fn excel_ranges_share_backing_storage_instead_of_cloning_cells() {
        let mut range = Range::new((0, 0), (1, 0));
        range.set_value((0, 0), Data::String("Header".into()));
        range.set_value((1, 0), Data::String("001".into()));
        let shared = Arc::new(range);
        let first = LazySheetData::with_shared(shared.clone(), None, false);
        let second = LazySheetData::with_shared(shared.clone(), None, true);
        let (Values::Excel(a), Values::Excel(b)) = (&first.values, &second.values) else {
            panic!("expected shared Excel ranges");
        };
        assert!(Arc::ptr_eq(a, b));
        assert_eq!(Arc::strong_count(&shared), 3);
        assert_eq!(first.get_rows(0, 1).0[0][0].to_raw_string(), "001");
        assert_eq!(second.height, 2);
    }
}
