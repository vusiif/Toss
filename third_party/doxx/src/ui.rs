use anyhow::Result;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    buffer::CellDiffOption,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState, Wrap,
    },
    Frame, Terminal,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, IsTerminal};

use crate::{
    document::*,
    keymap::{Action, KeyBinding, Keymap},
    widgets::{DocumentWidget, LayoutCache},
};
use toss_term_image::{picker::Picker, protocol::StatefulProtocol};

pub type ImageProtocols = HashMap<usize, StatefulProtocol>;

/// Original document images in reading order, independent of platform windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentImageRequest {
    pub images: Vec<std::path::PathBuf>,
    pub index: usize,
}

#[derive(Debug, Clone, Default)]
pub struct AppOptions {
    pub outline: bool,
    pub page: Option<usize>,
    pub search: Option<String>,
    pub color: bool,
    pub images: bool,
    pub epub: bool,
    pub image_budget: Option<crate::image_budget::ImageBudgetPolicy>,
}

pub struct App {
    epub: bool,
    pub document: Document,
    pub current_view: ViewMode,
    pub scroll_offset: usize,
    pub search_query: String,
    pub search_results: Vec<SearchResult>,
    pub backup_search_results: Vec<SearchResult>,
    pub current_search_index: usize,
    pub outline_state: ListState,
    pub show_help: bool,
    pub status_message: Option<String>,
    pub color_enabled: bool,
    pub image_picker: Option<Picker>,
    pub image_open_requested: bool,
    pub pdf_available: bool,
    pub pdf_open_requested: bool,
    pub page_line_offset: usize,
    pub next_page_position: Option<(usize, usize)>,
    pub page_size: (u16, u16),
    page_history: Vec<(usize, usize)>,
    pub image_protocols: ImageProtocols,
    lazy_images: bool,
    image_lru: VecDeque<usize>,
    pub image_placeholders: HashMap<usize, String>,
    pub budget_tracker: crate::image_budget::ImageBudgetTracker,
    pub layout_cache: LayoutCache,
    pub keymap: Keymap,
}

#[derive(Debug, Clone, Default)]
pub enum ViewMode {
    #[default]
    Document,
    Outline,
    Search,
    #[allow(dead_code)]
    Help,
}

impl App {
    pub fn new(document: Document, options: &AppOptions) -> Self {
        let (initial_scroll, initial_search, initial_view) = (0, String::new(), ViewMode::Document);
        let policy = options.image_budget.unwrap_or_default();

        let mut app = Self {
            epub: options.epub,
            document,
            current_view: initial_view,
            scroll_offset: initial_scroll,
            search_query: initial_search.clone(),
            search_results: Vec::new(),
            backup_search_results: Vec::new(),
            current_search_index: 0,
            outline_state: ListState::default(),
            show_help: false,
            status_message: None,
            color_enabled: options.color,
            image_picker: None,
            image_open_requested: false,
            pdf_available: false,
            pdf_open_requested: false,
            page_line_offset: 0,
            next_page_position: None,
            page_size: (80, 20),
            page_history: Vec::new(),
            keymap: Keymap::default(),
            image_protocols: HashMap::new(),
            lazy_images: false,
            image_lru: VecDeque::new(),
            image_placeholders: HashMap::new(),
            budget_tracker: crate::image_budget::ImageBudgetTracker::new(policy),
            layout_cache: LayoutCache::new(),
        };

        if options.outline {
            app.current_view = ViewMode::Outline;
        }

        if let Some(search) = &options.search {
            app.search_query = search.clone();
            app.refresh_search();
            app.current_view = ViewMode::Search;
        }

        if let Some(page) = options.page {
            let elements_per_page = 10;
            app.scroll_offset = (page.saturating_sub(1)) * elements_per_page;
        }

        if options.images {
            app.init_image_support();
        }

        app
    }

    /// Interactive path: retain encoded package images, decode only at a page
    /// boundary. `new` retains its eager behavior for library compatibility.
    /// Skip terminal capability probing when the document has no displayable
    /// images so plain-text documents do not wait on silent terminals.
    pub fn new_lazy(document: Document, options: &AppOptions) -> Self {
        let mut opts = options.clone();
        opts.images = false;
        let mut app = Self::new(document, &opts);
        if options.images {
            app.lazy_images = true;
            if app.has_displayable_images() {
                app.image_picker = Some(crate::picker::detect());
            }
        }
        app
    }

    fn has_displayable_images(&self) -> bool {
        self.document.elements.iter().any(|element| {
            matches!(
                element,
                DocumentElement::Image {
                    image_path: Some(_),
                    ..
                }
            )
        })
    }

    pub fn new_with_policy(
        document: Document,
        options: &AppOptions,
        policy: crate::image_budget::ImageBudgetPolicy,
    ) -> Self {
        let mut opts = options.clone();
        opts.image_budget = Some(policy);
        Self::new(document, &opts)
    }

