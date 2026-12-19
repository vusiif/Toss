use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};
use ratatui_image::{protocol::StatefulProtocol, StatefulImage};
use std::borrow::Cow;
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::LayoutCache;
use crate::document::*;

/// Context for rendering document elements
struct RenderContext<'a> {
    color_enabled: bool,
    search_matches: &'a [(usize, usize)],
    current_match: Option<(usize, usize)>,
    element_index: usize,
    layout_cache: &'a mut LayoutCache,
}

/// Custom widget for rendering document content with proper text wrapping and inline images.
///
/// This widget handles the complete layout of document elements including:
/// - Text with unicode-aware wrapping
/// - Inline images with correct positioning
/// - Tables, lists, and other formatted content
/// - Search result highlighting
///
/// Unlike using the Paragraph widget with image overlays, this widget renders everything
/// in a single pass with full control over layout, ensuring images are positioned correctly
/// even when text wraps across multiple lines.
pub struct DocumentWidget<'a> {
    elements: &'a [DocumentElement],
    scroll_offset: usize,
    color_enabled: bool,
    search_results: &'a [SearchResult],
    current_search_index: usize,
    image_placeholders: Option<&'a HashMap<usize, String>>,
}

impl<'a> DocumentWidget<'a> {
    /// Create a new DocumentWidget with the given document elements
    pub fn new(elements: &'a [DocumentElement]) -> Self {
        Self {
            elements,
            scroll_offset: 0,
            color_enabled: false,
            search_results: &[],
            current_search_index: 0,
            image_placeholders: None,
        }
    }

    /// Set the scroll offset (number of elements to skip from the top)
    pub fn scroll_offset(mut self, offset: usize) -> Self {
        self.scroll_offset = offset;
        self
    }

