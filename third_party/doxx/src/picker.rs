//! Asking the terminal which picture protocol it speaks.
//!
//! `Picker::from_query_stdio` reads the replies on a second thread. When the
//! terminal stays silent it gives up on that thread but cannot stop it: the
//! thread keeps waiting for input, swallows the user's next key, and then puts
//! back the line-buffered mode it had saved, so later keys wait for Enter.
//! This asks the same questions but waits with a deadline on the calling
//! thread, so nothing is left behind.
//!
//! Toss's terminal image viewer compiles this same file.

use ratatui_image::picker::Picker;

/// Decide how to draw pictures in the terminal on stdin and stdout.
#[expect(
    deprecated,
    reason = "The only constructor that takes a known cell size"
)]
pub fn detect() -> Picker {
    #[cfg(unix)]
    if let Ok(picker) = unix::detect() {
        return picker;
    }
    Picker::from_fontsize((8, 16).into())
}

#[cfg(unix)]
mod unix {
    use std::env;
    use std::io::{self, Write};
    use std::os::fd::{AsFd, BorrowedFd};
    use std::time::{Duration, Instant};

    use ratatui_image::picker::cap_parser::{Parser, QueryStdioOptions, Response};
    use ratatui_image::picker::{Picker, ProtocolType};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::Errno;
    use rustix::termios::{self, LocalModes, OptionalActions, Termios};

    /// How long the whole answer may take. Slow remote links need most of it.
    const TIMEOUT: Duration = Duration::from_secs(2);

    #[derive(Debug, Default, PartialEq)]
    pub(super) struct Answer {
        kitty: bool,
        sixel: bool,
        pub(super) cell: Option<(u16, u16)>,
    }

    impl Answer {
        pub(super) fn protocol(&self) -> Option<ProtocolType> {
            if self.kitty {
                Some(ProtocolType::Kitty)
            } else if self.sixel {
                Some(ProtocolType::Sixel)
            } else {
                None
            }
        }
    }