    pub fn init_image_support(&mut self) {
        let picker = self.has_displayable_images().then(crate::picker::detect);
        // Process all images in the document stably keyed by element index
        for (idx, element) in self.document.elements.iter().enumerate() {
            if let DocumentElement::Image { image_path, .. } = element {
                if let (Some(path), Some(picker)) = (image_path, picker.as_ref()) {
                    match self.budget_tracker.load_and_decode_element(idx, path) {
                        Ok(dyn_img) => {
                            let protocol = picker.new_resize_protocol(dyn_img);
                            self.image_protocols.insert(idx, protocol);
                        }
                        Err(rejection) => {
                            self.image_placeholders
                                .insert(idx, rejection.to_reason_string());
                        }
                    }
                } else {
                    self.image_placeholders
                        .insert(idx, "image not extracted".to_string());
                }
            }
        }

        self.image_picker = picker;
    }

    pub fn refresh_search(&mut self) {
        let outcome =
            crate::document::search_document_with_status(&self.document, &self.search_query);
        self.search_results = outcome.results;
        self.status_message=outcome.error.or_else(||outcome.limited.then(||format!("Search limit reached: showing first {} matches (up to 4096 results / 16 MiB retained text)",self.search_results.len())));
    }

    fn focus_search_result(&mut self) {
        self.reset_page_anchor();
        if let Some(result) = self.search_results.get(self.current_search_index) {
            self.scroll_offset = result.element_index;
            self.page_line_offset = DocumentWidget::search_line(
                &self.document.elements[result.element_index],
                result,
                self.page_size.0.max(1),
            );
        }
    }

    pub fn next_search_result(&mut self) {
        self.reset_page_anchor();
        if !self.search_results.is_empty() {
            self.current_search_index = (self.current_search_index + 1) % self.search_results.len();
            if let Some(result) = self.search_results.get(self.current_search_index) {
                self.scroll_offset = result.element_index;
                self.page_line_offset = DocumentWidget::search_line(
                    &self.document.elements[result.element_index],
                    result,
                    self.page_size.0.max(1),
                );
            }
        }
    }

    pub fn prev_search_result(&mut self) {
        self.reset_page_anchor();
        if !self.search_results.is_empty() {
            self.current_search_index = if self.current_search_index == 0 {
                self.search_results.len() - 1
            } else {
                self.current_search_index - 1
            };
            if let Some(result) = self.search_results.get(self.current_search_index) {
                self.scroll_offset = result.element_index;
                self.page_line_offset = DocumentWidget::search_line(
                    &self.document.elements[result.element_index],
                    result,
                    self.page_size.0.max(1),
                );
            }
        }
    }

    pub fn jump_image(&mut self, forward: bool) {
        let target = if forward {
            self.document
                .elements
                .iter()
                .enumerate()
                .find(|(i, e)| {
                    *i > self.scroll_offset && matches!(e, DocumentElement::Image { .. })
                })
                .map(|(i, _)| i)
        } else {
            self.document
                .elements
                .iter()
                .enumerate()
                .rev()
                .find(|(i, e)| {
                    *i < self.scroll_offset && matches!(e, DocumentElement::Image { .. })
                })
                .map(|(i, _)| i)
        };
        if let Some(index) = target {
            self.scroll_offset = index;
            self.status_message =
                Some("Image selected — Enter opens original; < > selects images".into());
            self.reset_page_anchor();
        } else {
            self.status_message = Some("No more images in this direction".into());
        }
    }

    /// Consume a key request once. Only images admitted by the document decode
    /// budget can enter the native viewer; external/missing/rejected images cannot.
    pub fn take_image_request(&mut self) -> Option<DocumentImageRequest> {
        if !std::mem::take(&mut self.image_open_requested) {
            return None;
        }
        let target = self
            .document
            .elements
            .iter()
            .enumerate()
            .skip(self.scroll_offset)
            .find(|(_, e)| matches!(e, DocumentElement::Image { .. }))
            .map(|(i, _)| i);
        let Some(target) = target else {
            self.status_message = Some("No image at or after the current position".into());
            return None;
        };
        if self.lazy_images {
            if let Some(DocumentElement::Image {
                image_path: Some(path),
                ..
            }) = self.document.elements.get(target)
            {
                if let Some(picker) = &self.image_picker {
                    if let Err(reason) = load_cached_image(
                        target,
                        path,
                        &mut self.image_protocols,
                        &mut self.budget_tracker,
                        picker,
                        &mut self.image_lru,
                        &HashSet::new(),
                    ) {
                        self.status_message = Some(format!("Cannot open image: {reason}"));
                        return None;
                    }
                }
            }
        }
        if !self.image_protocols.contains_key(&target) {
            let reason = self
                .image_placeholders
                .get(&target)
                .map(String::as_str)
                .unwrap_or("image preview unavailable");
            self.status_message = Some(format!("Cannot open image: {reason}"));
            return None;
        }
        let mut images = Vec::new();
        let mut index = 0;
        for (i, element) in self.document.elements.iter().enumerate() {
            if self.lazy_images || self.image_protocols.contains_key(&i) {
                if let DocumentElement::Image {
                    image_path: Some(path),
                    ..
                } = element
                {
                    if self.lazy_images && self.budget_tracker.validate_image(path).is_err() {
                        continue;
                    }
                    if i == target {
                        index = images.len();
                    }
                    images.push(path.clone());
                }
            }
        }
        Some(DocumentImageRequest { images, index })
    }

