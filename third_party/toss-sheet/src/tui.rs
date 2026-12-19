use crate::workbook::{CellValue, LazySheetData, SheetData, Workbook};
use anyhow::Result;
use crossterm::event;
#[cfg(test)]
use crossterm::event::{Event, KeyCode, KeyEvent};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{io, time::Instant};

mod clipboard;
mod input;
mod navigation;
mod render;
mod search;

/// Cached row data for lazy loading
struct RowCache {
    start_row: usize,
    rows: Vec<Vec<CellValue>>,
    formulas: Vec<Vec<Option<String>>>,
}

/// Sheet data source (either eager or lazy)
enum SheetDataSource {
    Eager(SheetData),
    Lazy {
        data: LazySheetData,
        cache: Option<RowCache>,
        cache_size: usize, // Number of rows to cache at once
    },
}

impl SheetDataSource {
    fn data_start(&self) -> (usize, usize) {
        let start = match self {
            Self::Eager(data) => data.data_start,
            Self::Lazy { data, .. } => data.data_start,
        };
        (start.0 as usize, start.1 as usize)
    }

    fn headers(&self) -> &[String] {
        match self {
            SheetDataSource::Eager(data) => &data.headers,
            SheetDataSource::Lazy { data, .. } => &data.headers,
        }
    }

    fn width(&self) -> usize {
        match self {
            SheetDataSource::Eager(data) => data.width,
            SheetDataSource::Lazy { data, .. } => data.width,
        }
    }

    fn height(&self) -> usize {
        match self {
            SheetDataSource::Eager(data) => data.height,
            SheetDataSource::Lazy { data, .. } => data.height,
        }
    }

    /// Fetches rows with automatic cache management
    fn get_rows(
        &mut self,
        start: usize,
        count: usize,
    ) -> (&[Vec<CellValue>], &[Vec<Option<String>>]) {
        match self {
            SheetDataSource::Eager(data) => {
                let start = start.min(data.rows.len());
                let end = start.saturating_add(count).min(data.rows.len());
                (&data.rows[start..end], &data.formulas[start..end])
            }
            SheetDataSource::Lazy {
                data,
                cache,
                cache_size,
            } => {
                // Check if we need to reload the cache
                let needs_reload = match cache {
                    None => true,
                    Some(c) => {
                        start < c.start_row
                            || start.saturating_add(count).min(data.height)
                                > c.start_row.saturating_add(c.rows.len())
                    }
                };

                if needs_reload {
                    // Load new chunk centered around the requested start
                    let cache_start = start.saturating_sub(*cache_size / 4); // Start a bit before
                    let (rows, formulas) = data.get_rows(
                        cache_start,
                        (*cache_size).max(start.saturating_sub(cache_start).saturating_add(count)),
                    );
                    *cache = Some(RowCache {
                        start_row: cache_start,
                        rows,
                        formulas,
                    });
                }

                // Return from cache
                if let Some(c) = cache {
                    let offset = start.saturating_sub(c.start_row);
                    let offset = offset.min(c.rows.len());
                    let end = offset.saturating_add(count).min(c.rows.len());
                    (&c.rows[offset..end], &c.formulas[offset..end])
                } else {
                    // Shouldn't happen, but return empty slices
                    (&[], &[])
                }
            }
        }
    }

    fn get_cell(&mut self, row: usize, col: usize) -> (Option<CellValue>, Option<String>) {
        match self {
            SheetDataSource::Eager(data) => {
                let cell = data.rows.get(row).and_then(|r| r.get(col)).cloned();
                let formula = data
                    .formulas
                    .get(row)
                    .and_then(|r| r.get(col))
                    .and_then(|f| f.clone());
                (cell, formula)
            }
            SheetDataSource::Lazy { .. } => {
                // For lazy loading, get just the one row we need
                let (rows, formulas) = self.get_rows(row, 1);
                let cell = rows.first().and_then(|r| r.get(col)).cloned();
                let formula = formulas
                    .first()
                    .and_then(|r| r.get(col))
                    .and_then(|f| f.clone());
                (cell, formula)
            }
        }
    }
}

/// Progress information for long-running operations
#[derive(Debug, Clone)]
struct ProgressInfo {
    message: String,
    current: usize,
    total: usize,
}

