//! Protocol selection, tmux/iTerm2 environment detection, and terminal query parser.

use std::env;
use std::process::{Command, Stdio};
use std::sync::Once;
use std::thread;
use std::time::{Duration, Instant};

use image::DynamicImage;

use crate::{
    FontSize,
    protocol::{
        StatefulProtocol, StatefulProtocolInner,
        halfblocks::Halfblocks,
        iterm2::Iterm2,
        kitty::{StatefulKitty, next_image_id},
        sixel::Sixel,
    },
};

/// Graphics protocol backend selected for terminal rendering.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum ProtocolType {
    Halfblocks,
    Sixel,
    Kitty,
    Iterm2,
}

/// Holds detected cell size, graphics protocol, and tmux passthrough flag.
#[derive(Clone, Debug)]
pub struct Picker {
    font_size: FontSize,
    protocol_type: ProtocolType,
    is_tmux: bool,
}

impl Picker {
    /// Creates a half-block picker with default `(10, 20)` cell proportions and
    /// detects whether the process is running inside tmux.
    pub fn halfblocks() -> Self {
        let (is_tmux, _tmux_proto) = detect_tmux_and_outer_protocol_from_env();
        Self {
            font_size: FontSize::new(10, 20),
            protocol_type: ProtocolType::Halfblocks,
            is_tmux,
        }
    }

    /// Creates a picker for a known cell size, choosing iTerm2 from environment
    /// hints when present and falling back to half-blocks.
    pub fn from_fontsize(font_size: FontSize) -> Self {
        let (is_tmux, tmux_proto) = detect_tmux_and_outer_protocol_from_env();
        let iterm2_proto = iterm2_from_env();
        let protocol_type = tmux_proto
            .or(iterm2_proto)
            .unwrap_or(ProtocolType::Halfblocks);
        Self {
            font_size,
            protocol_type,
            is_tmux,
        }
    }

    /// Returns the active graphics protocol.
    pub fn protocol_type(&self) -> ProtocolType {
        self.protocol_type
    }

    /// Overrides the active graphics protocol.
    pub fn set_protocol_type(&mut self, protocol_type: ProtocolType) {
        self.protocol_type = protocol_type;
    }

    /// Returns the terminal cell size in pixels.
    pub fn font_size(&self) -> FontSize {
        self.font_size
    }

    /// Whether launch-time environment detection found tmux.
    pub fn tmux_detected(&self) -> bool {
        self.is_tmux
    }

    /// Overrides whether escape sequences are wrapped for tmux passthrough.
    pub fn set_tmux(&mut self, is_tmux: bool) {
        self.is_tmux = is_tmux;
    }

    /// Builds a stateful resizing protocol for `image`.
    pub fn new_resize_protocol(&self, image: DynamicImage) -> StatefulProtocol {
        let inner = match self.protocol_type {
            ProtocolType::Halfblocks => StatefulProtocolInner::Halfblocks(Halfblocks::default()),
            ProtocolType::Sixel => StatefulProtocolInner::Sixel(Sixel::new_stateful(self.is_tmux)),
            ProtocolType::Kitty => {
                StatefulProtocolInner::Kitty(StatefulKitty::new(next_image_id(), self.is_tmux))
            }
            ProtocolType::Iterm2 => {
                StatefulProtocolInner::Iterm2(Iterm2::new_stateful(self.is_tmux))
            }
        };
        StatefulProtocol::new(image, self.font_size, inner)
    }
}

const TMUX_TIMEOUT: Duration = Duration::from_millis(200);
const TMUX_POLL_INTERVAL: Duration = Duration::from_millis(5);

