//! Shared by the terminal reader and the large-log measurement harness.
use encoding_rs::{DecoderResult, Encoding, UTF_16BE, UTF_16LE};
use std::io::{self, Read, Seek, SeekFrom};
use unicode_width::UnicodeWidthChar;

pub const BLOCK: usize = 64 * 1024;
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

    pub fn encoding(&self) -> &'static Encoding {
        self.encoding
    }

    pub fn size(&self) -> u64 {
        self.end
    }

    pub fn stream_at(&self, offset: u64) -> Stream {
        Stream {
            decoder: self.encoding.new_decoder_without_bom_handling(),
            offset: offset.max(self.start),
            end: self.end,
            output: String::with_capacity(BLOCK * 3 + 16),
        }
    }

    pub fn begin_index(&self, stride: u64) -> Index {
        assert_ne!(stride, 0);
        let mut index = Index {
            stride,
            lines: 0,
            offsets: Vec::new(),
            far: Vec::new(),
            next_byte: 0,
            offset: self.start,
            end: self.end,
        };
        if self.start < self.end {
            index.record(self.start);
        }
        index
    }

    pub fn index_step(&mut self, index: &mut Index, buffer: &mut [u8]) -> io::Result<()> {
        let end = self.end;
        let encoding = self.encoding;
        let offset = index.offset;
        let bytes = self.block(offset, buffer)?;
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
            scan_lf_bytes(bytes, newline);
        }
        index.offset += bytes.len() as u64;
        Ok(())
    }

    // Index, search and viewport share a file handle. Each task keeps its
    // own logical position so they can take turns without reopening a path.
    fn block<'a>(&mut self, offset: u64, buffer: &'a mut [u8]) -> io::Result<&'a [u8]> {
        assert_eq!(buffer.len(), BLOCK);
        let size = (self.end - offset).min(BLOCK as u64) as usize;
        self.input.seek(SeekFrom::Start(offset))?;
        self.input.read_exact(&mut buffer[..size])?;
        Ok(&buffer[..size])
    }
}

/// A sequential decoder retains incomplete code points across task switches.
pub struct Stream {
    decoder: encoding_rs::Decoder,
    offset: u64,
    end: u64,
    output: String,
}

impl Stream {
    pub fn done(&self) -> bool {
        self.offset == self.end
    }

    pub fn step<R: Read + Seek>(
        &mut self,
        log: &mut Log<R>,
        buffer: &mut [u8],
    ) -> io::Result<&str> {
        let bytes = log.block(self.offset, buffer)?;
        self.offset += bytes.len() as u64;
        self.output.clear();
        let last = self.done();
        let (result, used) =
            self.decoder
                .decode_to_string_without_replacement(bytes, &mut self.output, last);
        match result {
            DecoderResult::InputEmpty if used == bytes.len() => Ok(&self.output),
            DecoderResult::Malformed(..) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid text encoding",
            )),
            _ => Err(io::Error::other("insufficient decoder buffer")),
        }
    }
}

pub struct Index {
    pub offset: u64,
    end: u64,
    stride: u64,
    pub lines: u64,
    pub offsets: Vec<u64>,
    // Extra (zero-based line, byte offset) pairs only for long gaps.
    far: Vec<(u64, u64)>,
    next_byte: u64,
}

impl Index {
    pub fn done(&self) -> bool {
        self.offset == self.end
    }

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

