use super::TuiState;
use ratatui::text::Span;
use std::time::Instant;

impl TuiState {
    /// Enter jump mode
    pub(super) fn enter_jump_mode(&mut self) {
        self.jump_mode = true;
        self.jump_input.clear();
    }

    /// Parse jump input and navigate to that location
    /// Supports formats: "100" (row), "A5" (cell address), "5,3" (row,col)
    pub(super) fn perform_jump(&mut self) {
        let input = self.jump_input.trim();
        let (origin_row, origin_col) = self.sheet_data.data_start();
        let position = if let Ok(row) = input.parse::<usize>() {
            row.checked_sub(1)
                .map(|r| (origin_col + self.cursor_col, r))
        } else if let Some((row, col)) = input.split_once(',') {
            row.trim()
                .parse::<usize>()
                .ok()
                .and_then(|r| r.checked_sub(1))
                .zip(
                    col.trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|c| c.checked_sub(1)),
                )
                .map(|(r, c)| (c, r))
        } else {
            Self::parse_cell_address(input)
        };
        let relative =
            position.and_then(|(c, r)| r.checked_sub(origin_row).zip(c.checked_sub(origin_col)));
        if let Some((row, col)) =
            relative.filter(|(r, c)| *r < self.sheet_data.height() && *c < self.sheet_data.width())
        {
            self.cursor_row = row;
            self.cursor_col = col;
            self.copy_feedback = Some((
                format!("Jumped to {}", self.current_cell_address()),
                Instant::now(),
            ));
        } else {
            self.copy_feedback = Some(("Cell address out of bounds".to_string(), Instant::now()));
        }
        self.jump_mode = false;
        self.jump_input.clear();
    }
    pub(super) fn parse_cell_address(addr: &str) -> Option<(usize, usize)> {
        let split = addr.bytes().position(|b| !b.is_ascii_alphabetic())?;
        if split == 0 {
            return None;
        }
        let (letters, digits) = addr.split_at(split);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut col = 0usize;
        for letter in letters.bytes() {
            col = col
                .checked_mul(26)?
                .checked_add(usize::from(letter.to_ascii_uppercase() - b'A' + 1))?;
        }
        Some((
            col.checked_sub(1)?,
            digits.parse::<usize>().ok()?.checked_sub(1)?,
        ))
    }

    /// Update scroll offset to keep cursor visible
    pub(super) fn update_scroll(&mut self, viewport_height: usize) {
        // Scroll down if cursor is below visible area
        if self.cursor_row >= self.scroll_offset + viewport_height {
            self.scroll_offset = self
                .cursor_row
                .saturating_sub(viewport_height.saturating_sub(1));
        }
        // Scroll up if cursor is above visible area
        if self.cursor_row < self.scroll_offset {
            self.scroll_offset = self.cursor_row;
        }
    }

    /// Calculate column widths based on content
    pub(super) fn calculate_column_widths(&mut self) -> Vec<usize> {
        let num_cols = self.sheet_data.width();
        let mut widths = vec![0; num_cols];

        // Use the renderer's terminal cell widths for both headers and values.
        let headers = self.sheet_data.headers();
        for (i, header) in headers.iter().enumerate() {
            widths[i] = Span::raw(header.as_str()).width();
        }

        // Sample first 100 rows (or fewer if sheet is smaller)
        let sample_size = 100.min(self.sheet_data.height());
        let origin = self.sheet_data.data_start();
        let (sample_rows, _) = self.sheet_data.get_rows(0, sample_size);

        for (row_index, row) in sample_rows.iter().enumerate() {
            for (col_idx, cell) in row.iter().enumerate() {
                let value =
                    self.workbook
                        .display_value(origin.0 + row_index, origin.1 + col_idx, cell);
                widths[col_idx] = widths[col_idx].max(Span::raw(value).width());
            }
        }

        for width in &mut widths {
            *width = (*width).clamp(3, 30);
        }
        widths
    }

    /// Update horizontal scroll offset to keep cursor visible
    pub(super) fn update_horizontal_scroll(&mut self, viewport_width: usize) {
        if !self.horizontal_scroll_enabled {
            return;
        }

        // Work backwards from the cursor, even for long jumps such as End.
        // Keep the existing left edge when the selected column already fits.
        let mut start = self.cursor_col;
        let mut remaining = viewport_width
            .saturating_sub(self.column_widths.get(start).copied().unwrap_or_default());
        while start > self.horizontal_scroll_offset {
            let cost = self.column_widths[start - 1] + 1;
            if cost > remaining {
                break;
            }
            remaining -= cost;
            start -= 1;
        }
        self.horizontal_scroll_offset = start;
    }

    pub(super) fn visible_columns(&self, viewport_width: usize) -> std::ops::Range<usize> {
        if !self.horizontal_scroll_enabled {
            return 0..self.sheet_data.width();
        }
        let start = self.horizontal_scroll_offset;
        let mut end = start;
        let mut total_width = 0;
        for (column, width) in self.column_widths.iter().enumerate().skip(start) {
            // Count only inter-column separators. Allow a single clipped
            // column when even the active cell exceeds the viewport.
            total_width += width + usize::from(column != start);
            if column != start && total_width > viewport_width {
                break;
            }
            end = column + 1;
        }
        start..end
    }

    pub(super) fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            // Auto-scroll up if cursor moves above viewport
            if self.cursor_row < self.scroll_offset {
                self.scroll_offset = self.cursor_row;
            }
        }
    }

    pub(super) fn move_down(&mut self) {
        if self.cursor_row < self.sheet_data.height().saturating_sub(1) {
            self.cursor_row += 1;
            // Auto-scroll down will be handled in render based on viewport height
        }
    }

    pub(super) fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
            // Auto-scroll left if cursor moves before visible area
            if self.horizontal_scroll_enabled && self.cursor_col < self.horizontal_scroll_offset {
                self.horizontal_scroll_offset = self.cursor_col;
            }
        }
    }

    pub(super) fn move_right(&mut self) {
        if self.cursor_col < self.sheet_data.width().saturating_sub(1) {
            self.cursor_col += 1;
            // Auto-scroll right will be handled in render based on viewport width
        }
    }

    pub(super) fn move_to_start_of_row(&mut self) {
        self.cursor_col = 0;
        if self.horizontal_scroll_enabled {
            self.horizontal_scroll_offset = 0;
        }
    }

    pub(super) fn move_to_end_of_row(&mut self) {
        self.cursor_col = self.sheet_data.width().saturating_sub(1);
        // Horizontal scroll will be updated in render to show the last column
    }

    pub(super) fn page_up(&mut self, page_size: usize) {
        self.cursor_row = self.cursor_row.saturating_sub(page_size);
    }

    pub(super) fn page_down(&mut self, page_size: usize) {
        self.cursor_row =
            (self.cursor_row + page_size).min(self.sheet_data.height().saturating_sub(1));
    }

    pub(super) fn move_to_top(&mut self) {
        self.cursor_row = 0;
    }

    pub(super) fn move_to_bottom(&mut self) {
        self.cursor_row = self.sheet_data.height().saturating_sub(1);
    }

    pub(super) fn col_to_letter(col: usize) -> String {
        let mut result = String::new();
        let mut n = col + 1;
        while n > 0 {
            n -= 1;
            result.push((b'A' + (n % 26) as u8) as char);
            n /= 26;
        }
        result.chars().rev().collect()
    }

    pub(super) fn current_cell_address(&self) -> String {
        let (row, col) = self.sheet_data.data_start();
        format!(
            "{}{}",
            Self::col_to_letter(col + self.cursor_col),
            row + self.cursor_row + 1
        )
    }
}
