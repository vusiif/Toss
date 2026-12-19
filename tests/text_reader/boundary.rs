//! Test-only candidate for an explicit, interactive view of an otherwise
//! unknown input. The shipping dispatcher does not use this policy.
use encoding_rs::{DecoderResult, Encoding, UTF_8};
use std::io::{self, Read};
use std::path::Path;

const LIMIT: usize = 64 * 1024;

pub fn candidate(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("log") && !ext.eq_ignore_ascii_case("txt") {
        return false;
    }
    // Reject a symlink, directory or FIFO before opening it for the sample.
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    std::fs::File::open(path).and_then(sample).unwrap_or(false)
}

fn sample(input: impl Read) -> io::Result<bool> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn text_needs_both_an_eligible_name_and_a_readable_sample() {
        let root = tempdir().unwrap();
        for name in ["app.log", "notes.TXT", "a.b.LoG"] {
            let path = root.path().join(name);
            for text in [
                "simple",
                "\u{feff}日志\r\n",
                "进度\r42%",
                "\x1b[32mOK\x1b[0m\n",
            ] {
                fs::write(&path, text).unwrap();
                assert!(candidate(&path));
            }
            for bytes in [
                b"".as_slice(),
                b"\n\t ",
                b"\xef\xbb\xbf",
                b"abc\0def",
                b"a\x7fb",
                b"\xff\xfeX",
                b"\xff\xfe\x00\xd8",
                b"\xff\xfe\x00\x00\x41\x00\x00\x00",
                b"\xc8\xd5\xd6\xbe",
                b"\x89PNG\r\n\x1a\n",
                b"MZ\x00\x00",
                b"PK\x03\x04",
            ] {
                fs::write(&path, bytes).unwrap();
                assert!(!candidate(&path), "{bytes:?}");
            }
        }
        for name in [
            "app.log.1",
            "data.tsv",
            "x.csv",
            "README",
            "x.json",
            "file.bin",
            "file.log.exe",
        ] {
            let path = root.path().join(name);
            fs::write(&path, "valid text").unwrap();
            assert!(!candidate(&path));
        }
        let dir = root.path().join("folder.log");
        fs::create_dir(&dir).unwrap();
        assert!(!candidate(&dir));
        assert!(!candidate(&dir.join("missing.txt")));
    }

    #[test]
    fn a_split_codepoint_is_only_allowed_at_a_nonfinal_boundary() {
        let mut bytes = vec![b'a'; LIMIT - 1];
        bytes.push(0xe4);
        assert!(!sample(&bytes[..]).unwrap());
        bytes.extend([0xb8, 0xad]);
        assert!(sample(&bytes[..]).unwrap());
        for prefix in [[0xff, 0xfe], [0xfe, 0xff]] {
            let mut bytes = prefix.to_vec();
            let le = prefix[0] == 0xff;
            for unit in "x"
                .repeat(LIMIT / 2 - 2)
                .encode_utf16()
                .chain("𠀀".encode_utf16())
            {
                bytes.extend(if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            assert!(sample(&bytes[..]).unwrap());
            assert!(!sample(&bytes[..LIMIT]).unwrap());
        }
    }

    #[test]
    fn prefix_only_probes_cannot_prove_whole_file_validity() {
        let mut bytes = vec![b'x'; LIMIT];
        bytes.extend([0, 255]);
        let mut input = &bytes[..];
        assert!(sample(&mut input).unwrap());
        assert_eq!(input, &[255]);
        assert!(sample(b"%PDF-1.4\n".as_slice()).unwrap());
    }

    fn run(args: &[&str], path: &Path) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_toss"))
            .args(args)
            .arg(path)
            .output()
            .unwrap()
    }

    #[test]
    fn existing_routes_take_precedence_over_text_like_names_and_bytes() {
        let root = tempdir().unwrap();
        for (name, data, expected) in [
            ("document.log", b"%PDF-1.4\n".as_slice(), "PDF"),
            (
                "image.txt",
                include_bytes!("../corpus/image/odd.png").as_slice(),
                "image",
            ),
            (
                "archive.log",
                include_bytes!("../corpus/archive/valid/simple.7z").as_slice(),
                "archive",
            ),
            (
                // This ZIP has a JAR manifest. Content detection protects
                // unnamed packages from the generic ZIP extraction fallback.
                "package.log",
                include_bytes!("../corpus/archive/valid/simple.zip").as_slice(),
                if cfg!(feature = "content-detection") {
                    "unknown"
                } else {
                    "archive"
                },
            ),
            ("table.Csv", b"title,price\nbread,5\n", "spreadsheet"),
            ("notes.tsv", b"a\tb\n", "spreadsheet"),
            ("log.txt", b"plain text\n", "unknown"),
        ] {
            let p = root.path().join(name);
            fs::write(&p, data).unwrap();
            let info = run(&["info"], &p);
            assert!(info.status.success());
            let report = String::from_utf8_lossy(&info.stdout);
            assert!(
                report.contains(&format!("Detected type: {expected}")),
                "{name}: {report}"
            );
            assert_eq!(expected == "unknown" && candidate(&p), name == "log.txt");
        }
    }

    #[test]
    fn redirecting_a_log_preserves_the_existing_cli_contract() {
        let root = tempdir().unwrap();
        let p = root.path().join("app.log");
        fs::write(&p, "PRIVATE_LOG_MARKER\n").unwrap();
        assert!(candidate(&p));
        let auto = run(&[], &p);
        let info = run(&["info"], &p);
        assert!(auto.status.success() && info.status.success());
        assert_eq!(auto.stdout, info.stdout);
        assert!(!String::from_utf8_lossy(&auto.stdout).contains("PRIVATE_LOG_MARKER"));
        let view = run(&["view"], &p);
        assert_eq!(view.status.code(), Some(3));
        assert!(view.stdout.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn special_files_and_symlinks_are_not_candidates() {
        let root = tempdir().unwrap();
        let socket = root.path().join("socket.log");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(!candidate(&socket));
        let target = root.path().join("valid.txt");
        fs::write(&target, "ordinary text").unwrap();
        let link = root.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(candidate(&target));
        assert!(!candidate(&link));
    }
}