    pub fn scroll_up(&mut self) {
        self.reset_page_anchor();
        self.scroll_offset = self.scroll_offset.saturating_sub(1);
    }

    pub fn scroll_down(&mut self) {
        self.reset_page_anchor();
        if self.scroll_offset + 1 < self.document.elements.len() {
            self.scroll_offset += 1;
        }
    }

    fn reset_page_anchor(&mut self) {
        self.page_line_offset = 0;
        self.next_page_position = None;
        self.page_history.clear();
    }

    pub fn turn_page(&mut self, forward: bool) {
        let position = (self.scroll_offset, self.page_line_offset);
        let next = if forward {
            if let Some(next) = self.next_page_position {
                self.page_history.push(position);
                Some(next)
            } else {
                None
            }
        } else {
            Some(self.page_history.pop().unwrap_or_else(|| {
                DocumentWidget::previous_page_position_with_images(
                    &self.document.elements,
                    self.scroll_offset,
                    self.page_line_offset,
                    self.page_size.0,
                    self.page_size.1,
                    |index| {
                        if !self.lazy_images {
                            return self.image_protocols.contains_key(&index);
                        }
                        if self.image_placeholders.get(&index).is_some_and(|reason| {
                            !reason.starts_with("cumulative budget exceeded")
                                && !reason.starts_with("image cache capacity exceeded")
                        }) {
                            return false;
                        }
                        matches!(&self.document.elements[index], DocumentElement::Image {
                            image_path: Some(path), ..
                        } if self.budget_tracker.validate_image(path).is_ok())
                    },
                )
            }))
        };
        if let Some((element, line)) = next {
            self.scroll_offset = element;
            self.page_line_offset = line;
            self.next_page_position = None;
        }
    }

    pub fn copy_content(&mut self) {
        self.status_message = Some("Copy is not available in offline embedded mode.".to_string());
    }

    pub fn clear_status_message(&mut self) {
        self.status_message = None;
    }

    pub fn toggle_search_state(&mut self) {
        if self.search_query.is_empty() {
            return;
        }
        // Toggles search state: clears results if active, restores backup if inactive.
        if !self.search_results.is_empty() {
            self.backup_search_results = self.search_results.clone();
            self.search_results.clear();
        } else if !self.backup_search_results.is_empty() {
            self.search_results = self.backup_search_results.clone();
            self.backup_search_results.clear();
        }
    }

    /// Pure key handling state transition. Returns true if the app should quit.
    pub fn handle_key_event(&mut self, key: crossterm::event::KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }

        // In search mode, text typing and search control keys take precedence
        if matches!(self.current_view, ViewMode::Search) {
            match key.code {
                KeyCode::Esc => {
                    self.current_view = ViewMode::Document;
                    return false;
                }
                KeyCode::Enter => {
                    self.focus_search_result();
                    self.current_view = ViewMode::Document;
                    return false;
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.refresh_search();
                    self.current_search_index = 0;
                    return false;
                }
                KeyCode::Up => {
                    self.prev_search_result();
                    return false;
                }
                KeyCode::Down => {
                    self.next_search_result();
                    return false;
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL)
                        && !key.modifiers.contains(crossterm::event::KeyModifiers::ALT) =>
                {
                    self.search_query.push(c);
                    self.refresh_search();
                    self.current_search_index = 0;
                    return false;
                }
                KeyCode::Char('c')
                    if key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL) =>
                {
                    self.current_view = ViewMode::Document;
                    return false;
                }
                KeyCode::Char('u')
                    if key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL) =>
                {
                    self.search_query.clear();
                    self.refresh_search();
                    self.current_search_index = 0;
                    return false;
                }
                _ => {
                    return false;
                }
            }
        }

        if matches!(self.current_view, ViewMode::Document)
            && !self.show_help
            && !key.modifiers.intersects(
                crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::ALT,
            )
        {
            match key.code {
                KeyCode::F(5) if !self.epub => {
                    if self.pdf_available {
                        self.pdf_open_requested = true;
                    } else {
                        self.status_message = Some(
                            "PDF preview is unavailable in this build. Use a Windows or Linux build with word-pdf enabled.".into(),
                        );
                    }
                    return false;
                }
                KeyCode::Left => {
                    self.turn_page(false);
                    return false;
                }
                KeyCode::Right => {
                    self.turn_page(true);
                    return false;
                }
                KeyCode::Char('<') => {
                    self.jump_image(false);
                    return false;
                }
                KeyCode::Char('>') => {
                    self.jump_image(true);
                    return false;
                }
                KeyCode::Enter => {
                    self.image_open_requested = true;
                    return false;
                }
                _ => {}
            }
        }

        // Global mode (Document, Outline, Help)
        let binding = KeyBinding::new(key.code, key.modifiers);
        let action = self.keymap.get_action(&binding);

        if let Some(action) = action {
            if self.status_message.is_some() && action != Action::Copy {
                self.clear_status_message();
            }
            let old_offset = self.scroll_offset;
            let result = handle_action(self, action);
            if self.scroll_offset != old_offset
                && !matches!(action, Action::PageUp | Action::PageDown)
            {
                self.reset_page_anchor();
            }
            return result;
        }

        false
    }
}

