//! A single replaceable row on the terminal attached to a viewer.

use std::io::{self, IsTerminal, Write};

use unicode_width::UnicodeWidthChar;

const CLEAR_ROW: &str = "\r\x1b[2K";

pub(crate) struct StatusLine {
    terminal: native::Terminal,
    visible: bool,
}

impl StatusLine {
    pub(crate) fn open() -> Option<Self> {
        if !io::stdout().is_terminal() {
            return None;
        }
        let terminal = native::Terminal::open()?;
        terminal.columns()?;
        Some(Self {
            terminal,
            visible: false,
        })
    }

    pub(crate) fn show(&mut self, message: &str) {
        if let Some(columns) = self.terminal.columns() {
            let mut out = io::stdout().lock();
            self.visible |= replace(&mut out, columns, message).is_ok();
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.visible {
            let mut out = io::stdout().lock();
            let _ = out
                .write_all(CLEAR_ROW.as_bytes())
                .and_then(|()| out.flush());
            self.visible = false;
        }
    }
}

impl Drop for StatusLine {
    fn drop(&mut self) {
        if self.visible {
            let mut out = io::stdout().lock();
            let _ = out.write_all(b"\r\n").and_then(|()| out.flush());
        }
    }
}

fn replace(out: &mut impl Write, columns: u16, message: &str) -> io::Result<()> {
    // Leave the last column free so the terminal never schedules a wrap.
    let mut remaining = usize::from(columns.saturating_sub(1));
    let mut text = String::from(CLEAR_ROW);
    for ch in message.chars() {
        let ch = if ch.is_control() { '?' } else { ch };
        let width = ch.width().unwrap_or(0);
        if width > remaining {
            break;
        }
        text.push(ch);
        remaining -= width;
    }
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[cfg(windows)]
mod native {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
        SetConsoleMode,
    };

    pub(super) struct Terminal {
        output: HANDLE,
        restore: Option<CONSOLE_MODE>,
    }

    impl Terminal {
        pub(super) fn open() -> Option<Self> {
            let output = HANDLE(std::io::stdout().as_raw_handle());
            let mut original = CONSOLE_MODE::default();
            // SAFETY: The process owns stdout and `original` lives through the call.
            unsafe { GetConsoleMode(output, &mut original) }.ok()?;
            let requested = original | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            let restore = if requested == original {
                None
            } else {
                // SAFETY: stdout was confirmed to be an output console handle.
                unsafe { SetConsoleMode(output, requested) }.ok()?;
                Some(original)
            };
            Some(Self { output, restore })
        }

        pub(super) fn columns(&self) -> Option<u16> {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            // SAFETY: `info` is writable and the process owns the console handle.
            unsafe { GetConsoleScreenBufferInfo(self.output, &mut info) }.ok()?;
            u16::try_from(i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1).ok()
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            if let Some(original) = self.restore {
                // SAFETY: The mode was read from the same process-owned handle.
                let _ = unsafe { SetConsoleMode(self.output, original) };
            }
        }
    }
}

#[cfg(not(windows))]
mod native {
    pub(super) struct Terminal;

    impl Terminal {
        pub(super) fn open() -> Option<Self> {
            (!std::env::var_os("TERM").is_some_and(|kind| kind == "dumb")).then_some(Self)
        }

        pub(super) fn columns(&self) -> Option<u16> {
            ratatui::crossterm::terminal::size()
                .ok()
                .map(|(columns, _)| columns)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successive_shorter_statuses_replace_one_row() {
        let mut output = Vec::new();
        replace(&mut output, 80, "→ cover.png (PNG, 320 × 200, 747 bytes)").unwrap();
        replace(&mut output, 80, "→ Page 2 / 3").unwrap();
        replace(&mut output, 80, "→ Page 1 / 3").unwrap();
        let replay = String::from_utf8(output).unwrap();
        assert_eq!(replay.split(CLEAR_ROW).last(), Some("→ Page 1 / 3"));
        assert_eq!(replay.matches(CLEAR_ROW).count(), 3);
        assert!(!replay.contains('\n'));
    }

    #[test]
    fn status_respects_terminal_columns_and_keeps_control_bytes_out_of_the_message() {
        let mut output = Vec::new();
        replace(&mut output, 6, "中\n文🦀").unwrap();
        assert_eq!(output, format!("{CLEAR_ROW}中?文").as_bytes());
    }
}
