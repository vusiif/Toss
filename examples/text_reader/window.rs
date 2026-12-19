//! Keep just the visible portion, even for a line spanning many blocks.
use super::scan::{Index, Log, Stream};
use super::scan::{printable, width};
use std::{fs::File, io};

pub struct Window {
    pub rows: Vec<String>,
    pub top: u64,
    pub left: usize,
    pub height: usize,
    pub width: usize,
    stream: Stream,
    skip: u64,
    column: usize,
    complete: usize,
}

impl Window {
    pub fn new(log: &Log<File>, index: &Index, top: u64, left: usize, size: (u16, u16)) -> Self {
        let (offset, skip) = if top == 1 {
            (0, 0)
        } else {
            index.locate(top - 1)
        };
        Self {
            rows: Vec::new(),
            top,
            left,
            width: usize::from(size.0.saturating_sub(9)).clamp(1, 1024),
            height: usize::from(size.1.saturating_sub(3)).clamp(1, 256),
            stream: log.stream_at(offset),
            skip,
            column: 0,
            complete: 0,
        }
    }

    pub fn done(&self) -> bool {
        self.complete == self.height || self.stream.done()
    }

    pub fn step(&mut self, log: &mut Log<File>, buffer: &mut [u8]) -> io::Result<()> {
        let text = self.stream.step(log, buffer)?;
        for part in text.split_inclusive('\n') {
            let newline = part.ends_with('\n');
            if self.skip > 0 {
                self.skip -= u64::from(newline);
                continue;
            }
            if self.rows.len() == self.complete {
                self.rows.push(String::new());
            }
            let row = &mut self.rows[self.complete];
            let right = self.left.saturating_add(self.width);
            for ch in part.chars() {
                if ch == '\n' || ch == '\r' {
                    continue;
                }
                // The byte budget also bounds runs of zero-width marks.
                if self.column >= right || row.len() >= self.width * 8 {
                    break;
                }
                let next = self.column.saturating_add(width(ch, self.column));
                if next > self.left {
                    if ch == '\t' || self.column < self.left || next > right {
                        row.extend(std::iter::repeat_n(
                            ' ',
                            next.min(right) - self.column.max(self.left),
                        ));
                    } else {
                        row.push(printable(ch));
                    }
                }
                self.column = next;
            }
            if newline {
                self.column = 0;
                self.complete += 1;
                if self.complete == self.height {
                    break;
                }
            }
        }
        Ok(())
    }
}