/// RAII guard to safely manage terminal raw mode, alternate screen, and mouse capture.
/// Guarantees restoration of the terminal on Drop even on errors, early exits, or panics.
pub struct TerminalGuard {
    #[cfg(windows)]
    console: crossterm_winapi::ConsoleMode,
    #[cfg(windows)]
    input_mode: u32,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        #[cfg(windows)]
        let console =
            crossterm_winapi::ConsoleMode::from(crossterm_winapi::Handle::current_in_handle()?);
        #[cfg(windows)]
        let input_mode = console.mode()?;
        enable_raw_mode()?;
        let guard = Self {
            #[cfg(windows)]
            console,
            #[cfg(windows)]
            input_mode,
        };
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = execute!(
            stdout,
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
        // Crossterm restores the Windows mode it saw after raw mode was enabled.
        #[cfg(windows)]
        let _ = self.console.set_mode(self.input_mode);
    }
}

/// Output the entire document content in plain text to stdout without ANSI escape codes
pub fn print_document_plain(document: &Document) -> io::Result<()> {
    use std::io::Write;
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for element in &document.elements {
        // Redirected text must preserve cell contents, not terminal-width layout.
        match element {
            DocumentElement::Paragraph { runs } => {
                for run in runs {
                    write!(output, "{}", run.text)?;
                }
                writeln!(output)?;
            }
            DocumentElement::Table { table } => {
                for row in std::iter::once(&table.headers).chain(table.rows.iter()) {
                    if row.is_empty() {
                        continue;
                    }
                    for (index, cell) in row.iter().enumerate() {
                        if index > 0 {
                            write!(output, "\t")?;
                        }
                        write!(output, "{}", cell.content)?;
                    }
                    writeln!(output)?;
                }
            }
            _ => {
                for line in crate::widgets::document::render_element_to_text(element, 80) {
                    writeln!(output, "{line}")?;
                }
            }
        }
    }
    Ok(())
}

/// The host owns native windows. Keep the document and its temporary image
/// session alive while the callback runs, then redraw the same reading state.
pub fn run_toss_viewer_with_images(
    document: Document,
    options: &AppOptions,
    open_image: impl FnMut(&DocumentImageRequest) -> io::Result<()>,
) -> io::Result<()> {
    run_toss_viewer_with_previews(document, options, open_image, None)
}

