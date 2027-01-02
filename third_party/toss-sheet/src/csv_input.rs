//! Bounded, strictly decoded CSV/TSV input; no type inference.
use anyhow::{Context, Result, bail};
use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};
use std::{
    fs::File,
    io::{Read, Seek},
    path::Path,
};
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CELLS: usize = 2_000_000;
const MAX_ROWS: usize = 250_000;
const MAX_FIELD: usize = 1024 * 1024;
const _: () = assert!(MAX_BYTES + 1 < u32::MAX as u64);

/// Keep the unescaped text once per record. A single growing string for the
/// whole file would temporarily duplicate large payloads during reallocation.
#[derive(Debug)]
struct CsvRow {
    text: Box<str>,
    fields: std::ops::Range<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct CsvData {
    rows: Vec<CsvRow>,
    // Exclusive UTF-8 byte offsets relative to each row. The decoded file
    // limit is smaller than u32::MAX, including the overflow probe byte.
    field_ends: Vec<u32>,
    width: usize,
    pub(crate) unclosed_quote: bool,
}

impl CsvData {
    pub(crate) fn bounds(&self) -> Option<((u32, u32), (u32, u32))> {
        Some((
            (0, 0),
            (
                self.rows.len().checked_sub(1)? as u32,
                self.width.checked_sub(1)? as u32,
            ),
        ))
    }

    pub(crate) fn get(&self, row: usize, col: usize) -> Option<&str> {
        let row = self.rows.get(row)?;
        let ends = &self.field_ends[row.fields.clone()];
        // Equal offsets are an explicit empty field. Missing columns have
        // no entry and must remain null when exported to JSON.
        let end = *ends.get(col)? as usize;
        let start = if col == 0 { 0 } else { ends[col - 1] as usize };
        Some(&row.text[start..end])
    }

    fn push_blanks(&mut self, count: usize) -> Result<()> {
        let rows = self
            .rows
            .len()
            .checked_add(count)
            .context("CSV row count overflow")?;
        self.width = self.width.max(1);
        check_shape(rows, self.width)?;
        for _ in 0..count {
            let start = self.field_ends.len();
            self.field_ends.push(0);
            self.rows.push(CsvRow {
                text: Box::default(),
                fields: start..start + 1,
            });
        }
        Ok(())
    }

