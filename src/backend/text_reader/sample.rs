//! Bounded, strict prefix check for otherwise unclassified text.
use encoding_rs::{DecoderResult, Encoding, UTF_8};
use std::io::{self, Read};
use std::path::Path;
pub const LIMIT: usize = 64 * 1024;
pub fn eligible(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("log") && !ext.eq_ignore_ascii_case("txt") {
        return false;
    }
    // Reject a symlink, directory or FIFO before opening it for the sample.
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

pub fn sample(input: impl Read) -> io::Result<bool> {
    let mut bytes = Vec::with_capacity(LIMIT + 1);
    input.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let final_block = bytes.len() <= LIMIT;
    bytes.truncate(LIMIT);
    let (encoding, skip) = Encoding::for_bom(&bytes).unwrap_or((UTF_8, 0));
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut text = String::with_capacity(bytes.len() * 3 + 16);
    let (result, used) =
        decoder.decode_to_string_without_replacement(&bytes[skip..], &mut text, final_block);
    // Allow terminal color sequences in logs. The renderer makes escape
    // characters inert, and never forwards the original bytes to a terminal.
    Ok(result == DecoderResult::InputEmpty
        && used == bytes.len() - skip
        && !text.trim().is_empty()
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\x1b')))
}