fn run_command_with_timeout(mut command: Command, timeout: Duration) -> bool {
    let Ok(mut child) = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                thread::sleep(remaining.min(TMUX_POLL_INTERVAL));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

static TMUX_PASSTHROUGH: Once = Once::new();

fn detect_tmux_and_outer_protocol_from_env() -> (bool, Option<ProtocolType>) {
    let (is_tmux, proto) = detect_tmux_and_outer_protocol_with(|name| env::var(name).ok());
    if is_tmux {
        TMUX_PASSTHROUGH.call_once(|| {
            let mut command = Command::new("tmux");
            command.args(["set", "-p", "allow-passthrough", "on"]);
            let _ = run_command_with_timeout(command, TMUX_TIMEOUT);
        });
    }
    (is_tmux, proto)
}

fn detect_tmux_and_outer_protocol_with(
    get_var: impl Fn(&str) -> Option<String>,
) -> (bool, Option<ProtocolType>) {
    let in_tmux = get_var("TERM").is_some_and(|term| term.starts_with("tmux"))
        || get_var("TERM_PROGRAM").is_some_and(|prog| prog == "tmux");
    if !in_tmux {
        return (false, None);
    }

    const OUTER_TERM_HINTS: [(&str, ProtocolType); 2] = [
        ("ITERM_SESSION_ID", ProtocolType::Iterm2),
        ("WEZTERM_EXECUTABLE", ProtocolType::Iterm2),
    ];
    for (hint, proto) in OUTER_TERM_HINTS {
        if get_var(hint).is_some_and(|s| !s.is_empty()) {
            return (true, Some(proto));
        }
    }
    (true, None)
}

fn iterm2_from_env() -> Option<ProtocolType> {
    iterm2_from_env_with(|name| env::var(name).ok())
}

fn iterm2_from_env_with(get_var: impl Fn(&str) -> Option<String>) -> Option<ProtocolType> {
    if get_var("TERM_PROGRAM").is_some_and(|term_program| {
        term_program.contains("iTerm")
            || term_program.contains("WezTerm")
            || term_program.contains("mintty")
            || term_program.contains("vscode")
            || term_program.contains("Tabby")
            || term_program.contains("Hyper")
            || term_program.contains("rio")
            || term_program.contains("Bobcat")
            || term_program.contains("WarpTerminal")
    }) {
        return Some(ProtocolType::Iterm2);
    }
    if get_var("LC_TERMINAL").is_some_and(|lc_term| lc_term.contains("iTerm")) {
        return Some(ProtocolType::Iterm2);
    }
    None
}

/// Terminal capability query builder and response parser.
pub mod cap_parser {
    use std::fmt::Write;

    use super::ProtocolType;

    /// Maximum buffered bytes for a single escape sequence before resetting.
    const MAX_SEQUENCE_BYTES: usize = 256;

    /// Options controlling which graphics probes [`Parser::query`] emits.
    #[derive(Default, Clone, Debug)]
    pub struct QueryStdioOptions {
        /// Protocols omitted from the capability query.
        pub blacklist_protocols: Vec<ProtocolType>,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum ResponseParseState {
        Unknown,
        Csi,
        Kitty,
    }

    /// Parsed terminal reply item.
    #[derive(Debug, PartialEq, Eq, Clone)]
    pub enum Response {
        Kitty,
        Sixel,
        CellSize(Option<(u16, u16)>),
        Status,
    }

    /// Incremental byte-by-byte parser for terminal capability replies.
    pub struct Parser {
        data: String,
        sequence: ResponseParseState,
    }

    impl Default for Parser {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Parser {
        pub fn new() -> Self {
            Self {
                data: String::new(),
                sequence: ResponseParseState::Unknown,
            }
        }

        /// Returns `(start, escape, end)` wrappers for direct or tmux passthrough output.
        pub fn tmux_start_escape_end(is_tmux: bool) -> (&'static str, &'static str, &'static str) {
            match is_tmux {
                false => ("", "\x1b", ""),
                true => ("\x1bPtmux;", "\x1b\x1b", "\x1b\\"),
            }
        }

        /// Builds the terminal query sequence for Kitty, Sixel, cell size, and DSR.
        pub fn query(is_tmux: bool, options: QueryStdioOptions) -> String {
            let (start, escape, end) = Self::tmux_start_escape_end(is_tmux);

            let mut buf = String::with_capacity(100);
            buf.push_str(start);

            if !options.blacklist_protocols.contains(&ProtocolType::Kitty) {
                write!(buf, "{escape}_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA{escape}\\").unwrap();
            }
            if !options.blacklist_protocols.contains(&ProtocolType::Sixel) {
                write!(buf, "{escape}[c").unwrap();
            }
            write!(buf, "{escape}[16t").unwrap();
            write!(buf, "{escape}[5n").unwrap();
            buf.push_str(end);
            buf
        }

        /// Feeds one character from the terminal reply stream.
        pub fn push(&mut self, next: char) -> Vec<Response> {
            match self.sequence {
                ResponseParseState::Unknown => {
                    match (&self.data[..], next) {
                        (_, '\x1b') => return self.restart(),
                        ("_Gi=31", ';') => self.sequence = ResponseParseState::Kitty,
                        ("[", _) => self.sequence = ResponseParseState::Csi,
                        _ => {}
                    }
                    self.push_bounded(next);
                }
                ResponseParseState::Csi => {
                    if self.data == "[0" && next == 'n' {
                        self.restart();
                        return vec![Response::Status];
                    }
                    match next {
                        'c' if self.data.starts_with("[?") => {
                            let mut caps = Vec::new();
                            for cap in self.data[2..].split(';') {
                                if cap == "4" {
                                    caps.push(Response::Sixel);
                                }
                            }
                            self.restart();
                            return caps;
                        }
                        't' => {
                            let mut cell_size = None;
                            let mut parts = self.data.split(';');
                            if let (Some(_), Some(h), Some(w), None) =
                                (parts.next(), parts.next(), parts.next(), parts.next())
                                && let (Ok(h), Ok(w)) = (h.parse::<u16>(), w.parse::<u16>())
                                && w > 0
                                && h > 0
                            {
                                cell_size = Some((w, h));
                            }
                            self.restart();
                            return vec![Response::CellSize(cell_size)];
                        }
                        '\x1b' => return self.restart(),
                        _ => self.push_bounded(next),
                    }
                }
                ResponseParseState::Kitty => match next {
                    '\\' => {
                        let caps = if self.data == "_Gi=31;OK\x1b" {
                            vec![Response::Kitty]
                        } else {
                            Vec::new()
                        };
                        self.restart();
                        return caps;
                    }
                    _ => self.push_bounded(next),
                },
            }
            Vec::new()
        }

        fn push_bounded(&mut self, ch: char) {
            if self.data.len() >= MAX_SEQUENCE_BYTES {
                self.restart();
                return;
            }
            self.data.push(ch);
        }

        fn restart(&mut self) -> Vec<Response> {
            self.data.clear();
            self.sequence = ResponseParseState::Unknown;
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::cap_parser::{Parser, QueryStdioOptions, Response};
    use super::*;

    fn parse(response: &str) -> Vec<Response> {
        let mut parser = Parser::new();
        let mut out = Vec::new();
        for ch in response.chars() {
            out.extend(parser.push(ch));
        }
        out
    }

    #[test]
    fn query_matches_expected_sequences() {
        assert_eq!(
            Parser::query(false, QueryStdioOptions::default()),
            "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c\x1b[16t\x1b[5n"
        );
        assert_eq!(
            Parser::query(
                true,
                QueryStdioOptions {
                    blacklist_protocols: vec![ProtocolType::Kitty, ProtocolType::Sixel],
                }
            ),
            "\x1bPtmux;\x1b\x1b[16t\x1b\x1b[5n\x1b\\"
        );
    }

    #[test]
    fn parser_extracts_kitty_sixel_cell_size_and_status() {
        let caps = parse("\x1b_Gi=31;OK\x1b\\\x1b[?64;4c\x1b[6;16;8t\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::Kitty,
                Response::Sixel,
                Response::CellSize(Some((8, 16))),
                Response::Status,
            ]
        );
    }

    #[test]
    fn parser_handles_garbage_and_zero_cell_size() {
        assert_eq!(
            parse("\x1bgarbage\x1b[6;0;8t\x1b[0n"),
            vec![Response::CellSize(None), Response::Status]
        );
        let long = "x".repeat(4096) + "\x1b[0n";
        assert_eq!(parse(&long), vec![Response::Status]);
    }

    #[test]
    fn env_detection_matches_tmux_and_iterm2_rules() {
        assert_eq!(detect_tmux_and_outer_protocol_with(|_| None), (false, None));
        assert_eq!(
            detect_tmux_and_outer_protocol_with(|k| match k {
                "TERM" => Some("tmux-256color".into()),
                "ITERM_SESSION_ID" => Some("w0t0p0".into()),
                _ => None,
            }),
            (true, Some(ProtocolType::Iterm2))
        );
        assert_eq!(
            detect_tmux_and_outer_protocol_with(|k| match k {
                "TERM_PROGRAM" => Some("tmux".into()),
                "WEZTERM_EXECUTABLE" => Some("/usr/bin/wezterm".into()),
                _ => None,
            }),
            (true, Some(ProtocolType::Iterm2))
        );
        assert_eq!(
            iterm2_from_env_with(|k| (k == "TERM_PROGRAM").then(|| "WezTerm".into())),
            Some(ProtocolType::Iterm2)
        );
        assert_eq!(
            iterm2_from_env_with(|k| (k == "LC_TERMINAL").then(|| "iTerm2".into())),
            Some(ProtocolType::Iterm2)
        );
        assert_eq!(
            iterm2_from_env_with(|k| (k == "TERM_PROGRAM").then(|| "xterm".into())),
            None
        );
    }

    #[test]
    fn command_timeout_returns_promptly_and_reaps_slow_child() {
        #[cfg(unix)]
        let slow = {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "sleep 5"]);
            cmd
        };
        #[cfg(windows)]
        let slow = {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "ping -n 6 127.0.0.1 >nul"]);
            cmd
        };
        let started = Instant::now();
        assert!(!run_command_with_timeout(slow, Duration::from_millis(50)));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "slow command was not terminated promptly: {:?}",
            started.elapsed()
        );

        #[cfg(unix)]
        let fast = Command::new("true");
        #[cfg(windows)]
        let fast = {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "exit 0"]);
            cmd
        };
        assert!(run_command_with_timeout(fast, Duration::from_secs(2)));
    }
}
