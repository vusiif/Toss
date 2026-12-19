//! Test-only experiment for large logs. No file associations or CLI changes.
use encoding_rs::{DecoderResult, Encoding, UTF_16BE, UTF_16LE};
use std::io::{self, Read, Seek, SeekFrom};

pub const BLOCK: usize = 64 * 1024;
const PREVIEW_BYTES: usize = 16 * 1024;
const MAX_RESULTS: usize = 4096;

/// Capture the byte limit once so an active writer cannot prolong the scan.
pub struct Log<R> {
    input: R,
    encoding: &'static Encoding,
    start: u64,
    end: u64,
}

impl<R: Read + Seek> Log<R> {
    pub fn open(mut input: R, fallback: &'static Encoding) -> io::Result<Self> {
        let end = input.seek(SeekFrom::End(0))?;
        input.rewind()?;
        let mut prefix = [0; 3];
        let size = end.min(3) as usize;
        input.read_exact(&mut prefix[..size])?;
        let (encoding, skip) = Encoding::for_bom(&prefix[..size]).unwrap_or((fallback, 0));
        Ok(Self {
            input,
            encoding,
            start: skip as u64,
            end,
        })
    }

    /// A callback can yield after any block. The decoder retains incomplete
    /// sequences, including a surrogate pair split between two reads.
    pub fn decode(&mut self, visit: impl FnMut(&str) -> bool) -> io::Result<()> {
        self.decode_from(self.start, visit)
    }

    fn decode_from(&mut self, offset: u64, mut visit: impl FnMut(&str) -> bool) -> io::Result<()> {
        let mut decoder = self.encoding.new_decoder_without_bom_handling();
        let mut output = String::with_capacity(BLOCK * 3 + 16);
        self.blocks(offset, |_, bytes, last| {
            output.clear();
            let (result, used) =
                decoder.decode_to_string_without_replacement(bytes, &mut output, last);
            match result {
                DecoderResult::InputEmpty if used == bytes.len() => Ok(visit(&output)),
                DecoderResult::Malformed(..) => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid log encoding",
                )),
                _ => Err(io::Error::other("insufficient decoder buffer")),
            }
        })
    }

    pub fn preview(&mut self) -> io::Result<String> {
        self.read_page(self.start, 0)
    }

    pub fn page_at(&mut self, index: &Index, line: u64) -> io::Result<String> {
        if line == 0 || line > index.lines {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let (anchor, skip) = index.locate(line - 1);
        self.read_page(anchor, skip)
    }

    fn read_page(&mut self, offset: u64, mut skip: u64) -> io::Result<String> {
        let mut page = String::new();
        let mut lines = 0;
        self.decode_from(offset, |text| {
            for part in text.split_inclusive('\n') {
                if skip != 0 {
                    skip -= u64::from(part.ends_with('\n'));
                    continue;
                }
                let room = PREVIEW_BYTES - page.len();
                page.push_str(&part[..part.floor_char_boundary(room.min(part.len()))]);
                lines += usize::from(part.ends_with('\n'));
                if lines == 24 || part.len() >= room {
                    return false;
                }
            }
            true
        })?;
        Ok(page)
    }

    /// Only LF (including CRLF) starts a new line. Offsets are source bytes.
    /// In well-formed UTF-8 and GB18030, LF cannot occur inside a character.
    pub fn index(&mut self, stride: u64) -> io::Result<Index> {
        assert_ne!(stride, 0);
        let mut index = Index {
            stride,
            lines: 0,
            offsets: Vec::new(),
            far: Vec::new(),
            next_byte: 0,
        };
        let end = self.end;
        let encoding = self.encoding;
        if self.start < end {
            index.record(self.start);
        }
        self.blocks(self.start, |offset, bytes, _| {
            let mut newline = |next: usize| {
                let pos = offset + next as u64;
                if pos < end {
                    index.record(pos);
                }
            };
            if encoding == UTF_16LE || encoding == UTF_16BE {
                let lf = if encoding == UTF_16LE {
                    [10, 0]
                } else {
                    [0, 10]
                };
                let (units, incomplete) = bytes.as_chunks::<2>();
                if !incomplete.is_empty() {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                for (i, &unit) in units.iter().enumerate() {
                    if unit == lf {
                        newline(2 * (i + 1));
                    }
                }
            } else {
                for (i, &byte) in bytes.iter().enumerate() {
                    if byte == b'\n' {
                        newline(i + 1);
                    }
                }
            }
            Ok(true)
        })?;
        Ok(index)
    }

    fn blocks(
        &mut self,
        mut offset: u64,
        mut visit: impl FnMut(u64, &[u8], bool) -> io::Result<bool>,
    ) -> io::Result<()> {
        self.input.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0; BLOCK];
        while offset < self.end {
            let size = (self.end - offset).min(BLOCK as u64) as usize;
            self.input.read_exact(&mut buffer[..size])?;
            let next = offset + size as u64;
            if !visit(offset, &buffer[..size], next == self.end)? {
                break;
            }
            offset = next;
        }
        Ok(())
    }

    pub fn whole_preview(&mut self) -> io::Result<String> {
        self.input.seek(SeekFrom::Start(self.start))?;
        let size = usize::try_from(self.end - self.start).map_err(io::Error::other)?;
        let mut bytes = vec![0; size];
        self.input.read_exact(&mut bytes)?;
        let text = self
            .encoding
            .decode_without_bom_handling_and_without_replacement(&bytes)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        let prefix = &text[..text.floor_char_boundary(PREVIEW_BYTES.min(text.len()))];
        Ok(prefix.split_inclusive('\n').take(24).collect())
    }
}