impl ProgressInfo {
    fn new(message: impl Into<String>, total: usize) -> Self {
        Self {
            message: message.into(),
            current: 0,
            total,
        }
    }

    fn update(&mut self, current: usize) {
        self.current = current;
    }

    fn percentage(&self) -> usize {
        (self.current * 100).checked_div(self.total).unwrap_or(100)
    }

    fn format(&self) -> String {
        let pct = self.percentage();
        format!(
            "{} {}% ({}/{})",
            self.message, pct, self.current, self.total
        )
    }
}

/// TUI application state
pub(crate) struct TuiState {
    workbook: Workbook,
    sheet_names: Vec<String>,
    current_sheet_index: usize,
    sheet_data: SheetDataSource,
    should_quit: bool,
    cursor_row: usize,               // Current row (0-indexed in data)
    cursor_col: usize,               // Current column (0-indexed)
    scroll_offset: usize,            // Vertical scroll offset
    horizontal_scroll_offset: usize, // Horizontal scroll offset
    horizontal_scroll_enabled: bool, // Whether horizontal scrolling is enabled
    column_widths: Vec<usize>,       // Cached column widths for horizontal scroll
    show_help: bool,                 // Help overlay visible
    show_cell_detail: bool,          // Cell detail popup visible
    cell_detail_scroll: usize,       // Scroll offset for cell detail popup
    // Search state
    search_mode: bool, // Whether we're in search input mode
    search_task: Option<crate::search::Search>,
    search_limited: bool,
    search_complete: bool,
    search_query: String,                // Current search query
    search_matches: Vec<(usize, usize)>, // List of (row, col) matches
    current_match_index: Option<usize>,  // Index in search_matches
    // Jump mode state
    jump_mode: bool,    // Whether we're in jump input mode
    jump_input: String, // Current jump input (row number or cell address)
    // Short-lived notices for clipboard, navigation and loading errors.
    copy_feedback: Option<(String, Instant)>,
    // Progress state
    progress: Option<ProgressInfo>, // Current operation progress
    excel_colors: bool,             // Show workbook colors instead of monochrome cells.
    original_colors_loaded: bool,
    // Config state
    config: crate::config::Config, // User configuration
}

impl TuiState {
    const LAZY_LOADING_THRESHOLD: usize = 1000; // Use lazy loading for sheets with >1000 rows
    const ROW_CACHE_SIZE: usize = 200; // Cache 200 rows at a time for lazy loading

    pub fn new(
        mut workbook: Workbook,
        initial_sheet_name: &str,
        config: &crate::config::Config,
        horizontal_scroll: bool,
    ) -> Result<Self> {
        let format_error = workbook.enable_number_formats().err();
        let sheet_names = workbook.sheet_names();
        let current_sheet_index = sheet_names
            .iter()
            .position(|name| name == initial_sheet_name)
            .ok_or_else(|| anyhow::anyhow!("Sheet not found: {initial_sheet_name}"))?;

        let sheet_data = Self::load_sheet(&mut workbook, initial_sheet_name)?;

        let mut state = Self {
            workbook,
            sheet_names,
            current_sheet_index,
            sheet_data,
            should_quit: false,
            cursor_row: 0,
            cursor_col: 0,
            scroll_offset: 0,
            horizontal_scroll_offset: 0,
            horizontal_scroll_enabled: horizontal_scroll,
            column_widths: Vec::new(),
            show_help: false,
            show_cell_detail: false,
            cell_detail_scroll: 0,
            search_mode: false,
            search_task: None,
            search_limited: false,
            search_complete: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            current_match_index: None,
            jump_mode: false,
            jump_input: String::new(),
            copy_feedback: format_error
                .map(|error| (format!("Showing raw numbers: {error}"), Instant::now())),
            progress: None,
            excel_colors: false,
            original_colors_loaded: false,
            config: config.clone(),
        };

        // Calculate column widths if horizontal scrolling is enabled
        if horizontal_scroll {
            state.column_widths = state.calculate_column_widths();
        }

        Ok(state)
    }

    fn current_sheet_name(&self) -> &str {
        &self.sheet_names[self.current_sheet_index]
    }
    fn toggle_colors(&mut self) -> Result<()> {
        if !self.excel_colors && !self.original_colors_loaded {
            let name = self.current_sheet_name().to_owned();
            self.workbook.prepare_colors(&name)?;
            self.original_colors_loaded = true;
        }
        self.excel_colors = !self.excel_colors;
        Ok(())
    }

