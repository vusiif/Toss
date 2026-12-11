use super::{ProgressInfo, TuiState};
use crate::workbook::CellValue;
use std::time::{Duration, Instant};

impl TuiState {
    /// Compile once on Enter; advance cooperatively between input events.
    pub(super) fn perform_search(&mut self) {
        self.search_matches.clear();
        self.current_match_index = None;
        self.search_limited = false;
        self.search_complete = false;
        self.progress = None;
        self.search_task = None;
        if self.search_query.is_empty() {
            return;
        }
        match crate::search::Search::new(&self.search_query) {
            Ok(job) => {
                self.search_task = Some(job);
                self.progress = Some(ProgressInfo::new(
                    "Searching (Esc cancel)",
                    self.sheet_data.height(),
                ));
            }
            Err(error) => {
                self.copy_feedback = Some((format!("Search: {error}"), Instant::now()));
            }
        }
    }
    pub(super) fn tick_search(&mut self) {
        let Some(mut job) = self.search_task.take() else {
            return;
        };
        let begin = Instant::now();
        let mut cells = 0usize;
        let width = self.sheet_data.width();
        let height = self.sheet_data.height();
        let origin = self.sheet_data.data_start();
        while width > 0
            && job.row < height
            && cells < crate::search::CELLS_PER_TICK
            && begin.elapsed() < Duration::from_millis(8)
        {
            let (rows, _) = self.sheet_data.get_rows(job.row, 1);
            if let Some(value) = rows.first().and_then(|r| r.get(job.col)) {
                let text = match value {
                    CellValue::String(s) => std::borrow::Cow::Borrowed(s.as_str()),
                    v => std::borrow::Cow::Owned(self.workbook.display_value(
                        origin.0 + job.row,
                        origin.1 + job.col,
                        v,
                    )),
                };
                if job.matches(&text) {
                    self.search_matches.push((job.row, job.col));
                }
            }
            job.advance(width);
            cells += 1;
            if self.search_matches.len() == crate::search::MAX_RESULTS {
                self.search_limited = true;
                break;
            }
        }
        if let Some(progress) = self.progress.as_mut() {
            progress.update(job.row);
        }
        if self.search_limited || job.row >= height || width == 0 {
            self.search_complete = true;
            self.progress = None;
        } else {
            self.search_task = Some(job);
        }
        if self.current_match_index.is_none() && !self.search_matches.is_empty() {
            self.current_match_index = Some(0);
            self.jump_to_current_match();
        }
    }

    /// Jump to the next search match
    pub(super) fn jump_to_next_match(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }

        self.current_match_index = Some(match self.current_match_index {
            Some(idx) => (idx + 1) % self.search_matches.len(),
            None => 0,
        });

        self.jump_to_current_match();
    }

    /// Jump to the previous search match
    pub(super) fn jump_to_prev_match(&mut self) {
        if self.search_matches.is_empty() {
            return;
        }

        self.current_match_index = Some(match self.current_match_index {
            Some(idx) => {
                if idx == 0 {
                    self.search_matches.len() - 1
                } else {
                    idx - 1
                }
            }
            None => self.search_matches.len() - 1,
        });

        self.jump_to_current_match();
    }

    /// Move cursor to the current search match
    fn jump_to_current_match(&mut self) {
        if let Some(idx) = self.current_match_index
            && let Some(&(row, col)) = self.search_matches.get(idx)
        {
            self.cursor_row = row;
            self.cursor_col = col;
        }
    }

    /// Clear search state
    pub(super) fn clear_search(&mut self) {
        self.search_task = None;
        self.search_limited = false;
        self.search_complete = false;
        self.progress = None;
        self.search_query.clear();
        self.search_matches.clear();
        self.current_match_index = None;
    }
}
