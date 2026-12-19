//! Store only occupied XLSX cells. Values and formulas use the same row index
//! layout but have independent gaps and share one checked worksheet span.
use calamine::Data;
use std::sync::Arc;

type Position = (u32, u32);

pub(crate) struct XlsxSheet {
    pub(super) bounds: Option<(Position, Position)>,
    pub(super) values: Rows<Value>,
    pub(super) formulas: Rows<Box<str>>,
}

impl XlsxSheet {
    pub(crate) fn bounds(&self) -> Option<(Position, Position)> {
        self.bounds
    }

    pub(crate) fn value(&self, pos: Position) -> Option<&Data> {
        match self.values.get(pos)? {
            Value::Owned(value) => Some(value),
            Value::Shared(value) => Some(value),
        }
    }

    pub(crate) fn formula(&self, pos: Position) -> Option<&str> {
        self.formulas.get(pos).map(AsRef::as_ref)
    }
}

pub(super) enum Value {
    Owned(Data),
    Shared(Arc<Data>),
}

// Keep values in bounded chunks so growing a large sheet never requires
// reallocating all of its cells. A run indexes consecutive rows
// covering the same columns, in row-major order.
const CHUNK: usize = 4096;

#[derive(Clone, Copy)]
struct Run {
    top: u32,
    bottom: u32,
    first: u16,
    last: u16,
    offset: u32,
}

impl Run {
    fn single(row: u32, col: u16, offset: u32) -> Self {
        Self {
            top: row,
            bottom: row,
            first: col,
            last: col,
            offset,
        }
    }

    fn index(self, row: u32, col: u16) -> u32 {
        let width = u32::from(self.last - self.first) + 1;
        self.offset + (row - self.top) * width + u32::from(col - self.first)
    }
}

#[derive(Default)]
pub(super) struct Rows<T> {
    runs: Vec<Run>,
    chunks: Vec<Vec<T>>,
}

impl<T> Rows<T> {
    pub(super) fn get(&self, (row, col): Position) -> Option<&T> {
        let col = u16::try_from(col).ok()?;
        // Runs are disjoint in row-major order, even when a row has gaps.
        let i = self
            .runs
            .partition_point(|r| (r.bottom, r.last) < (row, col));
        let run = self.runs.get(i)?;
        if row < run.top || col < run.first || col > run.last {
            return None;
        }
        let offset = run.index(row, col) as usize;
        Some(&self.chunks[offset / CHUNK][offset % CHUNK])
    }
}

pub(super) struct Builder<T> {
    rows: Rows<T>,
    len: usize,
    current: Option<Run>,
    ordered: bool,
}

impl<T> Builder<T> {
    pub(super) fn new() -> Self {
        Self {
            rows: Rows {
                runs: Vec::new(),
                chunks: Vec::new(),
            },
            len: 0,
            current: None,
            ordered: true,
        }
    }

    // Coordinate checks and the stream cell budget bound the column and offset.
    pub(super) fn push(&mut self, (row, col): Position, value: T) {
        let col = col as u16;
        if self.len.is_multiple_of(CHUNK) {
            // Keep small sheets cheap. Only the first chunk grows in place.
            self.rows.chunks.push(if self.len == 0 {
                Vec::new()
            } else {
                Vec::with_capacity(CHUNK)
            });
        }
        self.rows.chunks.last_mut().unwrap().push(value);
        let offset = self.len as u32;
        self.len += 1;
        if let Some(current) = &mut self.current
            && current.top == row
            && current.last + 1 == col
        {
            current.last = col;
            return;
        }
        self.flush_run();
        self.current = Some(Run::single(row, col, offset));
    }

    fn flush_run(&mut self) {
        let Some(run) = self.current.take() else {
            return;
        };
        if let Some(prev) = self.rows.runs.last_mut() {
            if prev.bottom + 1 == run.top && prev.first == run.first && prev.last == run.last {
                prev.bottom = run.bottom;
                return;
            }
            self.ordered &= (prev.bottom, prev.last) < (run.top, run.first);
        }
        self.rows.runs.push(run);
    }