    fn switch_to_next_sheet(&mut self) -> Result<()> {
        self.switch_sheet((self.current_sheet_index + 1) % self.sheet_names.len())
    }

    fn switch_to_prev_sheet(&mut self) -> Result<()> {
        self.switch_sheet(if self.current_sheet_index == 0 {
            self.sheet_names.len() - 1
        } else {
            self.current_sheet_index - 1
        })
    }

    fn load_sheet(workbook: &mut Workbook, name: &str) -> Result<SheetDataSource> {
        let data = workbook.load_sheet_lazy(name)?;
        Ok(if data.height > Self::LAZY_LOADING_THRESHOLD {
            SheetDataSource::Lazy {
                data,
                cache: None,
                cache_size: Self::ROW_CACHE_SIZE,
            }
        } else {
            SheetDataSource::Eager(data.to_sheet_data())
        })
    }

    fn switch_sheet(&mut self, index: usize) -> Result<()> {
        if index == self.current_sheet_index {
            return Ok(());
        }
        self.sheet_data = Self::load_sheet(&mut self.workbook, &self.sheet_names[index])?;
        self.current_sheet_index = index;
        if self.horizontal_scroll_enabled {
            self.column_widths = self.calculate_column_widths();
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.scroll_offset = 0;
        self.horizontal_scroll_offset = 0;
        self.clear_search();
        self.copy_feedback = None;
        Ok(())
    }
}

/// Run the TUI application
pub fn run_tui(
    workbook: Workbook,
    sheet_name: &str,
    config: &crate::config::Config,
    horizontal_scroll: bool,
) -> Result<()> {
    let mut app = TuiState::new(workbook, sheet_name, config, horizontal_scroll)?;
    crate::terminal::with_terminal(|terminal| run_event_loop(terminal, &mut app))
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiState,
) -> Result<()> {
    loop {
        // Draw needs mutable access to app for scroll updates
        terminal.draw(|f| {
            app.render(f);
        })?;

        app.tick_search();
        if event::poll(std::time::Duration::from_millis(
            if app.search_task.is_some() { 8 } else { 100 },
        ))? {
            let event = event::read()?;
            app.handle_event(event);
        }

        if app.should_quit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_cell_address_basic() {
        assert_eq!(TuiState::parse_cell_address("A1"), Some((0, 0)));
        assert_eq!(TuiState::parse_cell_address("B2"), Some((1, 1)));
        assert_eq!(TuiState::parse_cell_address("Z26"), Some((25, 25)));
    }

    #[test]
    fn test_parse_cell_address_double_letter() {
        assert_eq!(TuiState::parse_cell_address("AA1"), Some((26, 0)));
        assert_eq!(TuiState::parse_cell_address("AB5"), Some((27, 4)));
        assert_eq!(TuiState::parse_cell_address("AZ100"), Some((51, 99)));
    }

    #[test]
    fn test_parse_cell_address_lowercase() {
        assert_eq!(TuiState::parse_cell_address("a1"), Some((0, 0)));
        assert_eq!(TuiState::parse_cell_address("b2"), Some((1, 1)));
        assert_eq!(TuiState::parse_cell_address("aa10"), Some((26, 9)));
    }

    #[test]
    fn test_parse_cell_address_invalid() {
        assert_eq!(TuiState::parse_cell_address(""), None);
        assert_eq!(TuiState::parse_cell_address("1"), None);
        assert_eq!(TuiState::parse_cell_address("A"), None);
        assert_eq!(TuiState::parse_cell_address("123"), None);
        // Note: "A1B2" actually parses as AB12, which is valid
        // Test truly invalid inputs instead
        assert_eq!(TuiState::parse_cell_address("!@#"), None);
        assert_eq!(TuiState::parse_cell_address("A-1"), None);
    }

    #[test]
    fn test_parse_cell_address_large_column() {
        // BA = 2*26 + 1 = 53 (0-indexed: 52)
        assert_eq!(TuiState::parse_cell_address("BA1"), Some((52, 0)));
        // ZZ = 26*26 + 26 = 702 (0-indexed: 701)
        assert_eq!(TuiState::parse_cell_address("ZZ1"), Some((701, 0)));
    }

    #[test]
    fn test_column_to_letter() {
        assert_eq!(TuiState::col_to_letter(0), "A");
        assert_eq!(TuiState::col_to_letter(25), "Z");
        assert_eq!(TuiState::col_to_letter(26), "AA");
        assert_eq!(TuiState::col_to_letter(16_383), "XFD");
    }
}

// Toss evaluation-only tests against the real upstream state and renderer.
#[cfg(test)]
mod toss_eval_tests {
    use super::*;
    fn app() -> TuiState {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basic.xlsx");
        TuiState::new(
            Workbook::open(path).unwrap(),
            "Data",
            &crate::config::Config::default(),
            true,
        )
        .unwrap()
    }
    fn press(app: &mut TuiState, code: KeyCode) {
        app.handle_event(Event::Key(KeyEvent::new(
            code,
            crossterm::event::KeyModifiers::NONE,
        )));
    }
    #[test]
    fn formula_cache_notes_distinguish_missing_and_empty_results() {
        fn screen(app: &mut TuiState) -> String {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect()
        }

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/explicit-empty-formula-cache.xlsx");
        let mut cached = TuiState::new(
            Workbook::open(path).unwrap(),
            "Cached",
            &crate::config::Config::default(),
            true,
        )
        .unwrap();
        for lazy in [false, true] {
            if lazy {
                cached.sheet_data = SheetDataSource::Lazy {
                    data: cached.workbook.load_sheet_lazy("Cached").unwrap(),
                    cache: None,
                    cache_size: 1,
                };
            }
            cached.cursor_col = 1;
            cached.cursor_row = 0;
            for (note, formula) in [
                ("No cached result", "A2*2"),
                ("Cached empty string", r#"IF(1,"","")"#),
            ] {
                let status = screen(&mut cached);
                assert!(status.contains(&format!("Formula · {note}")), "{status}");
                press(&mut cached, KeyCode::Enter);
                let detail = screen(&mut cached);
                assert!(detail.contains(&format!("Value: {note}")), "{detail}");
                assert!(detail.contains(formula), "{detail}");
                press(&mut cached, KeyCode::Esc);
                press(&mut cached, KeyCode::Down);
            }
            press(&mut cached, KeyCode::Left);
            assert!(!screen(&mut cached).contains("Formula ·"));
        }

        let mut normal = app();
        normal.cursor_col = 3;
        let status = screen(&mut normal);
        assert!(status.contains("84") && !status.contains("Formula ·"));
        press(&mut normal, KeyCode::Enter);
        let detail = screen(&mut normal);
        assert!(
            detail.contains("B2*2") && detail.contains("Value: 84"),
            "{detail}"
        );
        // D3 has no formula and no value.
        press(&mut normal, KeyCode::Esc);
        press(&mut normal, KeyCode::Down);
        assert_eq!(normal.current_cell_address(), "D3");
        assert!(!screen(&mut normal).contains("Formula ·"));
        press(&mut normal, KeyCode::Enter);
        assert!(screen(&mut normal).contains("Value: (empty)"));
    }
    #[test]
    fn actual_renderer_navigation_sheet_search_and_quit() {
        let mut app = app();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Alpha"), "actual first sheet render");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.cursor_row, 1);
        press(&mut app, KeyCode::Char('/'));
        for c in "needle".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        while app.search_task.is_some() {
            app.tick_search();
        }
        assert_eq!(app.search_matches, vec![(2, 2)]);
        assert_eq!(app.cursor_row, 2);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.current_sheet_name(), "Second");
        terminal.draw(|frame| app.render(frame)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("second-only"), "actual second sheet render");
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }
    #[test]
    fn end_shows_the_complete_last_cell_in_one_frame() {
        let mut app = app();
        let width = 1024;
        let mut row = vec![CellValue::String("abc".into()); width];
        row[width - 1] = CellValue::String("last".into());
        app.sheet_data = SheetDataSource::Eager(SheetData {
            headers: vec!["Col".into(); width],
            rows: vec![row],
            formulas: vec![vec![None; width]],
            width,
            height: 1,
            data_start: (1, 0),
        });
        app.column_widths = app.calculate_column_widths();
        press(&mut app, KeyCode::End);
        // Eight cells fit "abc", one separator and "last" exactly.
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(12, 14)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.horizontal_scroll_offset, width - 2);
        let buffer = terminal.backend().buffer();
        for (i, c) in "last".chars().enumerate() {
            let cell = &buffer[(6 + i as u16, 4)];
            assert_eq!(cell.symbol(), c.to_string());
            assert_eq!(cell.bg, ratatui::style::Color::Blue);
        }
        app.update_horizontal_scroll(0);
        assert_eq!(app.visible_columns(0), width - 1..width);
        press(&mut app, KeyCode::Home);
        assert_eq!(app.visible_columns(7), 0..2);
        assert_eq!(app.visible_columns(6), 0..1);
    }
    #[test]
    fn help_describes_the_active_column_header() {
        let mut app = app();
        press(&mut app, KeyCode::Char('?'));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 70)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Current column header"));
        assert!(!text.contains("Current row highlight"));
    }
    #[test]
    fn feedback_fits_tiny_terminals_and_long_unicode_messages() {
        let mut app = app();
        app.copy_feedback = Some(("界".repeat(21845), Instant::now()));
        for (w, h) in [(1, 1), (16, 6), (80, 24)] {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
        }
    }
    #[test]
    fn failed_sheet_switch_shows_the_whole_reason_on_narrow_terminals() {
        let mut app = app();
        // A missing target named "cell" reproduces the 47-column cell-read error.
        app.sheet_names[1] = "cell".into();
        press(&mut app, KeyCode::Tab);
        let expected = "Sheet switch failed: cannot read worksheet cell";
        for width in [28, 48, 49, 100] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
            let lines: Vec<String> = terminal
                .backend()
                .buffer()
                .content
                .chunks(width as usize)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect();
            if width >= 49 {
                assert!(lines.iter().any(|line| line.contains(expected)), "{width}");
            } else {
                let notice = lines
                    .iter()
                    .skip_while(|line| !line.contains("Notice"))
                    .skip(1)
                    .take_while(|line| !line.starts_with('└'))
                    .map(|line| line.trim_matches('│').trim())
                    .collect::<Vec<_>>()
                    .join(" ");
                assert_eq!(notice.trim(), expected, "{width}");
            }
        }
    }
    #[test]
    fn column_widths_match_terminal_cells_for_headers_and_values() {
        let mut app = app();
        app.sheet_data = SheetDataSource::Eager(SheetData {
            headers: ["姓名", "ID", "C", "D"].map(String::from).to_vec(),
            rows: vec![vec![
                CellValue::String("A".into()),
                CellValue::String("张三1".into()),
                CellValue::String("e\u{301}ab".into()),
                CellValue::String("字".repeat(16)),
            ]],
            formulas: vec![vec![None; 4]],
            width: 4,
            height: 1,
            data_start: (1, 0),
        });
        app.column_widths = app.calculate_column_widths();
        assert_eq!(app.column_widths, [4, 5, 3, 30]);

        // Horizontal scrolling keeps the visible header aligned with its row.
        app.horizontal_scroll_offset = 1;
        app.cursor_col = 1;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(48, 14)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(2, 2)].symbol(), "I");
        assert_eq!(buffer[(2, 4)].symbol(), "张");
        assert_eq!(buffer[(4, 4)].symbol(), "三");
        assert_eq!(buffer[(6, 4)].symbol(), "1");
        assert_eq!(buffer[(7, 4)].symbol(), "│");
    }
    #[test]
    fn narrow_terminal_and_cell_detail_render_without_panic() {
        let mut app = app();
        press(&mut app, KeyCode::Enter);
        assert!(app.show_cell_detail);
        for (w, h) in [(20, 8), (1, 1), (80, 24)] {
            let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
        }
    }
}