    fn push_record(&mut self, record: &csv::StringRecord) -> Result<()> {
        self.width = self.width.max(record.len());
        check_shape(self.rows.len() + 1, self.width)?;
        let start = self.field_ends.len();
        let mut end = 0;
        for field in record {
            if field.contains('\0') {
                bail!(
                    "CSV contains NUL text; a UTF-16 file without BOM needs explicit --encoding utf-16le or utf-16be"
                );
            }
            if field.len() > MAX_FIELD {
                bail!("CSV field exceeds 1 MiB");
            }
            end += field.len();
            self.field_ends.push(end as u32);
        }
        self.rows.push(CsvRow {
            text: record.as_slice().into(),
            fields: start..self.field_ends.len(),
        });
        Ok(())
    }
}

pub fn read_with_encoding(path: &Path, delimiter: u8, requested: Option<&str>) -> Result<CsvData> {
    if matches!(delimiter, 0 | b'\n' | b'\r' | b'"') {
        bail!("invalid CSV delimiter");
    }
    let mut file = crate::admission::open_regular(path).context("cannot open CSV")?;
    if file.metadata()?.len() > MAX_BYTES {
        bail!("CSV input exceeds the 64 MiB limit");
    }
    let mut head = Vec::new();
    Read::by_ref(&mut file).take(4).read_to_end(&mut head)?;
    if head.starts_with(&[0xff, 0xfe, 0, 0]) || head.starts_with(&[0, 0, 0xfe, 0xff]) {
        bail!("UTF-32 CSV is unsupported");
    }
    let bom = if head.starts_with(&[0xff, 0xfe]) {
        Some((UTF_16LE, 2))
    } else if head.starts_with(&[0xfe, 0xff]) {
        Some((UTF_16BE, 2))
    } else if head.starts_with(&[0xef, 0xbb, 0xbf]) {
        Some((UTF_8, 3))
    } else {
        None
    };
    let explicit = match requested {
        None | Some("auto") => None,
        Some("utf-8") => Some(UTF_8),
        Some("utf-16le") => Some(UTF_16LE),
        Some("utf-16be") => Some(UTF_16BE),
        Some("gb18030") | Some("gbk") => Some(GB18030),
        Some(_) => bail!("encoding must be auto, utf-8, utf-16le, utf-16be, gb18030 or gbk"),
    };
    if let (Some(explicit), Some((marked, _))) = (explicit, bom)
        && explicit != marked
    {
        bail!("CSV BOM conflicts with the requested encoding");
    }
    let encoding = explicit.or(bom.map(|(e, _)| e)).unwrap_or(UTF_8);
    let result = parse_file(&mut file, delimiter, encoding, bom.map_or(0, |(_, n)| n));
    if explicit.is_none()
        && bom.is_none()
        && let Err(error) = &result
        && error.chain().any(|e| {
            e.downcast_ref::<csv::Error>()
                .is_some_and(|e| matches!(e.kind(), csv::ErrorKind::Utf8 { .. }))
        })
    {
        let range = parse_file(&mut file, delimiter, GB18030, 0).context(
            "CSV is neither valid UTF-8 nor strict GB18030; specify --encoding if known",
        )?;
        eprintln!(
            "CSV encoding inferred as GB18030 (UTF-8 invalid); use --encoding to choose explicitly"
        );
        return Ok(range);
    }
    result
}
fn parse_file(
    file: &mut File,
    delimiter: u8,
    encoding: &'static Encoding,
    bom_len: usize,
) -> Result<CsvData> {
    file.rewind()?;
    let mut raw = Read::by_ref(file).take(MAX_BYTES + 1);
    let result = if encoding == UTF_8 {
        parse(&mut raw, delimiter)
    } else {
        let mut bom = [0; 3];
        raw.read_exact(&mut bom[..bom_len])?;
        let mut decoded = crate::csv_encoding::Decoded::new(&mut raw, encoding).take(MAX_BYTES + 1);
        let result = parse(&mut decoded, delimiter);
        if decoded.limit() == 0 {
            bail!("decoded CSV exceeds the 64 MiB UTF-8 limit");
        }
        result
    };
    if raw.limit() == 0 {
        bail!("CSV grew beyond the 64 MiB input limit");
    }
    result
}

fn parse(mut source: impl Read, delimiter: u8) -> Result<CsvData> {
    // csv-core recognizes the initial BOM only when its three bytes arrive
    // together with a following byte (a BOM-only chunk looks like EOF).
    // Coalesce just this prefix, even for short/chunked readers.
    let mut head = Vec::with_capacity(4);
    source.by_ref().take(4).read_to_end(&mut head)?;
    let source = std::io::Cursor::new(head).chain(source);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .buffer_capacity(8192)
        .from_reader(RecordPrefixes::new(source, delimiter));
    let mut data = CsvData::default();
    let mut record = csv::StringRecord::new();
    loop {
        let start = reader.position().byte();
        reader.get_mut().mark(start);
        let present = reader
            .read_record(&mut record)
            .context("invalid UTF-8 or CSV record")?;
        let blanks = reader.get_ref().prefix.blanks;
        if blanks > 0 {
            data.push_blanks(blanks)?;
        }
        if !present {
            break;
        }
        data.push_record(&record)?;
    }
    data.unclosed_quote = reader.get_ref().unclosed_quote;
    Ok(data)
}
fn check_shape(rows: usize, width: usize) -> Result<()> {
    if rows > MAX_ROWS || rows.checked_mul(width).is_none_or(|n| n > MAX_CELLS) {
        bail!("CSV row/cell budget exceeded");
    }
    Ok(())
}

// Count blank records at boundaries supplied by csv::Reader. Keep its latest
// input chunk because it can read ahead across many records in one Read call.
struct RecordPrefixes<R> {
    inner: R,
    chunk: Vec<u8>,
    chunk_start: u64,
    total: u64,
    prefix: Prefix,
    delimiter: u8,
    quote: QuoteState,
    quote_start: usize,
    unclosed_quote: bool,
}
impl<R> RecordPrefixes<R> {
    fn new(inner: R, delimiter: u8) -> Self {
        Self {
            inner,
            chunk: Vec::new(),
            chunk_start: 0,
            total: 0,
            prefix: Prefix::new(false, true),
            delimiter,
            quote: QuoteState::FieldStart,
            quote_start: 0,
            unclosed_quote: false,
        }
    }
    fn mark(&mut self, at: u64) {
        let previous_cr = at
            .checked_sub(1)
            .and_then(|p| p.checked_sub(self.chunk_start))
            .and_then(|i| self.chunk.get(i as usize))
            .is_some_and(|b| *b == b'\r');
        self.prefix = Prefix::new(previous_cr, at == 0);
        let start = at.checked_sub(self.chunk_start).map(|i| i as usize);
        self.quote = QuoteState::FieldStart;
        self.quote_start = start.unwrap_or(0);
        if let Some(bytes) = start.and_then(|i| self.chunk.get(i..)) {
            self.prefix.scan(bytes);
        }
    }
}
impl<R: Read> Read for RecordPrefixes<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(out)?;
        // csv::Reader refills only after consuming this chunk. Inspect the
        // part belonging to the current record, skipping completed records.
        let bytes = self.chunk.get(self.quote_start..).unwrap_or_default();
        let record = if self.chunk_start == 0 && self.quote_start == 0 {
            bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
        } else {
            bytes
        };
        self.quote.scan(record, self.delimiter);
        if n == 0 {
            self.unclosed_quote |= matches!(self.quote, QuoteState::Quoted);
            self.quote_start = self.chunk.len();
            return Ok(0);
        }
        let input = &out[..n];
        self.prefix.scan(input);
        self.chunk_start = self.total;
        self.total += n as u64;
        self.quote_start = 0;
        self.chunk.clear();
        self.chunk.extend_from_slice(input);
        Ok(n)
    }
}
// csv-core accepts EOF inside a quoted field. Track just the quoting state
// on the same decoded stream so that recovery can be reported to the user.
enum QuoteState {
    FieldStart,
    Unquoted,
    Quoted,
    AfterQuote,
}

