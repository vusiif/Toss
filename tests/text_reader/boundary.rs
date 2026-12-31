//! Exercise the shipping text policy and CLI boundaries.
#[path = "../../src/backend/text_reader/sample.rs"]
mod policy;
use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};
use policy::{LIMIT, eligible, sample, sample_sized};
use std::path::Path;

fn candidate(path: &Path) -> bool {
    eligible(path)
        && std::fs::File::open(path)
            .and_then(sample)
            .is_ok_and(|encoding| encoding.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn text_needs_both_an_eligible_name_and_a_readable_sample() {
        let root = tempdir().unwrap();
        for name in [
            "app.log",
            "app.log.1",
            "app.log.20261231",
            "syslog.2",
            "notes.TXT",
            "a.b.LoG",
            "data.JSON",
            "main.ts",
            "README",
            "Makefile",
            "Dockerfile",
            "LICENSE",
        ] {
            let path = root.path().join(name);
            for text in [
                "simple",
                "\u{feff}日志\r\n",
                "进度\r42%",
                "\x1b[32mOK\x1b[0m\n",
            ] {
                fs::write(&path, text).unwrap();
                assert!(candidate(&path), "expected {name} to be accepted");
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
                b"\x89PNG\r\n\x1a\n",
                b"MZ\x00\x00",
                b"PK\x03\x04",
            ] {
                fs::write(&path, bytes).unwrap();
                assert!(!candidate(&path), "{name} {bytes:?}");
            }
        }
        for name in [
            "data.tsv",
            "x.csv",
            "randomfile",
            "data.bin.1",
            "x.json.bak",
            ".json",
            "file.bin",
            "file.log.exe",
        ] {
            let path = root.path().join(name);
            fs::write(&path, "valid text").unwrap();
            assert!(!candidate(&path), "expected {name} to be rejected");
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
        assert!(sample(&bytes[..]).unwrap().is_none());
        bytes.extend([0xb8, 0xad]);
        assert_eq!(sample(&bytes[..]).unwrap(), Some(UTF_8));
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
            assert!(sample(&bytes[..]).unwrap().is_some());
            assert!(sample(&bytes[..LIMIT]).unwrap().is_none());
        }
        // Cut a two-byte and a four-byte GB18030 character after each byte.
        for last in ["中", "𠀀"] {
            let (last, _, _) = GB18030.encode(last);
            for kept in 1..last.len() {
                let mut bytes = b"\xc8\xd5\xd6\xbe".to_vec();
                bytes.resize(LIMIT - kept, b'a');
                bytes.extend(&last[..]);
                assert_eq!(sample(&bytes[..]).unwrap(), Some(GB18030));
                assert!(sample(&bytes[..LIMIT]).unwrap().is_none());
            }
        }
    }

    fn detect(bytes: &[u8]) -> Option<&'static Encoding> {
        sample(bytes).unwrap()
    }

    #[test]
    fn chinese_legacy_text_is_read_as_gb18030() {
        for text in [
            "日志",
            "[设置]\r\n; 注释\r\nname=测试\r\n",
            "1\r\n00:00:01,000 --> 00:00:02,000\r\n你好，世界。\r\n",
            "@echo off\r\nrem 清理临时文件\r\necho 完成！\r\n",
            "├─目录\n│  └─文件.txt\n",
            "\x1b[31m错误\x1b[0m 磁盘已满\n",
            // Traditional characters and a rare name, outside GB2312.
            "這是一個測試，請確認檔案的內容是否正確。",
            "朱镕基、𠀀字测试",
        ] {
            let (bytes, _, errors) = GB18030.encode(text);
            assert!(!errors);
            assert_eq!(detect(&bytes), Some(GB18030), "{text}");
            assert_eq!(detect(text.as_bytes()), Some(UTF_8), "{text}");
        }
        assert_eq!(detect(b"\xff\xfea\0"), Some(UTF_16LE));
        assert_eq!(detect(b"\x80 100 \xbc\xdb\xb8\xf1"), Some(GB18030));
    }

    #[test]
    fn other_bytes_that_happen_to_decode_as_gb18030_are_rejected() {
        use encoding_rs::{BIG5, SHIFT_JIS, WINDOWS_1251, WINDOWS_1252};
        for (encoding, text) in [
            (
                WINDOWS_1252,
                "na\u{ef}ve r\u{e9}sum\u{e9}s, caf\u{e9}s, \u{fc}ber",
            ),
            (WINDOWS_1251, "Ошибка: файл не найден, повторите попытку"),
            (BIG5, "這是一個測試，請確認檔案的內容是否正確。"),
            (SHIFT_JIS, "これはテストです。ファイルを確認してください。"),
        ] {
            let (bytes, _, errors) = encoding.encode(text);
            assert!(!errors);
            assert_eq!(detect(&bytes), None, "{}", encoding.name());
        }
        // One bad byte inside or after otherwise valid UTF-8.
        let text = "日志文件已经损坏，请检查磁盘。";
        for offset in 0..=text.len() {
            for bad in [0x81, 0xb0, 0xe6, 0xff] {
                let mut bytes = text.as_bytes().to_vec();
                bytes.insert(offset, bad);
                assert_eq!(detect(&bytes), None, "{bad:x} at {offset}");
            }
        }
        // Malformed GB18030, controls, and a BOM that rules GB18030 out.
        for bytes in [
            b"\xc8\xd5\xd6".as_slice(),
            b"\xc8\xd5\xff\xd6\xbe",
            b"\xc8\xd5\0\xd6\xbe",
            b"\xef\xbb\xbf\xc8\xd5\xd6\xbe",
        ] {
            assert_eq!(detect(bytes), None, "{bytes:?}");
        }
    }

    #[test]
    fn odd_length_large_utf16_files_are_rejected_before_opening() {
        for (bom, expected) in [([0xff, 0xfe], UTF_16LE), ([0xfe, 0xff], UTF_16BE)] {
            let le = bom[0] == 0xff;
            let mut bytes = bom.to_vec();
            for unit in "a".repeat(LIMIT / 2 + 100).encode_utf16() {
                bytes.extend(if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            assert_eq!(
                sample_sized(&bytes[..], bytes.len() as u64).unwrap(),
                Some(expected)
            );
            bytes.push(b'x');
            assert_eq!(sample_sized(&bytes[..], bytes.len() as u64).unwrap(), None);
        }
    }

    #[test]
    fn prefix_only_probes_cannot_prove_whole_file_validity() {
        let mut bytes = vec![b'x'; LIMIT];
        bytes.extend([0, 255]);
        let mut input = &bytes[..];
        assert_eq!(sample(&mut input).unwrap(), Some(UTF_8));
        assert_eq!(input, &[255]);
        assert_eq!(sample(b"%PDF-1.4\n".as_slice()).unwrap(), Some(UTF_8));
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
            ("a.json", b"{\"a\": 1}\n", "unknown"),
            ("a.xml", b"<?xml version=\"1.0\"?>\n<a/>\n", "unknown"),
            ("a.html", b"<!DOCTYPE html>\n<p>a</p>\n", "unknown"),
            (
                "a.svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>\n",
                "unknown",
            ),
            ("a.md", b"# title\n", "unknown"),
            ("a.ini", b"[a]\nb=1\n", "unknown"),
            ("a.yaml", b"a: 1\n", "unknown"),
            ("a.ps1", b"Get-Item .\n", "unknown"),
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
            assert_eq!(
                expected == "unknown" && candidate(&p),
                expected == "unknown" && name != "package.log",
                "{name}"
            );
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