    #[expect(
        deprecated,
        reason = "The only constructor that takes a known cell size"
    )]
    pub(super) fn detect() -> io::Result<Picker> {
        // Finds tmux, and lets the query through to the terminal around it.
        let fallback = Picker::halfblocks();
        let named = |name: &str| env::var_os(name).is_some_and(|value| !value.is_empty());
        let mut options = QueryStdioOptions::default();
        if named("WEZTERM_EXECUTABLE") || named("KONSOLE_VERSION") {
            // Both claim protocols they draw incorrectly.
            options.blacklist_protocols = vec![ProtocolType::Kitty, ProtocolType::Sixel];
        }
        let query = Parser::query(fallback.tmux_detected(), options);
        let answer = ask(io::stdin().as_fd(), &mut io::stdout(), &query, TIMEOUT)?;

        // Without a real cell size only half-blocks come out in proportion.
        let Some(cell) = answer.cell.or_else(window_cell) else {
            return Ok(fallback);
        };
        let mut picker = Picker::from_fontsize(cell.into());
        if let Some(protocol) = answer.protocol() {
            picker.set_protocol_type(protocol);
        }
        Ok(picker)
    }

    fn window_cell() -> Option<(u16, u16)> {
        let size = termios::tcgetwinsize(io::stdout()).ok()?;
        let width = size.ws_xpixel.checked_div(size.ws_col)?;
        let height = size.ws_ypixel.checked_div(size.ws_row)?;
        (width > 0 && height > 0).then_some((width, height))
    }

    /// Puts the terminal back as it was, on every way out.
    struct Restore<'a>(BorrowedFd<'a>, Termios);

    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            let _ = termios::tcsetattr(self.0, OptionalActions::Now, &self.1);
        }
    }

    /// Send `query` and collect replies until the closing status report or
    /// `timeout`. A silent terminal gives an empty answer.
    pub(super) fn ask(
        input: BorrowedFd<'_>,
        output: &mut impl Write,
        query: &str,
        timeout: Duration,
    ) -> io::Result<Answer> {
        let saved = termios::tcgetattr(input)?;
        let mut unbuffered = saved.clone();
        unbuffered.local_modes &= !(LocalModes::ICANON | LocalModes::ECHO);
        let _restore = Restore(input, saved);
        termios::tcsetattr(input, OptionalActions::Drain, &unbuffered)?;
        output.write_all(query.as_bytes())?;
        output.flush()?;

        let deadline = Instant::now() + timeout;
        let mut answer = Answer::default();
        let mut parser = Parser::new();
        // One byte at a time: whatever follows the closing report was typed by
        // the user and must stay in the terminal for the viewer.
        let mut bytes = [0; 1];
        while wait(input, deadline)? {
            let read = match rustix::io::read(input, &mut bytes) {
                Ok(0) => break,
                Ok(read) => read,
                Err(Errno::INTR) => continue,
                Err(err) => return Err(err.into()),
            };
            for &byte in &bytes[..read] {
                for response in parser.push(char::from(byte)) {
                    match response {
                        Response::Kitty => answer.kitty = true,
                        Response::Sixel => answer.sixel = true,
                        Response::CellSize(Some(cell)) => answer.cell = Some(cell),
                        Response::Status => return Ok(answer),
                        _ => {}
                    }
                }
            }
        }
        Ok(answer)
    }

    /// Whether input arrived before `deadline`.
    fn wait(input: BorrowedFd<'_>, deadline: Instant) -> io::Result<bool> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let left = Timespec::try_from(left).map_err(io::Error::other)?;
            let mut fds = [PollFd::from_borrowed_fd(input, PollFlags::IN)];
            match poll(&mut fds, Some(&left)) {
                Ok(ready) => return Ok(ready > 0),
                Err(Errno::INTR) => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::time::{Duration, Instant};

    use ratatui_image::picker::ProtocolType;
    use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};
    use rustix::termios::{LocalModes, tcgetattr};

    use super::unix::ask;

    /// The keyboard end and the program end of a new terminal.
    fn terminal() -> (File, File) {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY;
        let keyboard = openpt(flags).unwrap();
        grantpt(&keyboard).unwrap();
        unlockpt(&keyboard).unwrap();
        let program = ioctl_tiocgptpeer(&keyboard, flags).unwrap();
        (keyboard.into(), program.into())
    }

    #[test]
    fn a_silent_terminal_keeps_its_mode_and_its_next_key() {
        let (mut keyboard, program) = terminal();
        let started = Instant::now();
        let answer = ask(
            program.as_fd(),
            &mut Vec::new(),
            "?",
            Duration::from_millis(50),
        )
        .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert_eq!(answer, Default::default());
        let modes = tcgetattr(&program).unwrap().local_modes;
        assert!(modes.contains(LocalModes::ICANON | LocalModes::ECHO));

        // Give a leftover reader time to steal the key before looking for it.
        keyboard.write_all(b"q\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let mut key = [0; 8];
        let read = rustix::io::read(&program, &mut key).unwrap();
        assert_eq!(&key[..read], b"q\n");
    }

    #[test]
    fn replies_are_understood_and_end_the_wait_early() {
        let (mut keyboard, program) = terminal();
        // The reply is typed once the query is out, as a terminal would.
        struct Reply<'a>(&'a mut File);
        impl Write for Reply<'_> {
            fn write(&mut self, query: &[u8]) -> std::io::Result<usize> {
                self.0
                    .write_all(b"\x1b_Gi=31;OK\x1b\\\x1b[?62;4c\x1b[6;16;8t\x1b[0nq\n")?;
                Ok(query.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let started = Instant::now();
        let answer = ask(
            program.as_fd(),
            &mut Reply(&mut keyboard),
            "?",
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(answer.protocol(), Some(ProtocolType::Kitty));
        assert_eq!(answer.cell, Some((8, 16)));

        // The key typed right behind the last reply is still there.
        let mut key = [0; 8];
        let read = rustix::io::read(&program, &mut key).unwrap();
        assert_eq!(&key[..read], b"q\n");
    }
}