    fn page_lines(element: &DocumentElement, width: u16, color: bool) -> Vec<Line<'static>> {
        let mut lines = match element {
            DocumentElement::Paragraph { runs } => {
                Self::wrap_formatted_runs(runs, width as usize, color, &[], None)
            }
            DocumentElement::Heading { text, number, .. } => {
                let text = number
                    .as_ref()
                    .map_or_else(|| text.clone(), |n| format!("{n} {text}"));
                Self::wrap_formatted_runs(
                    &[FormattedRun {
                        text,
                        formatting: TextFormatting {
                            bold: true,
                            ..Default::default()
                        },
                    }],
                    width as usize,
                    color,
                    &[],
                    None,
                )
            }
            _ => render_element_to_text(element, width as usize)
                .into_iter()
                .flat_map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
                .flat_map(|text| {
                    Self::wrap_formatted_runs(
                        &[FormattedRun {
                            text,
                            formatting: TextFormatting::default(),
                        }],
                        width as usize,
                        color,
                        &[],
                        None,
                    )
                })
                .collect(),
        };
        lines.push(Line::default());
        lines
    }

    /// Locate the selected result in the current screen layout. Table results
    /// navigate to their row; cell highlighting remains a separate renderer
    /// capability. Paragraph/list positions use original byte offsets.
    pub fn search_line(element: &DocumentElement, result: &SearchResult, width: u16) -> usize {
        let width = width.max(1);
        let highlighted_line = |text: String, start: usize, end: usize| {
            Self::wrap_formatted_runs(
                &[FormattedRun {
                    text,
                    formatting: TextFormatting::default(),
                }],
                width as usize,
                false,
                &[(start, end)],
                Some((start, end)),
            )
            .iter()
            .position(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(Color::Yellow))
            })
            .unwrap_or(0)
        };
        match element {
            DocumentElement::Paragraph { runs } => Self::wrap_formatted_runs(
                runs,
                width as usize,
                false,
                &[(result.start_pos, result.end_pos)],
                Some((result.start_pos, result.end_pos)),
            )
            .iter()
            .position(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(Color::Yellow))
            })
            .unwrap_or(0),
            DocumentElement::Heading { text, number, .. } => {
                let prefix = number
                    .as_ref()
                    .map_or(String::new(), |number| format!("{number} "));
                highlighted_line(
                    format!("{prefix}{text}"),
                    prefix.len() + result.start_pos,
                    prefix.len() + result.end_pos,
                )
            }
            DocumentElement::List { .. } => {
                let parts = render_element_to_text(element, width as usize);
                let before: usize = parts
                    .iter()
                    .take(result.part_index)
                    .map(|text| {
                        text.lines()
                            .map(|line| {
                                Self::wrap_formatted_runs(
                                    &[FormattedRun {
                                        text: line.to_owned(),
                                        formatting: TextFormatting::default(),
                                    }],
                                    width as usize,
                                    false,
                                    &[],
                                    None,
                                )
                                .len()
                            })
                            .sum::<usize>()
                    })
                    .sum();
                parts.get(result.part_index).map_or(before, |text| {
                    let prefix = text.len().saturating_sub(result.text.len());
                    before
                        + highlighted_line(
                            text.clone(),
                            prefix + result.start_pos,
                            prefix + result.end_pos,
                        )
                })
            }
            DocumentElement::Table { table } => {
                let mut part = if table.metadata.has_headers {
                    table.headers.len()
                } else {
                    0
                };
                if result.part_index < part {
                    return 0;
                }
                let mut line = 0;
                if part > 0 {
                    let header = DocumentElement::Table {
                        table: TableData {
                            headers: table.headers.clone(),
                            rows: Vec::new(),
                            metadata: table.metadata.clone(),
                        },
                    };
                    line += Self::page_lines(&header, width, false)
                        .len()
                        .saturating_sub(1);
                }
                for row in &table.rows {
                    if result.part_index < part + row.len() {
                        return line;
                    }
                    part += row.len();
                    let mut metadata = table.metadata.clone();
                    metadata.has_headers = false;
                    let row = DocumentElement::Table {
                        table: TableData {
                            headers: Vec::new(),
                            rows: vec![row.clone()],
                            metadata,
                        },
                    };
                    line += Self::page_lines(&row, width, false).len().saturating_sub(1);
                }
                line
            }
            DocumentElement::CodeBlock { text } => {
                highlighted_line(text.clone(), result.start_pos, result.end_pos)
            }
            DocumentElement::TextBox { lines } => {
                highlighted_line(lines.join("\n"), result.start_pos, result.end_pos)
            }
            DocumentElement::Equation { latex, .. } => {
                highlighted_line(latex.clone(), result.start_pos, result.end_pos)
            }
            _ => 0,
        }
    }

    /// A screen page has a (source element, wrapped line) anchor. Keeping both
    /// makes paragraphs and tables taller than a screen completely reachable.
    pub fn render_page(
        &mut self,
        area: Rect,
        frame: &mut Frame,
        image_protocols: &mut HashMap<usize, StatefulProtocol>,
        layout_cache: &mut LayoutCache,
        line_offset: usize,
    ) -> Option<(usize, usize)> {
        self.render_page_loading(
            area,
            frame,
            image_protocols,
            layout_cache,
            line_offset,
            |_, _| None,
        )
    }

    /// Load an image only when pagination reaches it. At most the next atomic
    /// image block is prefetched when it does not fit the remaining screen.
    pub fn render_page_loading<F>(
        &mut self,
        area: Rect,
        frame: &mut Frame,
        image_protocols: &mut HashMap<usize, StatefulProtocol>,
        layout_cache: &mut LayoutCache,
        line_offset: usize,
        mut load_image: F,
    ) -> Option<(usize, usize)>
    where
        F: FnMut(usize, &mut HashMap<usize, StatefulProtocol>) -> Option<String>,
    {
        if area.is_empty() {
            return None;
        }
        layout_cache.check_layout(area.width, self.color_enabled);
        let mut y = area.y;
        let bottom = area.bottom();
        for (index, element) in self.elements.iter().enumerate().skip(self.scroll_offset) {
            let mut skip = if index == self.scroll_offset {
                line_offset
            } else {
                0
            };
            let image_error = if matches!(element, DocumentElement::Image { .. }) {
                load_image(index, image_protocols)
            } else {
                None
            };
            if let DocumentElement::Image { description, .. } = element {
                if let Some(protocol) = image_protocols.get_mut(&index) {
                    // Images are atomic screen blocks; use the original viewer
                    // for details rather than clipping an image across pages.
                    let height = 15.min(area.height.saturating_sub(2)).max(1);
                    let block_height = (height + 2).min(area.height);
                    if y > area.y && bottom - y < block_height {
                        return Some((index, 0));
                    }
                    let rect = Rect::new(area.x, y, area.width.min(54), height.min(bottom - y));
                    frame.render_stateful_widget(StatefulImage::new(), rect, protocol);
                    if y + height < bottom {
                        frame.buffer_mut().set_stringn(
                            area.x,
                            y + height,
                            format!("Image: {description}"),
                            area.width as usize,
                            Style::default(),
                        );
                    }
                    y = (y + block_height).min(bottom);
                    if y == bottom {
                        return (index + 1 < self.elements.len()).then_some((index + 1, 0));
                    }
                    continue;
                }
            }
            let matches: Vec<_> = if matches!(element, DocumentElement::Paragraph { .. }) {
                self.search_results
                    .iter()
                    .filter(|result| result.element_index == index)
                    .map(|result| (result.start_pos, result.end_pos))
                    .collect()
            } else {
                Vec::new()
            };
            // On the first screen, avoid laying out an entire long paragraph.
            // Never admit a partial layout to the cache. Later pages can still
            // build and reuse the complete unhighlighted layout.
            let visible = usize::from(bottom - y);
            // Four bytes per cell is a heuristic for choosing the fast path.
            // Actual wrapping always uses grapheme widths.
            let screen_bytes = usize::from(area.width)
                .saturating_mul(visible)
                .saturating_mul(4);
            let long_first_page = skip == 0
                && matches!(element, DocumentElement::Paragraph { runs }
                    if runs.iter().any(|run| run.text.len() > screen_bytes))
                && layout_cache.get(index, area.width).is_none();
            let lines = if matches!(element, DocumentElement::Image { .. }) {
                let reason = image_error
                    .as_deref()
                    .or_else(|| {
                        self.image_placeholders
                            .and_then(|p| p.get(&index))
                            .map(String::as_str)
                    })
                    .unwrap_or("image unavailable");
                Cow::Owned(vec![Line::from(format!("[Image: {reason}]"))])
            } else if !matches.is_empty() || long_first_page {
                let DocumentElement::Paragraph { runs } = element else {
                    unreachable!()
                };
                let current = self
                    .search_results
                    .get(self.current_search_index)
                    .filter(|result| result.element_index == index)
                    .map(|result| (result.start_pos, result.end_pos));
                // The following screen can continue at the next wrapped line.
                // The separator is drawn only after the real last line.
                let line_limit = skip.saturating_add(visible);
                Cow::Owned(Self::wrap_formatted_runs_through(
                    runs,
                    area.width as usize,
                    self.color_enabled,
                    &matches,
                    current,
                    line_limit,
                ))
            } else {
                layout_cache.get_or_insert_with(index, area.width, || {
                    let mut lines = Self::page_lines(element, area.width, self.color_enabled);
                    lines.pop(); // The trailing screen separator is drawn below.
                    lines
                })
            };
            let separator = Line::default();
            let total_lines = lines.len() + 1;
            skip = skip.min(total_lines.saturating_sub(1));
            for (line_index, line) in lines
                .iter()
                .chain(std::iter::once(&separator))
                .enumerate()
                .skip(skip)
            {
                frame.buffer_mut().set_line(area.x, y, line, area.width);
                y += 1;
                if y == bottom {
                    return if line_index + 1 < total_lines {
                        Some((index, line_index + 1))
                    } else {
                        (index + 1 < self.elements.len()).then_some((index + 1, 0))
                    };
                }
            }
        }
        None
    }

    pub fn previous_page_position(
        elements: &[DocumentElement],
        index: usize,
        line: usize,
        width: u16,
        height: u16,
        protocols: &HashMap<usize, StatefulProtocol>,
    ) -> (usize, usize) {
        Self::previous_page_position_with_images(elements, index, line, width, height, |key| {
            protocols.contains_key(&key)
        })
    }

    /// Paging geometry must survive eviction of an off-screen image protocol.
    pub fn previous_page_position_with_images<F>(
        elements: &[DocumentElement],
        mut index: usize,
        line: usize,
        width: u16,
        height: u16,
        image_available: F,
    ) -> (usize, usize)
    where
        F: Fn(usize) -> bool,
    {
        let mut remaining = height.max(1) as usize;
        if line >= remaining {
            return (index, line - remaining);
        }
        remaining -= line;
        while index > 0 {
            index -= 1;
            let image = image_available(index);
            let rows = if image {
                (15.min(height.saturating_sub(2)).max(1) + 2).min(height) as usize
            } else {
                Self::page_lines(&elements[index], width.max(1), false).len()
            };
            if rows >= remaining {
                return (index, if image { 0 } else { rows - remaining });
            }
            remaining -= rows;
        }
        (0, 0)
    }

    /// Enable or disable color rendering
    pub fn color_enabled(mut self, enabled: bool) -> Self {
        self.color_enabled = enabled;
        self
    }

    /// Set search results for highlighting
    pub fn search_results(mut self, results: &'a [SearchResult]) -> Self {
        self.search_results = results;
        self
    }

    /// Set the current search result index for highlighting
    pub fn current_search_index(mut self, index: usize) -> Self {
        self.current_search_index = index;
        self
    }

    /// Set image degradation placeholders
    pub fn image_placeholders(mut self, placeholders: &'a HashMap<usize, String>) -> Self {
        self.image_placeholders = Some(placeholders);
        self
    }

    /// Wrap formatted text runs into lines that fit within the given width.
    ///
    /// This function properly handles:
    /// - Unicode grapheme clusters (emoji, combining characters)
    /// - Preserving text formatting (bold, italic, colors) across wrapped lines
    /// - Calculating visual width correctly for all unicode characters
    /// - Search result highlighting (current match and other matches)
    fn wrap_formatted_runs(
        runs: &[FormattedRun],
        max_width: usize,
        color_enabled: bool,
        search_matches: &[(usize, usize)], // List of (start_pos, end_pos) for matches in this element
        current_match: Option<(usize, usize)>, // Original byte range of the selected match
    ) -> Vec<Line<'static>> {
        Self::wrap_formatted_runs_through(
            runs,
            max_width,
            color_enabled,
            search_matches,
            current_match,
            usize::MAX,
        )
    }

    fn wrap_formatted_runs_through(
        runs: &[FormattedRun],
        max_width: usize,
        color_enabled: bool,
        search_matches: &[(usize, usize)],
        current_match: Option<(usize, usize)>,
        line_limit: usize,
    ) -> Vec<Line<'static>> {
        if max_width == 0 || line_limit == 0 {
            return vec![];
        }

        let mut lines = Vec::new();
        let mut current_line: Vec<Span> = Vec::new();
        let mut current_width = 0;
        let mut byte_position = 0; // Original UTF-8 byte position across source runs

        for run in runs {
            let mut base_style = Style::default();
            // Do not merge across source-run boundaries: separately formatted
            // combining characters must retain their original segmentation.
            let mut merge_with_previous = false;

            // Apply formatting
            if run.formatting.bold {
                base_style = base_style.add_modifier(Modifier::BOLD);
            }
            if run.formatting.italic {
                base_style = base_style.add_modifier(Modifier::ITALIC);
            }
            if run.formatting.underline {
                base_style = base_style.add_modifier(Modifier::UNDERLINED);
            }
            if run.formatting.strikethrough {
                base_style = base_style.add_modifier(Modifier::CROSSED_OUT);
            }

            // Apply color if enabled
            if color_enabled {
                if let Some(color_hex) = &run.formatting.color {
                    if let Some(color) = hex_to_color(color_hex) {
                        base_style = base_style.fg(color);
                    }
                }
            }

            // Split text into graphemes for proper unicode handling
            for grapheme in run.text.graphemes(true) {
                if grapheme == "\n" {
                    lines.push(Line::from(std::mem::take(&mut current_line)));
                    if lines.len() == line_limit {
                        return lines;
                    }
                    current_width = 0;
                    byte_position += 1;
                    continue;
                }

                if grapheme == "\t" {
                    let tab_size = 4;
                    let spaces_needed = tab_size - (current_width % tab_size);
                    let tab_str = " ".repeat(spaces_needed);
                    if current_width + spaces_needed > max_width && current_width > 0 {
                        lines.push(Line::from(std::mem::take(&mut current_line)));
                        if lines.len() == line_limit {
                            return lines;
                        }
                        current_width = 0;
                    }
                    Self::push_layout_text(
                        &mut current_line,
                        &tab_str,
                        base_style,
                        merge_with_previous,
                    );
                    merge_with_previous = true;
                    current_width += spaces_needed;
                    byte_position += 1;
                    continue;
                }

                let g_width = grapheme.width();

                // Determine if this character is within a search match
                let mut style = base_style;
                let first = search_matches.partition_point(|&(_, end)| end <= byte_position);
                for &(start_pos, end_pos) in search_matches[first..].iter().take(1) {
                    if byte_position < end_pos && byte_position + grapheme.len() > start_pos {
                        // Apply search highlight
                        if current_match == Some((start_pos, end_pos)) {
                            // Current match: bright yellow background
                            style = style.bg(Color::Yellow).fg(Color::Black);
                        } else {
                            // Other matches: darker highlight
                            style = style.bg(Color::Indexed(240)); // Dark gray
                        }
                        break;
                    }
                }

                // Check if adding this grapheme would exceed max width
                if current_width + g_width > max_width && current_width > 0 {
                    // Finish current line and start a new one
                    if !current_line.is_empty() {
                        lines.push(Line::from(std::mem::take(&mut current_line)));
                        if lines.len() == line_limit {
                            return lines;
                        }
                        current_width = 0;
                    }
                }

                // Add grapheme to current line
                Self::push_layout_text(&mut current_line, grapheme, style, merge_with_previous);
                merge_with_previous = true;
                current_width += g_width;
                byte_position += grapheme.len();
            }
        }

        // Add remaining content
        if !current_line.is_empty() {
            lines.push(Line::from(current_line));
        }

        // Return at least one empty line if no content
        if lines.is_empty() {
            lines.push(Line::from(""));
        }

        lines
    }

    fn push_layout_text(line: &mut Vec<Span<'static>>, text: &str, style: Style, merge: bool) {
        if merge {
            if let Some(last) = line.last_mut() {
                if last.style == style {
                    last.content.to_mut().push_str(text);
                    return;
                }
            }
        }
        line.push(Span::styled(text.to_owned(), style));
    }

    /// Render a heading element at the current position
    fn render_heading(
        heading: &str,
        level: u8,
        number: Option<&str>,
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        color_enabled: bool,
    ) {
        if *current_y >= area.y + area.height {
            return; // Off screen
        }

        // Determine styling based on heading level
        let (style, prefix) = match level {
            1 => (
                if color_enabled {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                },
                "■ ",
            ),
            2 => (
                if color_enabled {
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                },
                "  ▶ ",
            ),
            _ => (
                if color_enabled {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                },
                "    ◦ ",
            ),
        };

        // Build heading text with optional numbering
        let text = if let Some(num) = number {
            format!("{prefix}{num} {heading}")
        } else {
            format!("{prefix}{heading}")
        };

        buf.set_string(area.x, *current_y, &text, style);
        *current_y += 2; // Heading + blank line
    }

    /// Render a paragraph element at the current position
    fn render_paragraph(
        runs: &[FormattedRun],
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        ctx: &mut RenderContext,
    ) {
        if *current_y >= area.y + area.height {
            return; // Off screen
        }

        // Try to get cached lines, or wrap if not cached
        let wrapped_lines = if ctx.search_matches.is_empty() {
            // Only use cache if there are no search matches (search highlighting changes the output)
            if let Some(cached) = ctx.layout_cache.get(ctx.element_index, area.width) {
                cached.clone()
            } else {
                let lines = Self::wrap_formatted_runs(
                    runs,
                    area.width as usize,
                    ctx.color_enabled,
                    ctx.search_matches,
                    ctx.current_match,
                );
                ctx.layout_cache
                    .insert(ctx.element_index, area.width, lines.clone());
                lines
            }
        } else {
            // Don't cache when search highlighting is active
            Self::wrap_formatted_runs(
                runs,
                area.width as usize,
                ctx.color_enabled,
                ctx.search_matches,
                ctx.current_match,
            )
        };

        // Render each line
        for line in wrapped_lines {
            if *current_y >= area.y + area.height {
                break; // Stop if we reach bottom of area
            }

            buf.set_line(area.x, *current_y, &line, area.width);
            *current_y += 1;
        }

        *current_y += 1; // Blank line after paragraph
    }

    /// Render a list element at the current position
    fn render_list(
        items: &[ListItem],
        ordered: bool,
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        ctx: &mut RenderContext,
    ) {
        for (idx, item) in items.iter().enumerate() {
            if *current_y >= area.y + area.height {
                break; // Off screen
            }

            // Determine bullet/number prefix
            let bullet_str = if ordered {
                format!("{}. ", idx + 1)
            } else {
                "• ".to_string()
            };

            let bullet_width = bullet_str.len();
            let indent = " ".repeat(bullet_width);

            // Render bullet/number
            let bullet_style = if ctx.color_enabled {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default()
            };
            buf.set_string(area.x, *current_y, &bullet_str, bullet_style);

            // Wrap the item text to fit after the bullet
            let text_width = (area.width as usize).saturating_sub(bullet_width);
            let wrapped_lines = Self::wrap_formatted_runs(
                &item.runs,
                text_width,
                ctx.color_enabled,
                ctx.search_matches,
                ctx.current_match,
            );

            // Render first line (on same line as bullet)
            if let Some(first_line) = wrapped_lines.first() {
                buf.set_line(
                    area.x + bullet_width as u16,
                    *current_y,
                    first_line,
                    (area.width as usize - bullet_width) as u16,
                );
                *current_y += 1;
            }

            // Render remaining lines with indent
            for line in wrapped_lines.iter().skip(1) {
                if *current_y >= area.y + area.height {
                    break;
                }
                buf.set_string(area.x, *current_y, &indent, Style::default());
                buf.set_line(
                    area.x + bullet_width as u16,
                    *current_y,
                    line,
                    (area.width as usize - bullet_width) as u16,
                );
                *current_y += 1;
            }
        }

        *current_y += 1; // Blank line after list
    }

    /// Render a table element at the current position
    fn render_table(
        table: &TableData,
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        color_enabled: bool,
    ) {
        if *current_y >= area.y + area.height {
            return; // Off screen
        }

        let available_width = area.width as usize;

        // Calculate column widths based on metadata
        let col_widths = &table.metadata.column_widths;
        let total_width: usize = col_widths.iter().sum();

        // Scale widths to fit available space
        let scaled_widths: Vec<usize> = if total_width > available_width {
            col_widths
                .iter()
                .map(|w| (w * available_width) / total_width.max(1))
                .collect()
        } else {
            col_widths.clone()
        };

        // Render title if present
        if let Some(title) = &table.metadata.title {
            let title_style = if color_enabled {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            buf.set_string(area.x, *current_y, title, title_style);
            *current_y += 1;
        }

        // Render headers if present
        if table.metadata.has_headers && !table.headers.is_empty() {
            Self::render_table_row(
                &table.headers,
                &scaled_widths,
                area,
                buf,
                current_y,
                color_enabled,
                true,
            );

            // Header separator line
            if *current_y < area.y + area.height {
                let separator = "─".repeat(available_width.min(scaled_widths.iter().sum()));
                buf.set_string(area.x, *current_y, &separator, Style::default());
                *current_y += 1;
            }
        }

        // Render rows
        for row in &table.rows {
            if *current_y >= area.y + area.height {
                break;
            }
            Self::render_table_row(
                row,
                &scaled_widths,
                area,
                buf,
                current_y,
                color_enabled,
                false,
            );
        }

        *current_y += 1; // Blank line after table
    }

    /// Wrap cell content into lines fitting column width
    fn wrap_cell_content(content: &str, col_width: usize) -> Vec<String> {
        if col_width == 0 {
            return vec![String::new()];
        }
        let mut lines = Vec::new();
        for paragraph in content.split('\n') {
            let mut cur_line = String::new();
            let mut cur_w = 0;
            for g in paragraph.graphemes(true) {
                let gw = g.width();
                if cur_w + gw > col_width && cur_w > 0 {
                    lines.push(cur_line);
                    cur_line = String::new();
                    cur_w = 0;
                }
                cur_line.push_str(g);
                cur_w += gw;
            }
            lines.push(cur_line);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    /// Format a single wrapped line of a cell with alignment and padding
    fn format_aligned_cell_line(line: &str, width: usize, alignment: TextAlignment) -> String {
        let line_width = line.graphemes(true).map(|g| g.width()).sum::<usize>();
        if line_width >= width {
            let mut out = String::new();
            let mut w = 0;
            for g in line.graphemes(true) {
                let gw = g.width();
                if w + gw > width {
                    break;
                }
                out.push_str(g);
                w += gw;
            }
            let pad = width.saturating_sub(w);
            out.push_str(&" ".repeat(pad));
            return out;
        }

        let padding = width - line_width;
        match alignment {
            TextAlignment::Right => {
                format!("{}{}", " ".repeat(padding), line)
            }
            TextAlignment::Center => {
                let left = padding / 2;
                let right = padding - left;
                format!("{}{}{}", " ".repeat(left), line, " ".repeat(right))
            }
            TextAlignment::Left | TextAlignment::Justify => {
                format!("{}{}", line, " ".repeat(padding))
            }
        }
    }

    /// Render a single table row
    fn render_table_row(
        cells: &[TableCell],
        col_widths: &[usize],
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        color_enabled: bool,
        is_header: bool,
    ) {
        if *current_y >= area.y + area.height {
            return;
        }

        let wrapped_cells: Vec<Vec<String>> = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let width = col_widths.get(i).copied().unwrap_or(10);
                Self::wrap_cell_content(&cell.content, width)
            })
            .collect();

        let row_height = wrapped_cells
            .iter()
            .map(|lines| lines.len())
            .max()
            .unwrap_or(1);

        for sub_y in 0..row_height {
            if *current_y >= area.y + area.height {
                break;
            }

            let mut x_offset = 0;

            for (i, cell) in cells.iter().enumerate() {
                let width = col_widths.get(i).copied().unwrap_or(10);
                let cell_lines = wrapped_cells.get(i);
                let line_text = cell_lines
                    .and_then(|lines| lines.get(sub_y))
                    .map(|s| s.as_str())
                    .unwrap_or("");

                let aligned_content =
                    Self::format_aligned_cell_line(line_text, width, cell.alignment);

                let mut style = Style::default();
                if is_header {
                    style = style.add_modifier(Modifier::BOLD);
                    if color_enabled {
                        style = style.fg(Color::Yellow);
                    }
                } else if color_enabled {
                    if let Some(color_hex) = &cell.formatting.color {
                        if let Some(color) = hex_to_color(color_hex) {
                            style = style.fg(color);
                        }
                    }
                }

                if cell.formatting.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if cell.formatting.italic {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if cell.formatting.underline {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                if cell.formatting.strikethrough {
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }

                buf.set_string(
                    area.x + x_offset as u16,
                    *current_y,
                    &aligned_content,
                    style,
                );

                x_offset += width + 1;

                if i < cells.len() - 1 && x_offset < area.width as usize {
                    buf.set_string(
                        area.x + x_offset as u16 - 1,
                        *current_y,
                        "│",
                        Style::default(),
                    );
                }
            }

            *current_y += 1;
        }
    }

    /// Render an image placeholder (actual image rendering happens in main render loop)
    fn render_image_placeholder(
        description: &str,
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        color_enabled: bool,
        image_height: u16,
    ) {
        if *current_y >= area.y + area.height {
            return;
        }

        // Reserve space for the image
        *current_y += image_height;

        // Render description below the image space
        if *current_y < area.y + area.height {
            let desc_style = if color_enabled {
                Style::default().fg(Color::Magenta)
            } else {
                Style::default()
            };
            let desc_text = format!("🖼️  {description}");
            buf.set_string(area.x, *current_y, &desc_text, desc_style);
            *current_y += 2; // Description + blank line
        }
    }

    /// Render a text box element with Unicode box-drawing borders
    fn render_text_box(
        lines: &[String],
        area: Rect,
        buf: &mut Buffer,
        current_y: &mut u16,
        color_enabled: bool,
    ) {
        if *current_y >= area.y + area.height {
            return;
        }

        let border_style = if color_enabled {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };

        let inner_width = (area.width as usize).saturating_sub(4); // "│ " + " │"
        let bar = "─".repeat(area.width.saturating_sub(2) as usize);

        // Top border: ┌───┐
        buf.set_string(area.x, *current_y, format!("┌{bar}┐"), border_style);
        *current_y += 1;

        // Content lines
        for line in lines {
            if *current_y >= area.y + area.height {
                return;
            }
            let truncated: String = line.chars().take(inner_width).collect();
            let padded = format!("│ {truncated:<inner_width$} │", inner_width = inner_width);
            buf.set_string(area.x, *current_y, padded, border_style);
            *current_y += 1;
        }

        // Bottom border: └───┘
        if *current_y < area.y + area.height {
            buf.set_string(area.x, *current_y, format!("└{bar}┘"), border_style);
            *current_y += 1;
        }

        *current_y += 1; // blank line after box
    }

    /// Render a page break element
    fn render_page_break(area: Rect, buf: &mut Buffer, current_y: &mut u16, color_enabled: bool) {
        if *current_y >= area.y + area.height {
            return;
        }

        let style = if color_enabled {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default()
        };

        let separator = "─".repeat(area.width as usize);
        buf.set_string(area.x, *current_y, &separator, style);
        *current_y += 2; // Page break + blank line
    }

    /// Custom render method that has access to Frame for complete rendering.
    ///
    /// This method renders all document elements including text (with wrapping) and images.
    /// Unlike the Widget trait's render method, this has access to Frame which is required
    /// for rendering StatefulImage widgets.
    pub fn render(
        &mut self,
        area: Rect,
        frame: &mut Frame,
        image_protocols: &mut HashMap<usize, StatefulProtocol>,
        layout_cache: &mut LayoutCache,
    ) {
        let buf = frame.buffer_mut();

        // Check if terminal width changed and invalidate cache if needed
        layout_cache.check_layout(area.width, self.color_enabled);

        // Start rendering from the top of the area
        let mut current_y = area.y;

        // Skip elements based on scroll offset
        let visible_elements = self.elements.iter().enumerate().skip(self.scroll_offset);

        // Track image positions and element indices for stable rendering
        let mut images_to_render: Vec<(u16, usize)> = Vec::new(); // (y_position, element_index)

        // Render each visible element
        for (element_index, element) in visible_elements {
            // Stop if we've reached the bottom of the area
            if current_y >= area.y + area.height {
                break;
            }

            // Extract search matches for this element
            let search_matches: Vec<(usize, usize)> = self
                .search_results
                .iter()
                .filter(|result| result.element_index == element_index)
                .map(|result| (result.start_pos, result.end_pos))
                .collect();

            // Check if this element contains the current search match
            let current_match = self
                .search_results
                .get(self.current_search_index)
                .filter(|result| result.element_index == element_index)
                .map(|result| (result.start_pos, result.end_pos));

            match element {
                DocumentElement::Heading {
                    level,
                    text,
                    number,
                } => {
                    Self::render_heading(
                        text,
                        *level,
                        number.as_deref(),
                        area,
                        buf,
                        &mut current_y,
                        self.color_enabled,
                    );
                }

                DocumentElement::Paragraph { runs } => {
                    let mut ctx = RenderContext {
                        color_enabled: self.color_enabled,
                        search_matches: &search_matches,
                        current_match,
                        element_index,
                        layout_cache,
                    };
                    Self::render_paragraph(runs, area, buf, &mut current_y, &mut ctx);
                }

                DocumentElement::List { items, ordered } => {
                    let mut ctx = RenderContext {
                        color_enabled: self.color_enabled,
                        search_matches: &search_matches,
                        current_match,
                        element_index,
                        layout_cache,
                    };
                    Self::render_list(items, *ordered, area, buf, &mut current_y, &mut ctx);
                }

                DocumentElement::Table { table } => {
                    Self::render_table(table, area, buf, &mut current_y, self.color_enabled);
                }

                DocumentElement::Image {
                    description,
                    image_path,
                    ..
                } => {
                    // Check if we can render this image
                    if image_path.is_some() && image_protocols.contains_key(&element_index) {
                        // Store image position for rendering after text
                        let image_y = current_y;
                        images_to_render.push((image_y, element_index));

                        // Reserve space for the image
                        Self::render_image_placeholder(
                            description,
                            area,
                            buf,
                            &mut current_y,
                            self.color_enabled,
                            15, // Standard image height
                        );
                    } else {
                        // Render text-only placeholder with accurate reason
                        let desc_text = if let Some(reason) =
                            self.image_placeholders.and_then(|p| p.get(&element_index))
                        {
                            format!("🖼️  {description} [Image rejected: {reason}]")
                        } else if image_path.is_some() {
                            format!("🖼️  {description} [Image available - use --images flag]")
                        } else {
                            format!("🖼️  {description} [Image not extracted]")
                        };
                        buf.set_string(area.x, current_y, &desc_text, Style::default());
                        current_y += 2;
                    }
                }

                DocumentElement::Equation { latex, .. } => {
                    if current_y >= area.y + area.height {
                        continue;
                    }

                    // Render equation as formatted text with icon
                    let icon_style = if self.color_enabled {
                        Style::default().fg(Color::Cyan)
                    } else {
                        Style::default()
                    };

                    let latex_style = if self.color_enabled {
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().add_modifier(Modifier::BOLD)
                    };

                    // Build the equation line
                    let line = Line::from(vec![
                        Span::styled("📐 ", icon_style),
                        Span::styled(latex, latex_style),
                    ]);

                    buf.set_line(area.x, current_y, &line, area.width);
                    current_y += 2; // Equation + blank line
                }

                DocumentElement::CodeBlock { text } => {
                    if current_y < area.y + area.height {
                        let code_style = if self.color_enabled {
                            Style::default().fg(Color::Green)
                        } else {
                            Style::default()
                        };
                        for line in text.lines() {
                            if current_y >= area.y + area.height {
                                break;
                            }
                            buf.set_string(area.x, current_y, line, code_style);
                            current_y += 1;
                        }
                        current_y += 1; // blank line after block
                    }
                }

                DocumentElement::TextBox { lines } => {
                    Self::render_text_box(lines, area, buf, &mut current_y, self.color_enabled);
                }

                DocumentElement::PageBreak => {
                    Self::render_page_break(area, buf, &mut current_y, self.color_enabled);
                }
            }
        }

        // Now render all images using Frame (after text has been rendered to buffer)
        for (y_pos, elem_idx) in images_to_render {
            if let Some(protocol) = image_protocols.get_mut(&elem_idx) {
                // Ensure image is within visible area
                if y_pos < area.y + area.height {
                    let img_rect = Rect {
                        x: area.x,
                        y: y_pos,
                        width: area.width.min(80),
                        height: 15.min(area.y + area.height - y_pos),
                    };

                    let image_widget = StatefulImage::new();
                    frame.render_stateful_widget(image_widget, img_rect, protocol);
                }
            }
        }
    }
}

/// Convert hex color code to ratatui Color
fn hex_to_color(hex: &str) -> Option<Color> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }

    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;

    Some(Color::Rgb(r, g, b))
}