impl QuoteState {
    fn scan(&mut self, input: &[u8], delimiter: u8) {
        use QuoteState::*;
        if !input.contains(&b'"') {
            if !matches!(self, Quoted)
                && let Some(&last) = input.last()
            {
                *self = if matches!(last, b'\r' | b'\n') || last == delimiter {
                    FieldStart
                } else {
                    Unquoted
                };
            }
            return;
        }
        for &byte in input {
            *self = match (&*self, byte) {
                (FieldStart | AfterQuote, b'"') => Quoted,
                (Quoted, b'"') => AfterQuote,
                (Quoted, _) => Quoted,
                (_, b'\r' | b'\n') => FieldStart,
                (_, byte) if byte == delimiter => FieldStart,
                _ => Unquoted,
            };
        }
    }
}

struct Prefix {
    active: bool,
    blanks: usize,
    skip_lf: bool,
    bom: Option<usize>,
}
impl Prefix {
    fn new(skip_lf: bool, first: bool) -> Self {
        Self {
            active: true,
            blanks: 0,
            skip_lf,
            bom: first.then_some(0),
        }
    }
    fn scan(&mut self, input: &[u8]) {
        if !self.active {
            return;
        }
        for &b in input {
            if let Some(matched) = self.bom {
                if b == [0xEF, 0xBB, 0xBF][matched] {
                    self.bom = (matched < 2).then_some(matched + 1);
                    continue;
                }
                self.bom = None;
                if matched != 0 {
                    self.active = false;
                    break;
                }
            }
            if self.skip_lf {
                self.skip_lf = false;
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\r' => {
                    self.blanks += 1;
                    self.skip_lf = true;
                }
                b'\n' => self.blanks += 1,
                _ => {
                    self.active = false;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn read_chunked(input: &[u8], chunk: usize, delimiter: u8) -> CsvData {
        struct Chunks<'a> {
            data: &'a [u8],
            chunk: usize,
        }
        impl Read for Chunks<'_> {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                let n = out.len().min(self.chunk).min(self.data.len());
                out[..n].copy_from_slice(&self.data[..n]);
                self.data = &self.data[n..];
                Ok(n)
            }
        }
        parse(Chunks { data: input, chunk }, delimiter).unwrap()
    }

