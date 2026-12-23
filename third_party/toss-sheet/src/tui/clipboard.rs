use super::{CellValue, TuiState};
use arboard::Clipboard;
use std::time::Instant;

impl TuiState {
    /// Copy the current cell value to clipboard
    pub(super) fn copy_current_cell(&mut self) {
        let cell_value = Self::cell_text(
            self.sheet_data.raw_cell(self.cursor_row, self.cursor_col),
            CellValue::to_raw_string,
        );

        match Clipboard::new() {
            Ok(mut clipboard) => {
                if let Err(e) = clipboard.set_text(cell_value.as_ref()) {
                    self.copy_feedback = Some((format!("Copy failed: {}", e), Instant::now()));
                } else {
                    let cell_addr = self.current_cell_address();
                    self.copy_feedback =
                        Some((format!("Copied cell {}", cell_addr), Instant::now()));
                }
            }
            Err(e) => {
                self.copy_feedback = Some((format!("Clipboard error: {}", e), Instant::now()));
            }
        }
    }

    pub(super) fn current_row_text(&self) -> String {
        let mut line = String::new();
        if self.cursor_row >= self.sheet_data.height {
            return line;
        }
        for (col, value) in self.sheet_data.raw_row(self.cursor_row).enumerate() {
            if col > 0 {
                line.push('\t');
            }
            let field = Self::cell_text(value, CellValue::to_raw_string);
            if field.contains(['\t', '\n', '\r', '"']) {
                line.push('"');
                line.push_str(&field.replace('"', "\"\""));
                line.push('"');
            } else {
                line.push_str(&field);
            }
        }
        line
    }

    /// Copy the current row to clipboard (tab-separated)
    pub(super) fn copy_current_row(&mut self) {
        let row_values = self.current_row_text();

        match Clipboard::new() {
            Ok(mut clipboard) => {
                if let Err(e) = clipboard.set_text(&row_values) {
                    self.copy_feedback = Some((format!("Copy failed: {}", e), Instant::now()));
                } else {
                    self.copy_feedback = Some((
                        format!(
                            "Copied row {} ({} cells)",
                            self.cursor_row + 1,
                            self.sheet_data.width
                        ),
                        Instant::now(),
                    ));
                }
            }
            Err(e) => {
                self.copy_feedback = Some((format!("Clipboard error: {}", e), Instant::now()));
            }
        }
    }
}