#[cfg(test)]
mod toss_repair_ui_tests {
    use super::*;
    fn fixture(n: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(n)
    }
    #[test]
    fn offset_address_jump_and_actual_detail_render() {
        let mut app = TuiState::new(
            Workbook::open(fixture("offset.xlsx")).unwrap(),
            "Offset",
            &crate::config::Config::default(),
            true,
        )
        .unwrap();
        assert_eq!(app.current_cell_address(), "D6");
        app.jump_input = "E6".into();
        app.perform_jump();
        assert_eq!((app.cursor_row, app.cursor_col), (0, 1));
        assert_eq!(app.current_cell_address(), "E6");
        app.handle_event(Event::Key(KeyEvent::new(
            KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("1+2"));
        assert!(TuiState::parse_cell_address("A0").is_none());
        assert!(TuiState::parse_cell_address("A1B2").is_none());
        assert!(TuiState::parse_cell_address("AAAAAAAAAAAAAAAAAAAA1").is_none());
    }
    #[test]
    fn csv_no_header_renders_first_row_at_a1() {
        let wb = Workbook::open_with_options(fixture("edge.csv"), true, None).unwrap();
        let mut app = TuiState::new(wb, "edge", &crate::config::Config::default(), true).unwrap();
        assert_eq!(app.current_cell_address(), "A1");
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("00123"));
    }
    #[test]
    fn lazy_cache_returns_complete_multi_chunk_requests() {
        let mut app = TuiState::new(
            Workbook::open(fixture("rows-10000.xlsx")).unwrap(),
            "Rows",
            &crate::config::Config::default(),
            true,
        )
        .unwrap();
        for (start, count) in [(0, 3), (150, 500), (9800, 500)] {
            let (rows, _) = app.sheet_data.get_rows(start, count);
            assert_eq!(rows.len(), count.min(10000 - start));
            assert_eq!(rows[0][0].to_raw_string(), format!("row-{start:06}"));
        }
    }
}

#[cfg(test)]
mod toss_search_tests {
    use super::*;
    fn app() -> TuiState {
        let p =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rows-10000.xlsx");
        TuiState::new(
            Workbook::open(p).unwrap(),
            "Rows",
            &crate::config::Config::default(),
            true,
        )
        .unwrap()
    }
    fn key(app: &mut TuiState, k: KeyCode) {
        app.handle_event(Event::Key(KeyEvent::new(
            k,
            crossterm::event::KeyModifiers::NONE,
        )));
    }
    fn finish(app: &mut TuiState) {
        let mut ticks = 0;
        while app.search_task.is_some() {
            app.tick_search();
            ticks += 1;
            assert!(ticks < 10000);
        }
    }
    #[test]
    fn typing_does_not_scan_and_running_search_can_be_cancelled() {
        let mut app = app();
        key(&mut app, KeyCode::Char('/'));
        for c in "not-found".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        assert!(app.search_task.is_none());
        assert!(app.search_matches.is_empty());
        assert!(app.progress.is_none());
        key(&mut app, KeyCode::Enter);
        assert!(app.search_task.is_some());
        app.tick_search();
        assert!(app.search_task.is_some());
        key(&mut app, KeyCode::Esc);
        assert!(app.search_task.is_none());
        assert!(app.search_matches.is_empty());
        assert!(!app.should_quit);
        assert!(app.progress.is_none());
        app.tick_search();
        assert!(app.search_matches.is_empty());
    }
    #[test]
    fn result_cap_visible_and_matches_sorted_for_binary_highlights() {
        let mut app = app();
        app.search_query = "row-".into();
        app.perform_search();
        finish(&mut app);
        assert_eq!(app.search_matches.len(), crate::search::MAX_RESULTS);
        assert!(app.search_limited);
        assert!(app.search_matches.windows(2).all(|w| w[0] < w[1]));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(240, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("result limit reached"));
        app.clear_search();
        app.search_query = "row-000499".into();
        app.perform_search();
        finish(&mut app);
        assert_eq!(app.search_matches, [(499, 0)]);
        assert!(!app.search_limited);
    }
    #[test]
    fn unicode_query_byte_limit_and_literal_metacharacters() {
        assert!(crate::search::Search::new(&"中".repeat(1400)).is_err());
        let search = crate::search::Search::new("A.*中").unwrap();
        assert!(search.matches("a.*中文"));
        assert!(!search.matches("abcd中文"));
        let mut app = app();
        key(&mut app, KeyCode::Char('/'));
        for _ in 0..1500 {
            key(&mut app, KeyCode::Char('中'));
        }
        assert!(app.search_query.len() <= crate::search::MAX_QUERY_BYTES);
    }
}

#[cfg(test)]
#[path = "color_ui_tests.rs"]
mod color_ui_tests;
