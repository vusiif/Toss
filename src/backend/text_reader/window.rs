//! Keep only the visible portion, even for a line spanning many blocks.
use super::scan::{Index, Log, Stream};
use super::scan::{printable, width};
use std::collections::VecDeque;
use std::{fs::File, io};

/// Cached rendered rows immediately above and below the visible window so
/// single-line or small-step `j`/`k` scrolling avoids re-decoding from the
/// nearest index anchor.
const SCROLL_CACHE_ROWS: usize = 64;

pub struct Window {
    pub rows: Vec<String>,
    pub top: u64,
    pub left: usize,
    pub height: usize,
    pub width: usize,
    stream: Stream,
    /// Unconsumed decoded text from the last `stream.step` block (starts at a
    /// line boundary when `complete == height`).
    buffered: String,
    buffered_pos: usize,
    /// True once `leave_full_row` cut off the last visible row without knowing
    /// where the following line starts, so `stream` cannot simply continue.
    tail_truncated: bool,
    /// Rendered lines immediately above `top` (back is line `top - 1`).
    above: VecDeque<String>,
    /// Rendered lines immediately below the visible rows (front is line
    /// `top + rows.len()`).
    below: VecDeque<String>,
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
            buffered: String::new(),
            buffered_pos: 0,
            tail_truncated: false,
            above: VecDeque::new(),
            below: VecDeque::new(),
            skip,
            column: 0,
            complete: 0,
        }
    }

    /// Reuse already-decoded visible and adjacent cached rows when scrolling
    /// vertically with unchanged `left` and viewport `size`. Returns `true` if
    /// repositioned incrementally, `false` if a fresh `Window::new` is needed.
    pub fn try_scroll_to(&mut self, top: u64, left: usize, size: (u16, u16)) -> bool {
        let width = usize::from(size.0.saturating_sub(9)).clamp(1, 1024);
        let height = usize::from(size.1.saturating_sub(3)).clamp(1, 256);
        if left != self.left || width != self.width || height != self.height {
            return false;
        }
        if top == self.top {
            return true;
        }
        if !self.done() {
            return false;
        }
        if top > self.top {
            let Some(delta) = usize::try_from(top - self.top).ok() else {
                return false;
            };
            let available_ahead = self.rows.len() + self.below.len();
            if delta > available_ahead {
                return false;
            }
            let remaining_cached = available_ahead - delta;
            if remaining_cached < self.height && self.tail_truncated {
                return false;
            }
            let take_from_rows = delta.min(self.rows.len());
            for row in self.rows.drain(..take_from_rows) {
                if self.above.len() == SCROLL_CACHE_ROWS {
                    self.above.pop_front();
                }
                self.above.push_back(row);
            }
            for _ in take_from_rows..delta {
                if let Some(row) = self.below.pop_front() {
                    if self.above.len() == SCROLL_CACHE_ROWS {
                        self.above.pop_front();
                    }
                    self.above.push_back(row);
                }
            }
            while self.rows.len() < self.height {
                let Some(row) = self.below.pop_front() else {
                    break;
                };
                self.rows.push(row);
            }
            self.top = top;
            self.complete = self.rows.len();
            return true;
        }

        // Scrolling up: satisfy completely from `above` when in range.
        let Some(delta) = usize::try_from(self.top - top).ok() else {
            return false;
        };
        if delta > self.above.len() {
            return false;
        }
        if delta + self.rows.len() < self.height && self.tail_truncated {
            // More rows would be read, but `stream` stopped inside a line.
            return false;
        }
        let start = self.above.len() - delta;
        let mut rows: Vec<String> = self.above.drain(start..).collect();
        rows.append(&mut self.rows);
        // A jump can be longer than the window is high.
        for row in rows.drain(self.height.min(rows.len())..).rev() {
            self.below.push_front(row);
        }
        while self.below.len() > SCROLL_CACHE_ROWS {
            self.below.pop_back();
            // Trimming `below` detaches it from `stream`.
            self.tail_truncated = true;
        }
        self.rows = rows;
        self.top = top;
        self.complete = self.rows.len();
        true
    }

    pub fn done(&self) -> bool {
        self.complete == self.height
            || (self.buffered_pos >= self.buffered.len() && self.stream.done())
    }

    pub fn step(
        &mut self,
        log: &mut Log<File>,
        index: &Index,
        buffer: &mut [u8],
    ) -> io::Result<()> {
        if self.buffered_pos >= self.buffered.len() {
            let text = self.stream.step(log, buffer)?;
            self.buffered.clear();
            self.buffered.push_str(text);
            self.buffered_pos = 0;
        }

        let mut consumed = 0usize;
        let slice = &self.buffered[self.buffered_pos..];
        for part in slice.split_inclusive('\n') {
            consumed += part.len();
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
                if full(row, self.column, right, self.width) {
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
        self.buffered_pos += consumed;
        self.leave_full_row(log, index);
        Ok(())
    }

    /// Once a row shows all it can, the rest of its line is only read to find
    /// the next one. Skip that when no row follows or the index knows where it
    /// starts, or every scroll would decode a huge line to its end again.
    fn leave_full_row(&mut self, log: &Log<File>, index: &Index) {
        let right = self.left.saturating_add(self.width);
        let Some(row) = self.rows.get(self.complete) else {
            return;
        };
        if !full(row, self.column, right, self.width) {
            return;
        }
        let next = self.top + self.complete as u64;
        if self.complete + 1 == self.height || (index.done() && next >= index.lines) {
            self.complete = self.height;
            self.tail_truncated = true;
            self.buffered.clear();
            self.buffered_pos = 0;
        } else if let Some(offset) = index.line_start(next) {
            self.stream = log.stream_at(offset);
            self.buffered.clear();
            self.buffered_pos = 0;
            self.column = 0;
            self.complete += 1;
        }
    }
}

/// The byte budget also bounds runs of zero-width marks.
fn full(row: &str, column: usize, right: usize, width: usize) -> bool {
    column >= right || row.len() >= width * 8
}
