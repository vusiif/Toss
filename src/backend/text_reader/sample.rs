//! Bounded, strict prefix check for otherwise unclassified text.
use encoding_rs::{DecoderResult, Encoding, UTF_8};
use std::io::{self, Read};
use std::path::Path;
pub const LIMIT: usize = 64 * 1024;

/// Suffixes worth sampling. The name only opens the door: classification must
/// leave the file unknown and [`sample`] must still find text in it. CSV and
/// TSV belong to the table viewer and stay out.
#[rustfmt::skip]
const EXTENSIONS: &[&str] = &[
    // Plain text, logs and subtitles
    "log", "txt", "text", "md", "markdown", "rst", "tex", "srt", "vtt",
    // Data, markup and configuration
    "json", "jsonl", "ndjson", "json5", "jsonc", "xml", "html", "htm", "css", "svg", "yaml", "yml",
    "toml", "ini", "inf", "cfg", "conf", "config", "properties", "reg",
    // Scripts, source and patches
    "sh", "bash", "ps1", "psm1", "bat", "cmd", "sql", "py", "js", "ts", "rs", "go", "c", "h", "cpp",
    "hpp", "cs", "java", "kt", "rb", "php", "lua", "diff", "patch",
];

pub fn eligible(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    if !EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
    {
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