/// Optional host callback for full-document PDF preview. Conversion is strictly
/// on demand; search input and the reading state remain owned by this app.
pub fn run_toss_viewer_with_previews(
    document: Document,
    options: &AppOptions,
    mut open_image: impl FnMut(&DocumentImageRequest) -> io::Result<()>,
    mut open_pdf: Option<&mut dyn FnMut() -> io::Result<()>>,
) -> io::Result<()> {
    if !std::io::stdout().is_terminal() {
        return print_document_plain(&document);
    }

    let mut guard = TerminalGuard::enter()?;
    let stdout = io::stdout();
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new_lazy(document, options);
    app.pdf_available = open_pdf.is_some();

    loop {
        terminal.draw(|f| ui(f, &mut app))?;

        let help_was_open = app.show_help;
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if app.handle_key_event(key) {
                    break;
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => match app.current_view {
                    ViewMode::Document => {
                        for _ in 0..3 {
                            app.scroll_up();
                        }
                    }
                    ViewMode::Outline => {
                        let selected = app.outline_state.selected().unwrap_or(0);
                        if selected > 0 {
                            app.outline_state.select(Some(selected - 1));
                        }
                    }
                    ViewMode::Search => app.prev_search_result(),
                    ViewMode::Help => {}
                },
                MouseEventKind::ScrollDown => match app.current_view {
                    ViewMode::Document => {
                        for _ in 0..3 {
                            app.scroll_down();
                        }
                    }
                    ViewMode::Outline => {
                        let outline_len = crate::document::generate_outline(&app.document).len();
                        let selected = app.outline_state.selected().unwrap_or(0);
                        if selected + 1 < outline_len {
                            app.outline_state.select(Some(selected + 1));
                        }
                    }
                    ViewMode::Search => app.next_search_result(),
                    ViewMode::Help => {}
                },
                _ => {}
            },
            Event::Resize(_, _) => {}
            _ => {}
        }
        if help_was_open && !app.show_help {
            // A sixel or iTerm2 picture is sent whole from its first cell, so the
            // cell diff cannot restore just the part the help window covered.
            repaint_all(&mut terminal)?;
        }
        if let Some(request) = app.take_image_request() {
            drop(guard);
            let result = open_image(&request);
            guard = TerminalGuard::enter()?;
            repaint_all(&mut terminal)?;
            app.status_message = Some(match result {
                Ok(()) => "Returned from original image — reading position preserved".into(),
                Err(error) => format!("Cannot open original image: {error}"),
            });
        }
        if std::mem::take(&mut app.pdf_open_requested) {
            app.status_message = Some("Preparing full-document PDF…".into());
            terminal.draw(|f| ui(f, &mut app))?;
            // Suspend terminal input while the host owns the native window.
            drop(guard);
            let result = match open_pdf.as_mut() {
                Some(open) => open(),
                None => Err(io::Error::other("PDF preview is unavailable")),
            };
            guard = TerminalGuard::enter()?;
            repaint_all(&mut terminal)?;
            app.status_message = Some(match result {
                Ok(()) => "Returned from PDF — reading position preserved".into(),
                Err(error) => format!("Cannot preview PDF: {error}"),
            });
        }
    }

    drop(guard);
    Ok(())
}

/// Clear the screen and send every cell again on the next draw.
///
/// `Terminal::clear` would first ask the terminal where the cursor is, which
/// fails on one that does not answer. A resize to the same size does not ask.
fn repaint_all(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let size = terminal.size()?;
    terminal.resize(size.into())
}

/// Returns true if the app should quit.
fn handle_action(app: &mut App, action: Action) -> bool {
    match action {
        Action::Quit => return true,
        Action::Escape => match app.current_view {
            ViewMode::Search | ViewMode::Outline => app.current_view = ViewMode::Document,
            ViewMode::Help => {
                app.show_help = false;
                app.current_view = ViewMode::Document;
            }
            ViewMode::Document => {}
        },
        Action::ScrollUp | Action::ScrollDown if matches!(app.current_view, ViewMode::Outline) => {
            let count = crate::document::generate_outline(&app.document).len();
            if count != 0 {
                let selected = match app.outline_state.selected() {
                    Some(index) if action == Action::ScrollDown => (index + 1).min(count - 1),
                    Some(index) => index.saturating_sub(1),
                    None => 0,
                };
                app.outline_state.select(Some(selected));
            }
        }
        Action::ScrollUp => app.scroll_up(),
        Action::ScrollDown => app.scroll_down(),
        Action::PageUp => app.turn_page(false),
        Action::PageDown => app.turn_page(true),
        Action::GotoStart => app.scroll_offset = 0,
        Action::GotoEnd => {
            app.scroll_offset = app.document.elements.len().saturating_sub(1);
        }
        Action::ToggleOutline => {
            app.current_view = ViewMode::Outline;
            if app.outline_state.selected().is_none()
                && !crate::document::generate_outline(&app.document).is_empty()
            {
                app.outline_state.select(Some(0));
            }
        }
        Action::EnterSearch => app.current_view = ViewMode::Search,
        Action::ToggleHelp => app.show_help = !app.show_help,
        Action::ToggleSearchState => app.toggle_search_state(),
        Action::SearchNext => {
            if !app.search_results.is_empty() {
                app.next_search_result();
            }
        }
        Action::SearchPrevious => {
            if !app.search_results.is_empty() {
                app.prev_search_result();
            }
        }
        Action::Copy => app.copy_content(),
        Action::OutlineSelect => {
            if let Some(selected) = app.outline_state.selected() {
                if let Some(item) = crate::document::generate_outline(&app.document).get(selected) {
                    app.scroll_offset = item.element_index;
                    app.current_view = ViewMode::Document;
                }
            }
        }
        Action::SearchDeleteChar => {
            app.search_query.pop();
            app.refresh_search();
            app.current_search_index = 0;
        }
    }
    false
}

fn ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(3)])
        .split(f.area());

    // Main content area
    match app.current_view {
        ViewMode::Document => render_document(f, chunks[0], app),
        ViewMode::Outline => render_outline(f, chunks[0], app),
        ViewMode::Search => render_search(f, chunks[0], app),
        ViewMode::Help => render_help(f, chunks[0], app),
    }

    // Status bar
    render_status_bar(f, chunks[1], app);

    // Help overlay
    if app.show_help {
        render_help_overlay(f, app);
    }
}