/// Pure text layout helper for deterministic testing without a TUI terminal.
pub fn render_element_to_text(elem: &DocumentElement, width: usize) -> Vec<String> {
    match elem {
        DocumentElement::Paragraph { runs } => {
            let lines = DocumentWidget::wrap_formatted_runs(runs, width, false, &[], None);
            lines
                .into_iter()
                .map(|line| {
                    line.spans
                        .into_iter()
                        .map(|span| span.content.to_string())
                        .collect::<String>()
                })
                .collect()
        }
        DocumentElement::Heading {
            text,
            level: _,
            number,
        } => {
            let heading_text = if let Some(num) = number {
                format!("{num} {text}")
            } else {
                text.clone()
            };
            vec![heading_text]
        }
        DocumentElement::List { items, ordered } => {
            let mut out = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let bullet = if *ordered {
                    format!("{}. ", i + 1)
                } else {
                    "* ".to_string()
                };
                let indent = "  ".repeat(item.level as usize);
                let item_text: String = item.runs.iter().map(|r| r.text.as_str()).collect();
                out.push(format!("{indent}{bullet}{item_text}"));
            }
            out
        }
        DocumentElement::Table { table } => {
            let mut out = Vec::new();
            let col_widths = &table.metadata.column_widths;
            let total_w: usize = col_widths.iter().sum();
            let scaled_widths: Vec<usize> = if total_w > width && width > 0 {
                col_widths
                    .iter()
                    .map(|w| (w * width) / total_w.max(1))
                    .collect()
            } else {
                col_widths.clone()
            };

            let render_row_to_lines = |cells: &[TableCell]| -> Vec<String> {
                let wrapped_cells: Vec<Vec<String>> = cells
                    .iter()
                    .enumerate()
                    .map(|(i, cell)| {
                        let w = scaled_widths.get(i).copied().unwrap_or(10);
                        DocumentWidget::wrap_cell_content(&cell.content, w)
                    })
                    .collect();

                let row_height = wrapped_cells.iter().map(|l| l.len()).max().unwrap_or(1);
                let mut row_lines = Vec::new();

                for sub_y in 0..row_height {
                    let mut line_str = String::new();
                    for (i, cell) in cells.iter().enumerate() {
                        let w = scaled_widths.get(i).copied().unwrap_or(10);
                        let cell_lines = wrapped_cells.get(i);
                        let cell_subline = cell_lines
                            .and_then(|lines| lines.get(sub_y))
                            .map(|s| s.as_str())
                            .unwrap_or("");
                        let aligned = DocumentWidget::format_aligned_cell_line(
                            cell_subline,
                            w,
                            cell.alignment,
                        );
                        if i > 0 {
                            line_str.push('│');
                        }
                        line_str.push_str(&aligned);
                    }
                    row_lines.push(line_str);
                }
                row_lines
            };

            if table.metadata.has_headers && !table.headers.is_empty() {
                out.extend(render_row_to_lines(&table.headers));
                let sep_len: usize =
                    scaled_widths.iter().sum::<usize>() + scaled_widths.len().saturating_sub(1);
                out.push("─".repeat(sep_len.min(width)));
            }

            for row in &table.rows {
                out.extend(render_row_to_lines(row));
            }
            out
        }
        DocumentElement::Image { .. } => {
            vec!["[Image]".to_string()]
        }
        DocumentElement::Equation { latex, .. } => {
            vec![latex.clone()]
        }
        DocumentElement::CodeBlock { text } => {
            vec![text.clone()]
        }
        DocumentElement::TextBox { lines } => lines.clone(),
        DocumentElement::PageBreak => {
            vec!["--- Page Break ---".to_string()]
        }
    }
}