pub struct Index {
    stride: u64,
    pub lines: u64,
    pub offsets: Vec<u64>,
    // Extra (zero-based line, byte offset) pairs only for long gaps.
    far: Vec<(u64, u64)>,
    next_byte: u64,
}

impl Index {
    fn record(&mut self, offset: u64) {
        // A single very long line must not force each subsequent jump
        // to decode that entire line again. Always resume at a line start.
        let row = self.lines;
        self.lines += 1;
        if row.is_multiple_of(self.stride) {
            self.offsets.push(offset);
        } else if offset >= self.next_byte {
            self.far.push((row, offset));
        } else {
            return;
        }
        self.next_byte = offset.saturating_add(1024 * 1024);
    }

    pub fn capacity_bytes(&self) -> usize {
        self.offsets.capacity() * 8 + self.far.capacity() * 16
    }

    pub fn locate(&self, row: u64) -> (u64, u64) {
        let block = row / self.stride;
        let n = self.far.partition_point(|&(r, _)| r <= row);
        if let Some(&(r, offset)) = self.far[..n].last()
            && r > block * self.stride
        {
            return (offset, row - r);
        }
        (self.offsets[block as usize], row % self.stride)
    }
}

/// One hit per matching line. Keep scanning after the result list fills
/// to measure the cost of a complete scan independently of the hit rate.
pub struct Search<'a> {
    query: &'a str,
    line: u64,
    matched: bool,
    pending: String,
    pub count: u64,
    pub results: Vec<u64>,
}

impl<'a> Search<'a> {
    pub fn new(query: &'a str) -> Self {
        assert!(!query.is_empty() && !query.contains('\n') && query.len() <= 4096);
        Self {
            query,
            line: 1,
            matched: false,
            pending: String::new(),
            count: 0,
            results: Vec::new(),
        }
    }

    pub fn feed(&mut self, text: &str) {
        self.pending.push_str(text);
        for part in self.pending.split_inclusive('\n') {
            if !self.matched && part.contains(self.query) {
                self.count += 1;
                self.matched = true;
                if self.results.len() < MAX_RESULTS {
                    self.results.push(self.line);
                }
            }
            if part.ends_with('\n') {
                self.line += 1;
                self.matched = false;
            }
        }
        // Retain at most one partial match on the unfinished line.
        let suffix = self.pending.rsplit('\n').next().unwrap();
        let keep = if self.matched {
            0
        } else {
            let start = suffix.len().saturating_sub(self.query.len() - 1);
            suffix.len() - suffix.ceil_char_boundary(start)
        };
        self.pending.drain(..self.pending.len() - keep);
    }
}