const MAX_CACHED_IMAGES: usize = 8;

fn load_cached_image(
    index: usize,
    path: &std::path::Path,
    protocols: &mut ImageProtocols,
    tracker: &mut crate::image_budget::ImageBudgetTracker,
    picker: &Picker,
    lru: &mut VecDeque<usize>,
    pinned: &HashSet<usize>,
) -> Result<(), crate::image_budget::ImageRejectionReason> {
    use crate::image_budget::ImageRejectionReason;
    if protocols.contains_key(&index) {
        lru.retain(|&key| key != index);
        lru.push_back(index);
        return Ok(());
    }
    if protocols.len() >= MAX_CACHED_IMAGES {
        tracker.validate_image(path)?;
    }
    loop {
        if protocols.len() < MAX_CACHED_IMAGES {
            match tracker.load_and_decode_element(index, path) {
                Ok(image) => {
                    protocols.insert(index, picker.new_resize_protocol(image));
                    lru.push_back(index);
                    return Ok(());
                }
                Err(
                    err @ ImageRejectionReason::ExceedsCumulativeBudget {
                        required_bytes,
                        max_cumulative_bytes,
                        ..
                    },
                ) => {
                    if required_bytes > max_cumulative_bytes {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        }
        let Some(position) = lru.iter().position(|key| !pinned.contains(key)) else {
            // Nothing can be evicted without invalidating this screen. The
            // budget check returns a precise transient capacity refusal.
            return if protocols.len() >= MAX_CACHED_IMAGES {
                Err(ImageRejectionReason::CacheCapacity {
                    max_images: MAX_CACHED_IMAGES,
                })
            } else {
                tracker.load_and_decode_element(index, path).map(|image| {
                    protocols.insert(index, picker.new_resize_protocol(image));
                    lru.push_back(index);
                })
            };
        };
        let victim = lru.remove(position).unwrap();
        protocols.remove(&victim);
        tracker.release_element(victim);
    }
}

pub fn render_document(f: &mut Frame, area: Rect, app: &mut App) {
    let reader = if app.epub { "EPUB" } else { "doxx" };
    let title = format!("📄 {reader} - {}", app.document.title);
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Blue));

    let inner = block.inner(area);
    if app.page_size != (inner.width, inner.height) {
        app.page_history.clear();
    }
    app.page_size = (inner.width, inner.height);
    f.render_widget(block, area);

    // Cumulative-capacity refusals are transient: a later frame can evict old
    // protocols. Format/corruption refusals remain cached for this session.
    if app.lazy_images {
        app.image_placeholders.retain(|_, reason| {
            !reason.starts_with("cumulative budget exceeded")
                && !reason.starts_with("image cache capacity exceeded")
        });
    }
    let mut failures = HashMap::new();
    let mut pinned = HashSet::new();
    let elements = &app.document.elements;
    let tracker = &mut app.budget_tracker;
    let lru = &mut app.image_lru;
    let picker = app.image_picker.as_ref();
    let lazy = app.lazy_images;
    let prior_failures = &app.image_placeholders;

    // Use DocumentWidget for unified rendering with proper text wrapping + images
    let mut doc_widget = DocumentWidget::new(&app.document.elements[..])
        .scroll_offset(app.scroll_offset)
        .color_enabled(app.color_enabled)
        .search_results(&app.search_results[..])
        .current_search_index(app.current_search_index)
        .image_placeholders(&app.image_placeholders);

    // Render the document content (text + images in single pass)
    app.next_page_position = doc_widget.render_page_loading(
        inner,
        f,
        &mut app.image_protocols,
        &mut app.layout_cache,
        app.page_line_offset,
        |index, protocols| {
            if !lazy {
                return None;
            }
            if let Some(reason) = prior_failures.get(&index) {
                return Some(reason.clone());
            }
            let result = match (&elements[index], picker) {
                (
                    DocumentElement::Image {
                        image_path: Some(path),
                        ..
                    },
                    Some(picker),
                ) => load_cached_image(index, path, protocols, tracker, picker, lru, &pinned)
                    .map_err(|err| err.to_reason_string()),
                _ => Err("image not extracted".into()),
            };
            match result {
                Ok(()) => {
                    pinned.insert(index);
                    None
                }
                Err(reason) => {
                    failures.insert(index, reason.clone());
                    Some(reason)
                }
            }
        },
    );
    app.image_placeholders.extend(failures);
    let scrollbar = Scrollbar::default()
        .orientation(ScrollbarOrientation::VerticalRight)
        .begin_symbol(Some("↑"))
        .end_symbol(Some("↓"));

    let mut scrollbar_state = ScrollbarState::default()
        .content_length(app.document.elements.len())
        .position(app.scroll_offset);

    f.render_stateful_widget(
        scrollbar,
        area.inner(Margin {
            vertical: 1,
            horizontal: 0,
        }),
        &mut scrollbar_state,
    );
}

fn render_outline(f: &mut Frame, area: Rect, app: &mut App) {
    let outline = crate::document::generate_outline(&app.document);
    let items: Vec<ListItem> = outline
        .iter()
        .map(|item| {
            let indent = "  ".repeat((item.level.saturating_sub(1)) as usize);
            let text = format!("{}{}", indent, item.title);
            ListItem::new(text)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title("📋 Document Outline")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green)),
        )
        .style(Style::default().fg(Color::White))
        .highlight_style(Style::default().bg(Color::Blue).fg(Color::White))
        .highlight_symbol("➤ ");

    f.render_stateful_widget(list, area, &mut app.outline_state);
}

