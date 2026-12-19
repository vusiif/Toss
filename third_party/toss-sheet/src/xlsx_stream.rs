//! Collect bounded XLSX rows from the public calamine cell stream.
use anyhow::{Context, Result, bail};
use calamine::{Data, DataRef, Xlsx};
use std::collections::{HashMap, hash_map::Entry};
use std::io::{Read, Seek};
use std::sync::Arc;

mod rows;
pub(crate) use rows::XlsxSheet;
use rows::{Builder, Value};

const MAX_CELLS: usize = 4_000_000;
const MAX_TEXT: usize = 1024 * 1024;
// For short, mostly distinct labels the index can cost more than the text.
// Limit that overhead while still sharing long strings on large sheets.
const SHORT_TEXT_CACHE: usize = 4096;
const LONG_TEXT_BYTES: usize = 64;

#[derive(Default)]
pub(crate) struct ColorIndex(rows::Rows<u32>);

impl ColorIndex {
    pub(crate) fn get(&self, pos: (u32, u32)) -> usize {
        self.0.get(pos).copied().unwrap_or(0) as usize
    }
}

fn record_color(
    styles: &mut Builder<u32>,
    catalog: &crate::colors::Catalog,
    pos: (u32, u32),
    index: usize,
) {
    // Styled blanks have no value span. Validate them separately so they
    // neither enlarge the sheet nor wrap into a visible column.
    if valid_position(pos) && catalog.get(index) != catalog.get(0) {
        // The 2 MiB style part cannot contain u32::MAX entries. Preserve
        // the catalog's unknown-style fallback for oversized XML IDs.
        styles.push(pos, u32::try_from(index).unwrap_or(u32::MAX));
    }
}

fn valid_position(pos: (u32, u32)) -> bool {
    pos.0 < 1_048_576 && pos.1 < 16_384
}

