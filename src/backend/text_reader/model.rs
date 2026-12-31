use super::{
    scan::{BLOCK, Index, Log, Search, Stream, printable},
    source::{Source, Stamp},
    window::Window,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

struct Find {
    hits: Search,
    stream: Stream,
    selected: Option<usize>,
}

pub struct Reader {
    path: PathBuf,
    log: Log<File>,
    stamp: Stamp,
    reopen: fn(&Path) -> io::Result<Source>,
    index: Index,
    buffer: Vec<u8>,
    window: Window,
    size: (u16, u16),
    find: Option<Find>,
    prompt: Option<(char, String)>,
    pending: Option<(u64, usize)>,
    paused: bool,
    stale: bool,
    message: String,
}

impl Reader {
    pub fn new(
        path: &Path,
        source: Source,
        size: (u16, u16),
        reopen: fn(&Path) -> io::Result<Source>,
    ) -> io::Result<Self> {
        let log = Log::open(source.file, source.encoding)?;
        if !source.stamp.matches(path) {
            return Err(io::Error::other("file changed while opening"));
        }
        let index = log.begin_index(1024);
        let window = Window::new(&log, &index, 1, 0, size);
        Ok(Self {
            path: path.into(),
            log,
            stamp: source.stamp,
            reopen,
            index,
            buffer: vec![0; BLOCK],
            window,
            size,
            find: None,
            prompt: None,
            pending: None,
            paused: false,
            stale: false,
            message: String::new(),
        })
    }

    pub fn check_file(&mut self) -> bool {
        if self.stale {
            return false;
        }
        if self.stamp.matches(&self.path) {
            return false;
        }
        self.stale = true;
        self.prompt = None;
        self.message = "File changed - R reload".into();
        true
    }

    pub fn busy(&self) -> bool {
        !self.stale
            && (!self.window.done() || (!self.paused && (!self.index.done() || self.searching())))
    }
    fn searching(&self) -> bool {
        self.find.as_ref().is_some_and(|f| !f.stream.done())
    }

    pub fn step(&mut self) -> io::Result<()> {
        if self.stale {
            return Ok(());
        }
        if !self.window.done() {
            self.window
                .step(&mut self.log, &self.index, &mut self.buffer)?;
        }
        if self.paused {
            return Ok(());
        }
        if !self.index.done() {
            self.log.index_step(&mut self.index, &mut self.buffer)?;
        }
        if let Some(f) = &mut self.find
            && !f.stream.done()
        {
            let text = f.stream.step(&mut self.log, &mut self.buffer)?;
            f.hits.feed(text);
            if f.selected.is_none() && !f.hits.results.is_empty() {
                self.hit(false);
            }
        }
        if let Some((line, left)) = self.pending
            && (self.index.done() || line <= self.index.lines)
        {
            self.go_at(line, left);
        }
        Ok(())
    }

    pub fn resize(&mut self, size: (u16, u16)) {
        self.size = size;
        self.reposition(self.window.top, self.window.left);
    }
    fn reposition(&mut self, top: u64, left: usize) {
        if !self.window.try_scroll_to(top, left, self.size) {
            self.window = Window::new(&self.log, &self.index, top, left, self.size);
        }
    }
    fn go(&mut self, line: u64) {
        self.go_at(line, self.window.left);
    }

    fn go_at(&mut self, line: u64, left: usize) {
        if line > self.index.lines && !self.index.done() {
            self.pending = Some((line, left));
            return;
        }
        self.pending = None;
        let line = if line == u64::MAX {
            self.index
                .lines
                .saturating_sub(self.window.height as u64 - 1)
        } else {
            line.min(self.index.lines)
        };
        self.reposition(line.max(1), left);
    }

    fn hit(&mut self, reverse: bool) {
        let Some(f) = &mut self.find else { return };
        let len = f.hits.results.len();
        if len == 0 {
            return;
        }
        let i = match f.selected {
            None => 0,
            Some(i) if reverse => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
        };
        f.selected = Some(i);
        let line = f.hits.results[i];
        let left = f.hits.columns[i].saturating_sub(self.window.width / 3);
        self.go_at(line, left);
    }

    fn submit(&mut self, mode: char, text: String) {
        if mode == '/' {
            if !text.is_empty() {
                self.pending = None;
                self.find = Some(Find {
                    hits: Search::new(&text),
                    stream: self.log.stream_at(0),
                    selected: None,
                });
                self.paused = false;
            }
        } else if let Ok(n) = text.parse::<u64>()
            && n > 0
            && n < u64::MAX
        {
            if mode == 'g' {
                self.go(n);
            } else {
                self.reposition(
                    self.window.top,
                    usize::try_from(n - 1).unwrap_or(usize::MAX - 1),
                );
            }
        } else {
            self.message = "Enter a positive number".into();
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> bool {
        use KeyCode::*;
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == Char('c') {
            return false;
        }
        if self.stale {
            match k.code {
                Char('q') => return false,
                Char('r' | 'R') => self.reload(),
                _ => {}
            }
            return true;
        }
        self.message.clear();
        if let Some((mode, text)) = &mut self.prompt {
            match k.code {
                Esc => self.prompt = None,
                Enter => {
                    let (mode, text) = self.prompt.take().unwrap();
                    self.submit(mode, text);
                }
                Backspace => {
                    text.pop();
                }
                Char(ch)
                    if (*mode == '/' || ch.is_ascii_digit())
                        && printable(ch) == ch
                        && text.len() + ch.len_utf8() <= 256 =>
                {
                    text.push(ch)
                }
                _ => {}
            }
            return true;
        }
        let top = self.window.top;
        let left = self.window.left;
        let page = self.window.height as u64;
        let step = if k.modifiers.contains(KeyModifiers::SHIFT) {
            self.window.width
        } else {
            8
        };
        match k.code {
            Char('q') => return false,
            Char('r' | 'R') => self.reload(),
            Char(mode @ ('/' | 'g' | 'c')) => self.prompt = Some((mode, String::new())),
            Char('n' | 'N') => {
                self.hit(k.code == Char('N') || k.modifiers.contains(KeyModifiers::SHIFT))
            }
            Char('p') if self.paused || !self.index.done() || self.searching() => {
                self.paused = !self.paused
            }
            Esc => {
                self.pending = None;
                if self.find.take().is_some() {
                    self.message = "Search cleared".into();
                } else if !self.index.done() {
                    self.paused = true;
                }
            }
            Up | Char('k') => self.go(top.saturating_sub(1)),
            Down | Char('j') => self.go(top + 1),
            PageDown | Char(' ') => self.go(top.saturating_add(page)),
            PageUp => self.go(top.saturating_sub(page)),
            Home => {
                self.pending = None;
                self.reposition(1, 0);
            }
            End => self.go(u64::MAX),
            Right => self.reposition(top, left.saturating_add(step)),
            Left => self.reposition(top, left.saturating_sub(step)),
            _ => {}
        }
        true
    }

    fn reload(&mut self) {
        match (self.reopen)(&self.path)
            .and_then(|source| Self::new(&self.path, source, self.size, self.reopen))
        {
            Ok(reader) => *self = reader,
            Err(_) => self.message = "Reload failed - R retry".into(),
        }
    }

    pub fn frame(&self) -> Vec<Line<'static>> {
        let w = &self.window;
        let mut lines = Vec::new();
        let name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .map(printable)
            .collect::<String>();
        let state = if self.stale {
            "Changed".into()
        } else if self.paused {
            "Paused".into()
        } else if self.index.done() {
            format!(
                "{} {}",
                self.index.lines,
                if self.index.lines == 1 {
                    "line"
                } else {
                    "lines"
                }
            )
        } else {
            format!(
                "Index {}%",
                self.index.offset.saturating_mul(100) / self.log.size().max(1)
            )
        };
        lines.push(Line::styled(
            format!(
                " L{} C{}  {}  {}  {}",
                w.top,
                w.left.saturating_add(1),
                state,
                self.log.encoding().name(),
                name
            ),
            Style::new().black().on_cyan().bold(),
        ));
        for i in 0..w.height {
            let row = w.top + i as u64;
            let Some(text) = w.rows.get(i) else {
                lines.push(Line::default());
                continue;
            };
            let marked = self
                .find
                .as_ref()
                .is_some_and(|f| f.hits.results.binary_search(&row).is_ok());
            let style = if marked {
                Style::new().black().on_yellow()
            } else {
                Style::default()
            };
            lines.push(Line::from(vec![
                format!("{row:>8} ").dark_gray(),
                ratatui::text::Span::styled(text.clone(), style),
            ]));
        }
        let status = if let Some((mode, text)) = &self.prompt {
            let label = match mode {
                '/' => "Find",
                'g' => "Line",
                _ => "Column",
            };
            let mut suffix = text.as_str();
            while !suffix.is_empty()
                && unicode_width::UnicodeWidthStr::width(suffix) + label.len() + 3
                    > usize::from(self.size.0)
            {
                suffix = &suffix[suffix.chars().next().unwrap().len_utf8()..];
            }
            format!("{label}> {suffix}_")
        } else if !self.message.is_empty() {
            self.message.clone()
        } else if self.pending.is_some() {
            "Waiting for index - Esc cancel".into()
        } else if let Some(f) = &self.find {
            let state = if self.searching() {
                "Searching"
            } else {
                "Found"
            };
            let cap = if f.hits.count > 4096 {
                " (first 4096)"
            } else {
                ""
            };
            format!(
                "{state} {}{}  n/N next/prev  Esc clear  {}",
                f.hits.count, cap, f.hits.query
            )
        } else {
            "Arrows scroll   PgUp/PgDn   Home/End   Shift+Left/Right page".into()
        };
        lines.push(Line::from(status).yellow());
        lines.push(
            Line::from("/ find   g line   c column   p pause/resume   r reload   q quit").cyan(),
        );
        lines
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
