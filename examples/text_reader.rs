//! Standalone reader with an optional legacy encoding override.
#[path = "../src/backend/text_reader/mod.rs"]
pub mod text_reader;

use encoding_rs::{GB18030, UTF_8};
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
};
use text_reader::Source;

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    let encoding = if args.peek().is_some_and(|s| s == "--gb18030") {
        args.next();
        GB18030
    } else {
        UTF_8
    };
    let Some(path) = args
        .next()
        .map(PathBuf::from)
        .filter(|_| args.next().is_none())
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: text_reader [--gb18030] FILE",
        ));
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Interactive reading requires a terminal"));
    }
    text_reader::view(&path, Source::open(&path)?, encoding, Source::open)
}