    fn rows(input: &[u8], chunk: usize) -> Vec<Vec<String>> {
        let data = read_chunked(input, chunk, b',');
        (0..data.rows.len())
            .map(|row| {
                (0..data.width)
                    .map(|col| data.get(row, col).unwrap_or("<pad>").to_owned())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn unclosed_quotes_respect_csv_syntax_across_chunks() {
        let cases: &[(&[u8], u8, bool)] = &[
            (b"key,note\nfirst,\"open\nsecond,data\n", b',', true),
            (b"\xef\xbb\xbf\"open", b',', true),
            (b"first\t\"open", b'\t', true),
            (b"\"escaped\"\"", b',', true),
            (b"\"escaped\"\"\"", b',', false),
            (b"\r\nfirst,\"a\r\nb\"\r\n", b',', false),
            (b"first,a\"b\r\nsecond,\"complete\"", b',', false),
            (b"\"closed\"suffix\"literal", b',', false),
            (b"\"closed\"suffix,\"open", b',', true),
        ];
        for &(input, delimiter, unclosed) in cases {
            for chunk in [1, 2, 3, 7, 8192] {
                assert_eq!(
                    read_chunked(input, chunk, delimiter).unclosed_quote,
                    unclosed,
                    "{input:?}, chunk={chunk}"
                );
            }
        }
    }

    #[test]
    fn eof_quote_warning_tracks_the_final_record_through_refills() {
        let mut input = b"prior,\"complete\"\r\n".repeat(600);
        input.extend(b"last,\"open\r\n");
        input.extend(vec![b'x'; 20_000]);
        assert!(read_chunked(&input, 8192, b',').unclosed_quote);
        input.push(b'"');
        assert!(!read_chunked(&input, 8192, b',').unclosed_quote);
    }

    #[test]
    fn late_width_growth_does_not_allocate_padding_or_merge_empty_fields() {
        let data = parse(Cursor::new("中\n\n,😀,,\nlast\n"), b',').unwrap();
        assert_eq!(data.bounds(), Some(((0, 0), (3, 3))));
        assert_eq!(data.field_ends, [3, 0, 0, 4, 4, 4, 4]);
        assert_eq!(&*data.rows[2].text, "😀");
        assert_eq!(data.get(0, 0), Some("中"));
        assert_eq!(data.get(1, 0), Some(""));
        assert_eq!(data.get(1, 1), None);
        assert_eq!(data.get(2, 1), Some("😀"));
        assert_eq!(data.get(2, 3), Some(""));
        assert_eq!(data.get(3, 0), Some("last"));
        assert_eq!(data.get(3, usize::MAX), None);
        assert_eq!(data.get(usize::MAX, 0), None);
    }

    #[test]
    fn missing_fields_still_count_towards_the_rectangular_budget() {
        let mut data = CsvData::default();
        data.push_blanks(199_999).unwrap();
        data.push_record(&csv::StringRecord::from(vec![""; 10]))
            .unwrap();
        assert_eq!(data.bounds(), Some(((0, 0), (199_999, 9))));
        assert_eq!(data.field_ends.len(), 200_009);
        assert!(
            data.push_blanks(1)
                .unwrap_err()
                .to_string()
                .contains("row/cell budget")
        );
        let mut data = CsvData::default();
        data.push_blanks(200_000).unwrap();
        assert!(
            data.push_record(&csv::StringRecord::from(vec![""; 10]))
                .unwrap_err()
                .to_string()
                .contains("row/cell budget")
        );
    }

    #[test]
    fn empty_records_crlf_quotes_bom_and_chunk_boundaries() {
        let cases: &[(&[u8], &[&str])] = &[
            (b"", &[]),
            (b"\n\n", &["", ""]),
            (b"foo\n\n", &["foo", ""]),
            (b"foo\r\n", &["foo"]),
            (b"\r\nfoo\r\n\r\n", &["", "foo", ""]),
            (b"foo\r\rbar\r", &["foo", "", "bar"]),
            (b"\n\"one\n\ntwo\"\n\n", &["", "one\n\ntwo", ""]),
            (b"\xEF\xBB\xBF\nfoo\n\n", &["", "foo", ""]),
            (b"foo\n\xEF\xBB\xBFbar\n", &["foo", "\u{feff}bar"]),
        ];
        for &(input, expected) in cases {
            for chunk in [1, 2, 3, 7, 8192] {
                let actual = rows(input, chunk);
                assert_eq!(
                    actual,
                    expected
                        .iter()
                        .map(|s| vec![s.to_string()])
                        .collect::<Vec<_>>(),
                    "{input:?}, chunk={chunk}"
                );
            }
        }
    }
    #[test]
    fn multiline_fields_and_blank_rows_share_rectangular_bounds() {
        let actual = rows(b"a,b\r\n\r\n1,\"two\r\n\r\nlines\"\r\n\r\n", 1);
        assert_eq!(
            actual,
            vec![
                vec!["a", "b"],
                vec!["", "<pad>"],
                vec!["1", "two\r\n\r\nlines"],
                vec!["", "<pad>"]
            ]
        );
    }
    #[test]
    fn long_record_does_not_lose_prefix_and_empty_rows_are_budgeted() {
        let mut input = b"\n\n".to_vec();
        input.extend(vec![b'x'; 20000]);
        input.extend(b"\r\n\r\n");
        let actual = rows(&input, 8192);
        assert_eq!(actual.len(), 4);
        assert_eq!(actual[2][0].len(), 20000);
        let err = parse(Cursor::new(vec![b'\n'; MAX_ROWS + 1]), b',')
            .expect_err("must reject blank-row excess");
        assert!(err.to_string().contains("row/cell budget"));
    }
}
