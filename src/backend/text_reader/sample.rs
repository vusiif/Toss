//! Bounded, strict prefix check for otherwise unclassified text.
use encoding_rs::{DecoderResult, Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};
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

/// Common extensionless text filenames (matched case-insensitively).
#[rustfmt::skip]
const EXTENSIONLESS_NAMES: &[&str] = &[
    "readme", "license", "licence", "notice", "copying", "authors", "contributors",
    "changelog", "changes", "history", "install", "news", "todo",
    "makefile", "gnumakefile", "dockerfile", "containerfile", "vagrantfile",
    "jenkinsfile", "procfile", "justfile", "brewfile", "gemfile", "rakefile",
    "hosts", "syslog", "messages", "dmesg",
];

fn has_known_extension(ext: &str) -> bool {
    EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

fn eligible_name(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        if has_known_extension(ext) {
            return true;
        }
        // Rotated logs such as `app.log.1`, `app.log.20261231`, `syslog.1`.
        if !ext.is_empty()
            && ext.len() <= 16
            && ext.bytes().all(|b| b.is_ascii_digit())
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let inner = Path::new(stem);
            if let Some(inner_ext) = inner.extension().and_then(|s| s.to_str()) {
                return has_known_extension(inner_ext);
            }
            return EXTENSIONLESS_NAMES
                .iter()
                .any(|known| stem.eq_ignore_ascii_case(known));
        }
        return false;
    }
    EXTENSIONLESS_NAMES
        .iter()
        .any(|known| file_name.eq_ignore_ascii_case(known))
}

pub fn eligible(path: &Path) -> bool {
    if !eligible_name(path) {
        return false;
    }
    // Reject a symlink, directory or FIFO before opening it for the sample.
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

/// The encoding to read the file with, or `None` when it does not look like
/// text. A BOM decides alone. Without one, UTF-8 comes first and GB18030 (a
/// superset of GBK) is only tried on bytes that are not UTF-8.
pub fn sample(input: impl Read) -> io::Result<Option<&'static Encoding>> {
    let mut bytes = Vec::with_capacity(LIMIT + 1);
    input.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let final_block = bytes.len() <= LIMIT;
    bytes.truncate(LIMIT);
    if let Some((encoding, skip)) = Encoding::for_bom(&bytes) {
        if encoding == UTF_8 {
            return Ok(utf8_prefix(&bytes[skip..], final_block)
                .is_some_and(readable)
                .then_some(UTF_8));
        }
        let text = decode(encoding, &bytes[skip..], final_block);
        return Ok(text.is_some_and(|text| readable(&text)).then_some(encoding));
    }
    if let Some(text) = utf8_prefix(&bytes, final_block) {
        return Ok(readable(text).then_some(UTF_8));
    }
    let text = decode(GB18030, &bytes, final_block);
    let accepted = text.is_some_and(|text| readable(&text) && !has_private_use(&text))
        && mostly_common_chinese(&bytes);
    Ok(accepted.then_some(GB18030))
}

/// Like [`sample`], but also rejects odd-length UTF-16 files up front so a
/// truncated >64 KiB UTF-16 file fails with the same unsupported exit code as
/// a small one instead of entering the terminal viewer first.
pub fn sample_sized(input: impl Read, total_bytes: u64) -> io::Result<Option<&'static Encoding>> {
    let Some(encoding) = sample(input)? else {
        return Ok(None);
    };
    if (encoding == UTF_16LE || encoding == UTF_16BE) && !total_bytes.is_multiple_of(2) {
        return Ok(None);
    }
    Ok(Some(encoding))
}

/// Validate UTF-8 without allocating a 192 KiB scratch string. When
/// `final_block` is false, an incomplete multi-byte sequence cut off at the
/// 64 KiB boundary is accepted, matching `encoding_rs` streaming behavior.
fn utf8_prefix(bytes: &[u8], final_block: bool) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(err) if !final_block && err.error_len().is_none() => {
            std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

fn decode(encoding: &'static Encoding, bytes: &[u8], final_block: bool) -> Option<String> {
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut text = String::with_capacity(bytes.len() * 3 + 16);
    let (result, used) =
        decoder.decode_to_string_without_replacement(bytes, &mut text, final_block);
    (result == DecoderResult::InputEmpty && used == bytes.len()).then_some(text)
}

fn readable(text: &str) -> bool {
    // Allow terminal color sequences in logs. The renderer makes escape
    // characters inert, and never forwards the original bytes to a terminal.
    !text.trim().is_empty()
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\x1b'))
}

/// GB18030 maps its user-defined areas here. Chinese text hardly ever uses
/// them, while Big5 read as GB18030 lands in them constantly.
fn has_private_use(text: &str) -> bool {
    text.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c))
}

/// GB18030 assigns nearly every byte pair, so decoding alone proves little:
/// Western single-byte text and damaged UTF-8 often pass. Require at least
/// half of the non-ASCII characters to be GB2312 symbols or its 3755 most
/// frequent hanzi, which make up almost all of real Chinese text.
///
/// `bytes` must already have decoded as GB18030, except for a cut-off tail.
fn mostly_common_chinese(bytes: &[u8]) -> bool {
    let (mut common, mut total) = (0, 0);
    let mut rest = bytes;
    while let [lead, tail @ ..] = rest {
        // 0x80 is a lone euro sign in Windows' variant of GBK.
        if *lead <= 0x80 {
            rest = tail;
            continue;
        }
        let Some(&trail) = tail.first() else { break };
        total += 1;
        if matches!(lead, 0xa1..=0xa9 | 0xb0..=0xd7) && trail >= 0xa1 {
            common += 1;
        }
        // A digit in second place marks a four-byte sequence.
        let size = if trail.is_ascii_digit() { 4 } else { 2 };
        rest = rest.get(size..).unwrap_or_default();
    }
    common > 0 && common * 2 >= total
}