    pub(super) fn finish(mut self) -> Rows<T> {
        self.flush_run();
        if !self.ordered {
            let runs = &mut self.rows.runs;
            runs.sort_unstable_by_key(|r| (r.top, r.first));
            if runs
                .windows(2)
                .all(|w| (w[0].bottom, w[0].last) < (w[1].top, w[1].first))
            {
                return self.rows;
            }
            // Only overlapping runs require per-cell offsets. The stream
            // offset resolves duplicates without moving or cloning values.
            runs.reserve_exact(self.len - runs.len());
            for i in 0..runs.len() {
                let run = runs[i];
                runs[i] = Run::single(run.top, run.first, run.offset);
                for row in run.top..=run.bottom {
                    for col in run.first..=run.last {
                        if (row, col) != (run.top, run.first) {
                            runs.push(Run::single(row, col, run.index(row, col)));
                        }
                    }
                }
            }
            runs.sort_unstable_by_key(|r| (r.top, r.first, std::cmp::Reverse(r.offset)));
            runs.dedup_by_key(|r| (r.top, r.first));
        }
        self.rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contiguous_rows_cross_chunks_and_sparse_runs_skip_gaps() {
        let mut builder = Builder::new();
        for col in 0..=CHUNK as u32 {
            builder.push((4, col + 3), col);
        }
        builder.push((4, 16_383), 99);
        builder.push((6, 4), 100);
        let rows = builder.finish();
        assert_eq!(rows.runs.len(), 3);
        assert_eq!(rows.chunks.len(), 2);
        assert_eq!(rows.get((4, 2)), None);
        assert_eq!(rows.get((4, CHUNK as u32 + 3)), Some(&(CHUNK as u32)));
        assert_eq!(rows.get((4, CHUNK as u32 + 4)), None);
        assert_eq!(rows.get((4, 16_383)), Some(&99));
        assert_eq!(rows.get((5, 4)), None);
        assert_eq!(rows.get((6, 4)), Some(&100));
        assert_eq!(rows.get((7, 4)), None);
    }

    #[test]
    fn out_of_order_rows_keep_adjacent_cells_in_one_run() {
        let mut builder = Builder::new();
        for row in [90, 7, 10] {
            for col in 1..=10 {
                builder.push((row, col), row * 100 + col);
            }
        }
        let rows = builder.finish();
        assert_eq!(rows.runs.len(), 3);
        assert_eq!(rows.get((7, 10)), Some(&710));
        assert_eq!(rows.get((10, 1)), Some(&1001));
        assert_eq!(rows.get((90, 4)), Some(&9004));
    }

    #[test]
    fn tall_rectangles_use_one_run_and_keep_offset_coordinates() {
        let mut builder = Builder::new();
        for row in 9..2009 {
            for col in 3..7 {
                builder.push((row, col), row * 10 + col);
            }
        }
        let rows = builder.finish();
        assert_eq!(rows.runs.len(), 1);
        assert_eq!(rows.get((9, 3)), Some(&93));
        assert_eq!(rows.get((2008, 6)), Some(&20086));
        assert_eq!(rows.get((10, 2)), None);
        assert_eq!(rows.get((10, 7)), None);
        assert_eq!(rows.get((2009, 3)), None);
    }

    #[test]
    fn irregular_and_revisited_rows_match_individual_cells() {
        let mut builder = Builder::new();
        let mut reference = std::collections::HashMap::new();
        for row in (0..90).chain([20, 8, 64, 20]) {
            for col in 0..32 {
                if (row / 3 + col) % 7 != 0 {
                    let value = builder.len;
                    builder.push((row, col), value);
                    reference.insert((row, col), value);
                }
            }
        }
        let rows = builder.finish();
        for row in 0..91 {
            for col in 0..33 {
                assert_eq!(rows.get((row, col)), reference.get(&(row, col)));
            }
        }
    }

    #[test]
    fn overlapping_unordered_runs_keep_last_values_and_original_neighbors() {
        let mut builder = Builder::new();
        for (pos, value) in [
            ((4, 3), "left"),
            ((4, 4), "old"),
            ((4, 5), "right"),
            ((1, 2), "first"),
            ((4, 4), "new"),
            ((4, 4), "final"),
        ] {
            builder.push(pos, value);
        }
        let rows = builder.finish();
        assert_eq!(rows.get((1, 2)), Some(&"first"));
        assert_eq!(rows.get((4, 3)), Some(&"left"));
        assert_eq!(rows.get((4, 4)), Some(&"final"));
        assert_eq!(rows.get((4, 5)), Some(&"right"));
    }
}