fn render_search(f: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    // Search input
    let input = Paragraph::new(app.search_query.as_str())
        .style(Style::default().fg(Color::Yellow))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("🔍 Search")
                .border_style(Style::default().fg(Color::Yellow)),
        );
    f.render_widget(input, chunks[0]);

    // Search results
    let results: Vec<ListItem> = app
        .search_results
        .iter()
        .enumerate()
        .map(|(i, result)| {
            let prefix = "📄"; // Simplified for now

            let style = if i == app.current_search_index {
                Style::default().bg(Color::Blue).fg(Color::White)
            } else {
                Style::default()
            };

            // Show context around this occurrence, not the same paragraph
            // prefix for every hit. Both endpoints stay on UTF-8 boundaries.
            let mut start = result.start_pos.saturating_sub(24);
            while !result.text.is_char_boundary(start) {
                start -= 1;
            }
            let mut end = (start + 77).min(result.text.len());
            while !result.text.is_char_boundary(end) {
                end -= 1;
            }
            let display_text = format!(
                "{}{}{}",
                if start > 0 { "..." } else { "" },
                &result.text[start..end],
                if end < result.text.len() { "..." } else { "" }
            );

            ListItem::new(format!("{} {} [{}]", prefix, display_text, i + 1)).style(style)
        })
        .collect();

    let results_list = List::new(results).block(
        Block::default()
            .title(format!(
                "Results ({}/{})",
                if app.search_results.is_empty() {
                    0
                } else {
                    app.current_search_index + 1
                },
                app.search_results.len()
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow)),
    );

    f.render_widget(results_list, chunks[1]);
}

fn render_help(f: &mut Frame, area: Rect, app: &App) {
    let keymap = &app.keymap;
    let mut lines: Vec<String> = vec![
        if app.epub {
            "EPUB - Help"
        } else {
            "doxx - Help"
        }
        .to_string(),
        "".to_string(),
        "Navigation:".to_string(),
    ];

    let nav_actions: &[(Action, &str)] = &[
        (Action::ScrollUp, "Scroll up"),
        (Action::ScrollDown, "Scroll down"),
        (Action::PageUp, "Page up"),
        (Action::PageDown, "Page down"),
        (Action::GotoStart, "Go to start"),
        (Action::GotoEnd, "Go to end"),
    ];
    for (action, desc) in nav_actions {
        let keys = keymap.keys_for_action(*action);
        if !keys.is_empty() {
            lines.push(format!("  {:<16} {}", keys.join(", "), desc));
        }
    }

    lines.push("".to_string());
    lines.push("Search:".to_string());
    let search_actions: &[(Action, &str)] = &[
        (Action::EnterSearch, "Open search"),
        (Action::SearchNext, "Next result"),
        (Action::SearchPrevious, "Previous result"),
        (Action::ToggleSearchState, "Deselect/Reselect selection"),
    ];
    for (action, desc) in search_actions {
        let keys = keymap.keys_for_action(*action);
        if !keys.is_empty() {
            lines.push(format!("  {:<16} {}", keys.join(", "), desc));
        }
    }

    lines.push("".to_string());
    lines.push("Other:".to_string());
    lines.push("  ↔                Previous / next screen page".to_string());
    lines.push("  < >              Previous / next document image".to_string());
    lines.push("  Enter            Open original image (document view)".to_string());
    if app.pdf_available {
        lines.push("  F5               Preview full document as PDF".to_string());
    } else if !app.epub {
        lines.push("  F5               Explain why PDF preview is unavailable".to_string());
    }
    let other_actions: &[(Action, &str)] = &[
        (Action::ToggleOutline, "Show outline"),
        (Action::Copy, "Copy content to clipboard"),
        (Action::ToggleHelp, "Toggle help"),
        (Action::Quit, "Quit"),
    ];
    for (action, desc) in other_actions {
        let keys = keymap.keys_for_action(*action);
        if !keys.is_empty() {
            lines.push(format!("  {:<16} {}", keys.join(", "), desc));
        }
    }

    lines.push("".to_string());
    lines.push("Copy modes:".to_string());
    lines.push("  Document:  copies full document as text".to_string());
    lines.push("  Outline:   copies document structure".to_string());
    lines.push("  Search:    copies search results (F2)".to_string());
    lines.push("".to_string());
    lines.push("Press any key to close...".to_string());

    let help = Paragraph::new(lines.join("\n"))
        .block(
            Block::default()
                .title("Help")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        )
        .wrap(Wrap { trim: true });

    f.render_widget(help, area);
}

