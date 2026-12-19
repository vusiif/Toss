//! Toss-owned serializers: escaping and write errors are handled by libraries.
use crate::workbook::{CellValue, LazySheetData, SheetData};
use anyhow::Result;
use calamine::Data;
use serde::{Serialize, Serializer};
use std::borrow::Cow;
use std::io::Write;
struct Cell<'a>(&'a CellValue);
impl Serialize for Cell<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            CellValue::Empty => s.serialize_none(),
            CellValue::Int(v) => s.serialize_i64(*v),
            CellValue::Float(v) if v.is_finite() => s.serialize_f64(*v),
            CellValue::Float(_) => s.serialize_none(),
            CellValue::Bool(v) => s.serialize_bool(*v),
            CellValue::String(v) => s.serialize_str(v),
            value => s.serialize_str(&value.to_raw_string()),
        }
    }
}
struct ParsedCell<'a>(Option<&'a Data>);
impl Serialize for ParsedCell<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            None | Some(Data::Empty) => s.serialize_none(),
            Some(Data::String(value) | Data::DateTimeIso(value) | Data::DurationIso(value)) => {
                s.serialize_str(value)
            }
            Some(value) => Cell(&SheetData::datatype_to_cellvalue(value)).serialize(s),
        }
    }
}

// Serialize borrows its input. Clone only the iterator state, never the cells.
struct Sequence<I>(I);
impl<I: Clone + ExactSizeIterator<Item: Serialize>> Serialize for Sequence<I> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.0.clone())
    }
}
#[derive(Serialize)]
struct Document<'a, T> {
    sheet: &'a str,
    rows: usize,
    columns: usize,
    headers: &'a [String],
    data: T,
}
pub fn json(writer: impl Write, data: &SheetData, sheet: &str) -> Result<()> {
    let rows = data.rows.iter().map(|row| Sequence(row.iter().map(Cell)));
    write_json(
        writer,
        Document {
            sheet,
            rows: data.height,
            columns: data.width,
            headers: &data.headers,
            data: Sequence(rows),
        },
    )
}

/// Write JSON directly from the parsed ranges, preserving cached value types.
pub fn json_parsed(writer: impl Write, data: &LazySheetData, sheet: &str) -> Result<()> {
    let rows = (0..data.height).map(|row| Sequence(data.raw_row(row).map(ParsedCell)));
    write_json(
        writer,
        Document {
            sheet,
            rows: data.height,
            columns: data.width,
            headers: &data.headers,
            data: Sequence(rows),
        },
    )
}

fn write_json(mut writer: impl Write, document: Document<'_, impl Serialize>) -> Result<()> {
    serde_json::to_writer(&mut writer, &document)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}
pub fn csv(writer: impl Write, data: &SheetData) -> Result<()> {
    let rows = data
        .rows
        .iter()
        .map(|row| row.iter().map(CellValue::to_raw_string));
    write_csv(writer, &data.headers, rows)
}

/// Write CSV directly from the parsed ranges without copying text fields.
pub fn csv_parsed(writer: impl Write, data: &LazySheetData) -> Result<()> {
    let rows = (0..data.height).map(|row| data.raw_row(row).map(csv_field));
    write_csv(writer, &data.headers, rows)
}

fn csv_field(value: Option<&Data>) -> Cow<'_, [u8]> {
    match value {
        None | Some(Data::Empty) => Cow::Borrowed(b""),
        Some(Data::String(value) | Data::DateTimeIso(value) | Data::DurationIso(value)) => {
            Cow::Borrowed(value.as_bytes())
        }
        Some(value) => Cow::Owned(
            SheetData::datatype_to_cellvalue(value)
                .to_raw_string()
                .into_bytes(),
        ),
    }
}

fn write_csv<R: IntoIterator<Item: AsRef<[u8]>>>(
    mut writer: impl Write,
    headers: &[String],
    rows: impl ExactSizeIterator<Item = R>,
) -> Result<()> {
    if headers.is_empty() && rows.len() == 0 {
        // A zero-column sheet must not become one empty CSV field.
        writer.flush()?;
        return Ok(());
    }
    let mut writer = csv::WriterBuilder::new().from_writer(writer);
    writer.write_record(headers)?;
    for row in rows {
        writer.write_record(row)?;
    }
    writer.flush()?;
    Ok(())
}
