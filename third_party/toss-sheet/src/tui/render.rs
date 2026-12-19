use super::{CellValue, SheetDataSource, TuiState};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Span,
    widgets::{Block, Borders, Cell, Padding, Paragraph, Row, Table},
};
use std::time::Duration;

mod popups;

// Both cases look blank in the grid, but only one has a stored result.
fn formula_cache_note(cell: Option<&CellValue>, formula: Option<&str>) -> Option<&'static str> {
    formula?;
    match cell {
        None | Some(CellValue::Empty) => Some("No cached result"),
        Some(CellValue::String(value)) if value.is_empty() => Some("Cached empty string"),
        _ => None,
    }
}

impl TuiState {
    pub(super) fn render(&mut self, frame: &mut Frame) {
        frame.render_widget(
            Block::default().style(Style::default().fg(Color::White).bg(Color::Black)),
            frame.area(),
        );
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(3),    // Main content
                Constraint::Length(3), // Status bar
            ])
            .split(frame.area());

        // Calculate visible viewport
        // Each visible row has a content line and a grid separator.
        let table_height = (chunks[0].height.saturating_sub(5) / 2) as usize;
        let viewport_width = chunks[0].width.saturating_sub(4) as usize;

        // Update scroll to keep cursor visible
        self.update_scroll(table_height);
        self.update_horizontal_scroll(viewport_width);

        let columns = self.visible_columns(viewport_width);
        self.render_table(frame, chunks[0], table_height, columns.clone());
        self.render_status(frame, chunks[1], columns);

        // Render cell detail overlay if visible
        if self.show_cell_detail {
            self.render_cell_detail(frame);
        }

        // Render help overlay if visible
        if self.show_help {
            self.render_help(frame);
        }

        // Render copy feedback if active (and not expired)
        if let Some((ref message, timestamp)) = self.copy_feedback {
            // Show feedback for 2 seconds
            if timestamp.elapsed() < Duration::from_secs(2) {
                self.render_copy_feedback(frame, message);
            } else {
                // Clear expired feedback
                self.copy_feedback = None;
            }
        }
    }

    fn render_table(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        table_height: usize,
        columns: std::ops::Range<usize>,
    ) {
        let visible_start = self.scroll_offset;
        let visible_col_start = columns.start;
        let visible_col_end = columns.end;

        let cell_base = if self.excel_colors {
            Style::default()
                .fg(Color::Rgb(0, 0, 0))
                .bg(Color::Rgb(255, 255, 255))
        } else {
            Style::default().fg(Color::White).bg(Color::Black)
        };

        let origin = self.sheet_data.data_start();

        // Get visible rows from data source (handles lazy loading if needed)
        let (visible_rows, _visible_formulas) =
            self.sheet_data.get_rows(visible_start, table_height);

        let data_rows: Vec<Row> = visible_rows
            .iter()
            .enumerate()
            .map(|(visible_idx, row)| {
                let row_idx = visible_start + visible_idx; // Absolute row index
                let cells: Vec<Cell> = row
                    .iter()
                    .enumerate()
                    .skip(visible_col_start)
                    .take(visible_col_end - visible_col_start)
                    .map(|(col_idx, cell)| {
                        let mut style = cell_base;
                        let source = self
                            .excel_colors
                            .then(|| {
                                self.workbook
                                    .color_at(origin.0 + row_idx, origin.1 + col_idx)
                            })
                            .flatten();
                        if let Some(c) = source {
                            style = c.apply(style);
                        }
                        // Check if this cell is a search match
                        let is_search_match = self
                            .search_matches
                            .binary_search(&(row_idx, col_idx))
                            .is_ok();
                        let is_current_match = self
                            .current_match_index
                            .and_then(|idx| self.search_matches.get(idx))
                            .map(|&pos| pos == (row_idx, col_idx))
                            .unwrap_or(false);

                        // Highlight current search match (highest priority)
                        if is_current_match {
                            style = style
                                .bg(Color::Yellow)
                                .fg(Color::Black)
                                .add_modifier(Modifier::BOLD);
                        }
                        // Highlight current cell
                        else if row_idx == self.cursor_row && col_idx == self.cursor_col {
                            style = style
                                .bg(Color::Blue)
                                .fg(Color::White)
                                .add_modifier(Modifier::BOLD);
                        }
                        // Highlight other search matches
                        else if is_search_match {
                            style = style.bg(Color::LightYellow).fg(Color::Black);
                        }
                        Cell::from(self.workbook.display_value(
                            origin.0 + row_idx,
                            origin.1 + col_idx,
                            cell,
                        ))
                        .style(style)
                    })
                    .collect();
                Row::new(cells).height(1).bottom_margin(1)
            })
            .collect();

        // Borrow headers after the mutable row cache access has ended.
        let headers = self.sheet_data.headers();
        let header_cells = headers
            .iter()
            .enumerate()
            .skip(visible_col_start)
            .take(columns.len())
            .map(|(col_idx, h)| {
                let mut style = cell_base.add_modifier(Modifier::BOLD);

                let source = (self.excel_colors && self.workbook.uses_headers())
                    .then(|| origin.0.checked_sub(1))
                    .flatten()
                    .and_then(|r| self.workbook.color_at(r, origin.1 + col_idx));
                if let Some(c) = source {
                    style = c.apply(style);
                }
                // Keep the original header color; underline indicates the active column.
                if col_idx == self.cursor_col {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }

                Cell::from(h.as_str()).style(style)
            });

        let header = Row::new(header_cells)
            .height(1)
            .top_margin(1)
            .bottom_margin(1);

        // Calculate column widths
        let col_widths: Vec<Constraint> = if self.horizontal_scroll_enabled {
            // Use fixed widths based on content
            self.column_widths[visible_col_start..visible_col_end]
                .iter()
                .map(|&w| Constraint::Length(w as u16))
                .collect()
        } else {
            // Use percentage-based widths (current behavior)
            let sheet_width = self.sheet_data.width();
            headers
                .iter()
                .map(|_| Constraint::Percentage((100 / sheet_width.max(1)) as u16))
                .collect()
        };

        let table_title = if self.sheet_names.len() > 1 {
            format!(
                " {} (Sheet {}/{}) ",
                self.current_sheet_name(),
                self.current_sheet_index + 1,
                self.sheet_names.len()
            )
        } else {
            format!(" {} ", self.current_sheet_name())
        };

        let visible_row_count = data_rows.len();
        let ui_style = Style::default().fg(Color::White).bg(Color::Black);
        let grid_columns = Layout::horizontal(col_widths.clone())
            .spacing(1)
            .split(Rect::new(
                area.x.saturating_add(2),
                area.y.saturating_add(1),
                area.width.saturating_sub(4),
                area.height.saturating_sub(2),
            ));
        let table = Table::new(data_rows, col_widths)
            .style(ui_style)
            .header(header)
            .block(
                Block::default()
                    .style(ui_style)
                    .padding(Padding::horizontal(1))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::White))
                    .title(table_title),
            );

        frame.render_widget(table, area);
        self.render_grid(
            frame,
            area,
            &grid_columns,
            visible_row_count,
            visible_col_start,
        );
    }

    fn render_grid(
        &self,
        frame: &mut Frame,
        area: Rect,
        grid_columns: &[Rect],
        visible_row_count: usize,
        visible_col_start: usize,
    ) {
        let origin = self.sheet_data.data_start();
        // Grid and explicit borders share reserved spacing, never cell content.
        if let (Some(first), Some(last)) = (grid_columns.first(), grid_columns.last())
            && area.width >= 5
            && area.height >= 5
        {
            let left = first.x.saturating_sub(1);
            let right = last.right().min(area.right().saturating_sub(2));
            let bottom = first
                .y
                .saturating_add(
                    ((visible_row_count + 1) as u16)
                        .saturating_mul(2)
                        .saturating_add(1),
                )
                .min(area.bottom().saturating_sub(1));
            let grid_bg = if self.excel_colors {
                Color::Rgb(255, 255, 255)
            } else {
                Color::Black
            };
            let grid_style = Style::default().fg(Color::DarkGray).bg(grid_bg);
            let buf = frame.buffer_mut();
            for y in first.y..bottom {
                let horizontal = (y - first.y) % 2 == 0;
                if horizontal {
                    for x in left..=right {
                        buf[(x, y)].set_symbol("─").set_style(grid_style);
                    }
                }
                for x in std::iter::once(left).chain(grid_columns.iter().map(|c| c.right())) {
                    if x <= right {
                        buf[(x, y)]
                            .set_symbol(if horizontal { "┼" } else { "│" })
                            .set_style(grid_style);
                    }
                }
            }
            if self.excel_colors {
                let mut edges = Vec::new();
                for row in 0..=visible_row_count {
                    let source_row = if row == 0 {
                        self.workbook
                            .uses_headers()
                            .then(|| origin.0.checked_sub(1))
                            .flatten()
                    } else {
                        Some(origin.0 + self.scroll_offset + row - 1)
                    };
                    let Some(source_row) = source_row else {
                        continue;
                    };
                    let y = first.y + 1 + 2 * row as u16;
                    for (col_index, col) in
                        grid_columns.iter().enumerate().filter(|(_, c)| c.width > 0)
                    {
                        let Some(style) = self
                            .workbook
                            .color_at(source_row, origin.1 + visible_col_start + col_index)
                        else {
                            continue;
                        };
                        for (side, edge) in style.borders.iter().enumerate() {
                            let Some(edge) = edge else { continue };
                            let horizontal = side == 0 || side == 2;
                            let start = match side {
                                0 => (col.x - 1, y - 1),
                                1 => (col.right(), y - 1),
                                2 => (col.x - 1, y + 1),
                                _ => (col.x - 1, y - 1),
                            };
                            let end = if horizontal {
                                (col.right(), start.1)
                            } else {
                                (start.0, y + 1)
                            };
                            edges.push((*edge, start, end, horizontal));
                        }
                    }
                }
                // At shared edges prefer the stronger line; ties have stable traversal order.
                edges.sort_by_key(|(edge, ..)| edge.kind);
                for (edge, start, end, horizontal) in edges {
                    let style = Style::default().fg(edge.color).bg(grid_bg);
                    for y in start.1..=end.1 {
                        for x in start.0..=end.0 {
                            if x <= right && y < bottom {
                                let cell = &mut buf[(x, y)];
                                if cell.symbol() != "┼" {
                                    cell.set_symbol(edge.kind.glyph(horizontal));
                                }
                                cell.set_style(style);
                            }
                        }
                    }
                }
            }
        }
    }

    fn render_status(&mut self, frame: &mut Frame, area: Rect, columns: std::ops::Range<usize>) {
        let visible_col_start = columns.start;
        let visible_col_end = columns.end;
        // Status bar with current cell info
        let (cell, formula) = self.sheet_data.get_cell(self.cursor_row, self.cursor_col);
        let title = if let Some(note) = formula_cache_note(cell.as_ref(), formula.as_deref()) {
            Span::styled(
                format!(" Formula · {note} "),
                Style::default().fg(Color::Cyan),
            )
        } else {
            let origin = self.sheet_data.data_start();
            let value = cell
                .map(|v| {
                    self.workbook.display_value(
                        origin.0 + self.cursor_row,
                        origin.1 + self.cursor_col,
                        &v,
                    )
                })
                .unwrap_or_default();
            Span::raw(format!(" {value} "))
        };

        let headers = self.sheet_data.headers();
        // Format sheet dimensions with scroll indicator
        let sheet_dims = if self.horizontal_scroll_enabled && self.horizontal_scroll_offset > 0 {
            let first_col = headers
                .get(visible_col_start)
                .map(|s| s.as_str())
                .unwrap_or("?");
            let last_col = headers
                .get(visible_col_end.saturating_sub(1))
                .map(|s| s.as_str())
                .unwrap_or("?");
            format!(
                "{} rows × {} columns (showing {}-{})",
                self.sheet_data.height(),
                self.sheet_data.width(),
                first_col,
                last_col
            )
        } else {
            format!(
                "{} rows × {} columns",
                self.sheet_data.height(),
                self.sheet_data.width()
            )
        };

        let status_text = if let Some(ref progress) = self.progress {
            // Show progress indicator
            format!(" ⏳ {} ", progress.format())
        } else if self.jump_mode {
            format!(
                " Jump to (row, cell like A5, or row,col): {} ",
                self.jump_input
            )
        } else if self.search_mode {
            format!(
                " Search (Enter to start, Esc cancel): {} ",
                self.search_query
            )
        } else if let Some(idx) = self.current_match_index {
            // Show search results
            let match_info = format!(
                "Match {}/{}{} | ",
                idx + 1,
                self.search_matches.len(),
                if self.search_limited {
                    " [result limit reached; refine search]"
                } else {
                    ""
                }
            );
            let next_sheet = if self.sheet_names.len() > 1 {
                "Tab:next sheet "
            } else {
                ""
            };
            format!(
                " {} | {}n:next N:prev Esc:clear | {} | {next_sheet}?:help q:quit ",
                match_info,
                self.current_cell_address(),
                sheet_dims
            )
        } else if self.search_complete && self.search_matches.is_empty() {
            format!(" No matches for {} | Esc:clear q:quit ", self.search_query)
        } else {
            // Show loading mode indicator for large files
            let mode_indicator = match &self.sheet_data {
                SheetDataSource::Lazy { .. } => " [Lazy] ",
                SheetDataSource::Eager(_) => "",
            };

            let next_sheet = if self.sheet_names.len() > 1 {
                "Tab:sheet "
            } else {
                ""
            };
            let toggle_colors = if self.excel_colors {
                "Black/white"
            } else {
                "Excel colors"
            };
            format!(
                " {} | {}{mode_indicator} | T:{toggle_colors} /:search {next_sheet}?:help q:quit ",
                self.current_cell_address(),
                sheet_dims,
            )
        };

        let status_style = Style::default().fg(Color::White);

        let status = Paragraph::new(status_text).style(status_style).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::White))
                .title(title),
        );

        frame.render_widget(status, area);
    }
}