fn render_help_overlay(f: &mut Frame, app: &App) {
    let area = centered_rect(60, 70, f.area());
    f.render_widget(Clear, area);
    render_help(f, area, app);
    // A sixel or iTerm2 picture drawn behind the window paints over it, blanks
    // included, so send the whole window after it every time.
    let area = area.intersection(f.area());
    for position in area.positions() {
        f.buffer_mut()[position].set_diff_option(CellDiffOption::AlwaysUpdate);
    }
}

fn render_status_bar(f: &mut Frame, area: Rect, app: &App) {
    let metadata = &app.document.metadata;
    let view_indicator = match app.current_view {
        ViewMode::Document => "📄 Document",
        ViewMode::Outline => "📋 Outline",
        ViewMode::Search => "🔍 Search",
        ViewMode::Help => "❓ Help",
    };

    let search_info = if !app.search_results.is_empty() {
        format!(
            " • 🔍 {}/{} matches",
            app.current_search_index + 1,
            app.search_results.len()
        )
    } else if !app.search_query.is_empty() {
        " • 🔍 No matches".to_string()
    } else {
        String::new()
    };

    let status_text = if let Some(status_msg) = &app.status_message {
        // Show status message (like copy confirmation) with higher priority
        status_msg.clone()
    } else {
        format!(
            "{} • 📄 {} • {} {} • {} words • {}/{}{}",
            view_indicator,
            std::path::Path::new(&metadata.file_path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Unknown"),
            metadata.page_count,
            if app.epub { "chapters" } else { "pages" },
            metadata.word_count,
            app.scroll_offset + 1,
            app.document.elements.len(),
            search_info
        )
    };

    let status_style = if app.status_message.is_some() {
        // Highlight status messages
        Style::default()
            .fg(Color::Green)
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::White).bg(Color::DarkGray)
    };

    let status = Paragraph::new(status_text)
        .style(status_style)
        .block(Block::default());

    f.render_widget(status, area);

    // Navigation help (keys pulled from active keymap)
    let km = &app.keymap;
    let pdf_help = if app.epub {
        ""
    } else if app.pdf_available {
        " [F5] PDF"
    } else {
        " [F5] PDF unavailable"
    };
    let help_text = format!(
        "[↕] Scroll [↔] Page [<>] Images [Enter] Original{pdf_help} [{}] Outline [{}] Search [{}] Copy [{}] Help [{}] Quit",
        km.primary_key_for_action(Action::ToggleOutline),
        km.primary_key_for_action(Action::EnterSearch),
        km.primary_key_for_action(Action::Copy),
        km.primary_key_for_action(Action::ToggleHelp),
        km.primary_key_for_action(Action::Quit),
    );
    let help_area = Rect {
        x: area.x,
        y: area.y + 1,
        width: area.width,
        height: 1,
    };

    let help = Paragraph::new(help_text)
        .style(Style::default().fg(Color::Gray))
        .block(Block::default());

    f.render_widget(help, help_area);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_document(elements: Vec<DocumentElement>) -> Document {
        Document {
            title: "test".into(),
            metadata: DocumentMetadata {
                file_path: "test.docx".into(),
                file_size: 0,
                word_count: 1,
                page_count: 1,
                created: None,
                modified: None,
                author: None,
            },
            elements,
            image_options: ImageOptions::default(),
            image_session: None,
        }
    }

    #[test]
    fn lazy_app_skips_picker_detection_without_displayable_images() {
        let doc = plain_document(vec![
            DocumentElement::Paragraph {
                runs: vec![FormattedRun {
                    text: "hello".into(),
                    formatting: TextFormatting::default(),
                }],
            },
            DocumentElement::Image {
                description: "placeholder".into(),
                width: None,
                height: None,
                relationship_id: None,
                image_path: None,
            },
        ]);
        let opts = AppOptions {
            images: true,
            ..Default::default()
        };
        let app = App::new_lazy(doc.clone(), &opts);
        assert!(app.lazy_images);
        assert!(app.image_picker.is_none());

        let eager = App::new(doc, &opts);
        assert!(eager.image_picker.is_none());
        assert_eq!(
            eager.image_placeholders.get(&1).map(String::as_str),
            Some("image not extracted")
        );
    }
}