/// Prepare display styles on demand without building a second data range.
pub(crate) fn collect_styles<R: Read + Seek>(
    book: &mut Xlsx<R>,
    name: &str,
    catalog: &crate::colors::Catalog,
) -> Result<ColorIndex> {
    let mut styles = Builder::new();
    let mut reader = book.worksheet_cells_reader(name)?;
    let mut count = 0;
    while let Some((cell, index)) = reader.next_cell_with_style_id()? {
        count += 1;
        if count > MAX_CELLS || text_len(cell.get_value()) > MAX_TEXT {
            bail!("worksheet style pass exceeds cell budget");
        }
        record_color(&mut styles, catalog, cell.get_position(), index);
    }
    Ok(ColorIndex(styles.finish()))
}
#[derive(Default)]
struct Span {
    start: Option<(u32, u32)>,
    end: (u32, u32),
}
impl Span {
    fn add(&mut self, pos: (u32, u32)) -> Result<()> {
        if !valid_position(pos) {
            bail!("invalid Excel cell coordinate");
        }
        let low = self
            .start
            .map(|p| (p.0.min(pos.0), p.1.min(pos.1)))
            .unwrap_or(pos);
        let high = (self.end.0.max(pos.0), self.end.1.max(pos.1));
        if u64::from(high.0 - low.0 + 1) * u64::from(high.1 - low.1 + 1) > MAX_CELLS as u64 {
            bail!("worksheet occupied rectangle exceeds 4 million cell budget");
        }
        self.start = Some(low);
        self.end = high;
        Ok(())
    }
}
fn text_len(value: &DataRef<'_>) -> usize {
    match value {
        DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.len(),
        DataRef::SharedString(s) => s.len(),
        _ => 0,
    }
}
type NumberStyles<'a> = (
    &'a crate::number_format::Catalog,
    &'a mut crate::number_format::StyleIndices,
);
pub(crate) fn load_formatted<R: Read + Seek>(
    book: &mut Xlsx<R>,
    name: &str,
    catalog: Option<&crate::colors::Catalog>,
    mut numeric: Option<NumberStyles<'_>>,
) -> Result<(XlsxSheet, ColorIndex)> {
    let mut colors = Builder::new();
    let mut span = Span::default();
    let mut values = Builder::new();
    {
        let mut reader = book
            .worksheet_cells_reader(name)
            .with_context(|| format!("cannot read worksheet {name}"))?;
        // Calamine borrows shared strings from the immutable workbook table.
        // Use slice identity during this pass so repeated long fields take
        // constant time. Only owned data survives the reader.
        let mut shared = HashMap::<*const str, Arc<Data>>::new();
        let mut visited = 0;
        while let Some((cell, style_index)) = reader
            .next_cell_with_style_id()
            .context("cannot read worksheet cell")?
        {
            visited += 1;
            if visited > MAX_CELLS {
                bail!("worksheet cell count budget exceeded");
            }
            if let Some(catalog) = catalog {
                record_color(&mut colors, catalog, cell.get_position(), style_index);
            }
            let value = cell.get_value();
            if let Some((formats, indices)) = numeric.as_mut()
                && matches!(value, DataRef::Int(_) | DataRef::Float(_))
            {
                indices.insert(
                    cell.get_position(),
                    if formats.needs_index(style_index) {
                        style_index
                    } else {
                        0
                    },
                );
            }
            if text_len(value) > MAX_TEXT {
                bail!("worksheet cell text exceeds 1 MiB budget");
            }
            if matches!(value, DataRef::Empty) {
                continue;
            }
            let pos = cell.get_position();
            span.add(pos)?;
            let value = match value {
                DataRef::SharedString(text) => {
                    let cache = text.len() >= LONG_TEXT_BYTES || shared.len() < SHORT_TEXT_CACHE;
                    match shared.entry(std::ptr::from_ref(*text)) {
                        Entry::Occupied(entry) => Value::Shared(Arc::clone(entry.get())),
                        Entry::Vacant(entry) if cache => {
                            let value = Arc::new(Data::String((*text).to_owned()));
                            entry.insert(Arc::clone(&value));
                            Value::Shared(value)
                        }
                        Entry::Vacant(_) => Value::Owned(Data::String((*text).to_owned())),
                    }
                }
                other => Value::Owned(Data::from(other.clone())),
            };
            values.push(pos, value);
        }
    }
    let values = values.finish();
    let mut formulas = Builder::new();
    {
        let mut reader = book
            .worksheet_cells_reader(name)
            .with_context(|| format!("cannot read worksheet formulas {name}"))?;
        let mut visited = 0;
        while let Some(cell) = reader
            .next_formula()
            .context("cannot read worksheet formula")?
        {
            visited += 1;
            if visited > MAX_CELLS {
                bail!("worksheet formula cell count budget exceeded");
            }
            let value = cell.get_value();
            if value.len() > MAX_TEXT {
                bail!("worksheet formula exceeds 1 MiB budget");
            }
            if value.is_empty() {
                continue;
            }
            let pos = cell.get_position();
            span.add(pos)?;
            formulas.push(pos, Box::<str>::from(value.as_str()));
        }
    }
    Ok((
        XlsxSheet {
            bounds: span.start.map(|low| (low, span.end)),
            values,
            formulas: formulas.finish(),
        },
        ColorIndex(colors.finish()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn shared_text_survives_the_reader_and_formula_only_edges_extend_bounds() {
        use calamine::Reader;
        use std::io::{Cursor, Write};

        let payload = "note".repeat(1024);
        let strings = format!("<sst><si><t>{payload}</t></si></sst>");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, xml) in [
            (
                "_rels/.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="urn:test"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/sharedStrings.xml", &strings),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData>
                <row r="5"><c r="D5" t="s"><v>0</v></c><c r="G5" t="s"><v>0</v></c></row>
                <row r="400"><c r="FAN400"><f>1+2</f></c></row>
            </sheetData></worksheet>"#,
            ),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        let mut book = Xlsx::new(zip.finish().unwrap()).unwrap();
        let (sheet, _) = load_formatted(&mut book, "Data", None, None).unwrap();
        drop(book);
        assert_eq!(sheet.bounds(), Some(((4, 3), (399, 4095))));
        let left = sheet.value((4, 3)).unwrap();
        assert_eq!(left, &Data::String(payload));
        assert!(std::ptr::eq(left, sheet.value((4, 6)).unwrap()));
        assert!(sheet.value((4, 4)).is_none());
        assert!(sheet.value((399, 4095)).is_none());
        assert_eq!(sheet.formula((399, 4095)), Some("1+2"));
    }

    #[test]
    fn color_index_handles_gaps_revisited_cells_and_out_of_range_blanks() {
        let catalog =
            crate::colors::Catalog::load(include_bytes!("../tests/fixtures/colors.xlsx")).unwrap();
        let mut styles = Builder::new();
        for (pos, index) in [
            ((1_048_575, 16_383), 6),
            ((1, 1), 6),
            ((1, 3), 1),
            ((1, 3), 6),
            ((1, 65_538), 6),
            ((u32::MAX, 2), 6),
            ((1, 4), 0),
        ] {
            record_color(&mut styles, &catalog, pos, index);
        }
        let colors = ColorIndex(styles.finish());
        assert_eq!(colors.get((1_048_575, 16_383)), 6);
        assert_eq!(colors.get((1, 1)), 6);
        assert_eq!(colors.get((1, 2)), 0);
        assert_eq!(colors.get((1, 3)), 6);
        assert_eq!(colors.get((1, 4)), 0);
        assert_eq!(colors.get((u32::MAX, 2)), 0);
    }

    #[test]
    fn span_checks_cover_values_and_formulas() {
        let mut span = Span::default();
        span.add((0, 0)).unwrap();
        assert!(span.add((400000, 9)).is_err());
        for file in [
            "stream-large-value-rectangle.xlsx",
            "stream-large-formula-rectangle.xlsx",
            "stream-long-cell.xlsx",
        ] {
            let p = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(file);
            let mut workbook = crate::workbook::Workbook::open(p).unwrap();
            let error = workbook
                .load_sheet_lazy("Data")
                .err()
                .expect("must reject invalid worksheet data");
            assert!(
                error.to_string().contains(if file.contains("long-cell") {
                    "text exceeds"
                } else {
                    "rectangle exceeds"
                }),
                "{error:#}"
            );
        }
    }
    #[test]
    fn out_of_order_cells_keep_their_coordinates() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stream-unordered.xlsx");
        let mut book = crate::workbook::Workbook::open(p).unwrap();
        let data = book.load_sheet("Data").unwrap();
        assert_eq!(data.rows[0][0].to_raw_string(), "Alpha");
        assert_eq!(data.rows[1][0].to_raw_string(), "Beta");
    }
}