    /// Where a zero-based line starts, if that is recorded exactly. A line
    /// that follows a very long one always is.
    pub fn line_start(&self, row: u64) -> Option<u64> {
        if row >= self.lines {
            return None;
        }
        let (offset, skip) = self.locate(row);
        (skip == 0).then_some(offset)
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

pub fn printable(ch: char) -> char {
    match ch {
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => '�',
        c if c.is_control() => '�',
        c => c,
    }
}

pub fn width(ch: char, column: usize) -> usize {
    if ch == '\r' {
        0
    } else if ch == '\t' {
        4 - column % 4
    } else {
        printable(ch).width().unwrap_or(0)
    }
}

fn display_end(text: &str, start: usize) -> usize {
    if text.is_ascii() && !text.contains(['\t', '\r']) {
        return start.saturating_add(text.len());
    }
    text.chars()
        .fold(start, |col, ch| col.saturating_add(width(ch, col)))
}

/// One hit per matching line. Keep scanning after the result list fills
/// to measure the cost of a complete scan independently of the hit rate.
pub struct Search {
    pub query: String,
    line: u64,
    matched: bool,
    pending: String,
    pub count: u64,
    pub results: Vec<u64>,
    pub columns: Vec<usize>,
    column: usize,
}

impl Search {
    pub fn new(query: &str) -> Self {
        assert!(!query.is_empty() && !query.contains('\n') && query.len() <= 4096);
        Self {
            query: query.to_owned(),
            line: 1,
            matched: false,
            pending: String::new(),
            count: 0,
            results: Vec::new(),
            columns: Vec::new(),
            column: 0,
        }
    }

    pub fn feed(&mut self, text: &str) {
        if self.pending.is_empty() {
            self.scan_slice(text);
            self.keep_tail(text);
            return;
        }
        self.pending.push_str(text);
        let combined = std::mem::take(&mut self.pending);
        self.scan_slice(&combined);
        self.keep_tail(&combined);
    }

    fn scan_slice(&mut self, text: &str) {
        for part in text.split_inclusive('\n') {
            if !self.matched
                && let Some(pos) = part.find(&self.query)
            {
                self.count += 1;
                self.matched = true;
                if self.results.len() < MAX_RESULTS {
                    self.results.push(self.line);
                    self.columns.push(display_end(&part[..pos], self.column));
                }
            }
            if part.ends_with('\n') {
                self.line += 1;
                self.column = 0;
                self.matched = false;
            }
        }
    }

    fn keep_tail(&mut self, text: &str) {
        // Retain at most one partial match on the unfinished line.
        let suffix = text.rsplit('\n').next().unwrap();
        let keep = if self.matched {
            0
        } else {
            let start = suffix.len().saturating_sub(self.query.len() - 1);
            suffix.len() - suffix.ceil_char_boundary(start)
        };
        if !self.matched {
            self.column = display_end(&suffix[..suffix.len() - keep], self.column);
        }
        self.pending.clear();
        if keep > 0 {
            self.pending.push_str(&suffix[suffix.len() - keep..]);
        }
    }
}

/// SWAR 8-byte newline scanner: skips non-LF words in one check per 8 bytes
/// without adding a crate dependency or unsafe code.
fn scan_lf_bytes(bytes: &[u8], mut on_lf_end: impl FnMut(usize)) {
    const LF_MASK: u64 = 0x0A0A_0A0A_0A0A_0A0A;
    const LOW_BITS: u64 = 0x7F7F_7F7F_7F7F_7F7F;

    let (chunks, remainder) = bytes.as_chunks::<8>();
    for (chunk_idx, chunk) in chunks.iter().enumerate() {
        let word = u64::from_le_bytes(*chunk) ^ LF_MASK;
        // The top bit of every zero byte. No addition carries into the next
        // byte, as the shorter `(word - LO) & !word & HI` does: that one also
        // reports a 0x0B that follows a newline.
        let mut hits = !(((word & LOW_BITS) + LOW_BITS) | word | LOW_BITS);
        let base = chunk_idx * 8;
        while hits != 0 {
            let lane = (hits.trailing_zeros() / 8) as usize;
            on_lf_end(base + lane + 1);
            hits &= hits - 1;
        }
    }
    let tail_base = chunks.len() * 8;
    for (i, &byte) in remainder.iter().enumerate() {
        if byte == b'\n' {
            on_lf_end(tail_base + i + 1);
        }
    }
}

// Whole-file baselines and synchronous helpers are only used by the measurement tests.
#[cfg(test)]
#[allow(dead_code)]
mod measurement {
    use super::*;
    const PREVIEW_BYTES: usize = 16 * 1024;
    impl<R: Read + Seek> Log<R> {
        pub fn decode(&mut self, visit: impl FnMut(&str) -> bool) -> io::Result<()> {
            self.decode_from(self.start, visit)
        }

        fn decode_from(
            &mut self,
            offset: u64,
            mut visit: impl FnMut(&str) -> bool,
        ) -> io::Result<()> {
            let mut stream = self.stream_at(offset);
            let mut buffer = vec![0; BLOCK];
            while !stream.done() {
                if !visit(stream.step(self, &mut buffer)?) {
                    break;
                }
            }
            Ok(())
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
            let mut index = self.begin_index(stride);
            let mut buffer = vec![0; BLOCK];
            while !index.done() {
                self.index_step(&mut index, &mut buffer)?;
            }
            Ok(index)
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
    impl Index {
        pub fn capacity_bytes(&self) -> usize {
            self.offsets.capacity() * 8 + self.far.capacity() * 16
        }
    }
}
