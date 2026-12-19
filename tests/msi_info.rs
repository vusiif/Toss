//! Synthetic compound files only. No installer, package cache or Windows SDK needed.
use std::{fs, mem::DropGuard, process::Command};

fn report(name: &str, data: &[u8], args: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("toss-msi-{}-{name}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(name);
    let _cleanup = DropGuard::new(&path, |p| {
        let _ = fs::remove_file(p);
        let _ = fs::remove_dir(&dir);
    });
    fs::write(&path, data).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_toss"))
        .current_dir(&dir)
        .args(args)
        .arg(name)
        .output()
        .unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{result:?}"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(fs::read(&path).unwrap(), data);
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn a_suffix_and_a_compound_file_header_are_not_a_package() {
    let text = report(
        "truncated.msi",
        b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
        &["info"],
    );
    assert!(!text.contains("Windows Installer"));
    assert_eq!(text.trim_end().lines().count(), 6);
}

#[cfg(feature = "inspect")]
mod inspect {
    use super::*;
    use msi_cfb::{CompoundFile, Version};
    use std::io::{Cursor, Write};

    const ID: &str = "{12345678-0000-0000-0000-000000000001}";
    const PACKAGE: &str = "000C1084-0000-0000-C000-000000000046";

    fn table(name: &str) -> String {
        const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._";
        let index = |b: u8| ALPHABET.iter().position(|&a| a == b).unwrap() as u32;
        let mut encoded = String::from("\u{4840}");
        for pair in name.as_bytes().chunks(2) {
            let c = if pair.len() == 2 {
                0x3800 + index(pair[0]) + 64 * index(pair[1])
            } else {
                0x4800 + index(pair[0])
            };
            encoded.push(char::from_u32(c).unwrap());
        }
        encoded
    }

    fn summary() -> Vec<u8> {
        let mut bytes = vec![0; 48];
        bytes[..2].copy_from_slice(&[0xfe, 0xff]);
        bytes[24] = 1;
        bytes[28..44]
            .copy_from_slice(b"\xe0\x85\x9f\xf2\xf9\x4f\x68\x10\xab\x91\x08\x00\x2b\x27\xb3\xd9");
        bytes[44] = 48;
        for word in [40u32, 1, 7, 16, 30, 9] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(b"x64;1033\0");
        bytes.resize(88, 0);
        bytes
    }

    fn package(version: Version, clsid: &str, extra: &str, name: &[u8], summary: &[u8]) -> Vec<u8> {
        let mut db = CompoundFile::create_with_version(version, Cursor::new(Vec::new())).unwrap();
        db.set_storage_clsid("/", clsid.parse().unwrap()).unwrap();
        let long = version == Version::V4;
        let mut pool = if long { 0x8000_fde9u32 } else { 1252u32 }
            .to_le_bytes()
            .to_vec();
        let mut data = Vec::new();
        for value in [
            b"Property".as_slice(),
            b"ProductCode",
            b"ProductName",
            b"Private",
            ID.as_bytes(),
            name,
            b"not-for-display",
            extra.as_bytes(),
            b"Feature",
        ] {
            pool.extend((value.len() as u16).to_le_bytes());
            pool.extend(1u16.to_le_bytes());
            data.extend(value);
        }
        let ids = |values: &[u8]| {
            let mut out = Vec::new();
            for &v in values {
                out.extend([v, 0]);
                if long {
                    out.push(0);
                }
            }
            out
        };
        for (key, value) in [
            ("_StringPool", pool),
            ("_StringData", data),
            ("_Tables", ids(&[1, 8])),
            ("Property", ids(&[2, 3, 4, 5, 6, 7])),
        ] {
            db.create_stream(table(key))
                .unwrap()
                .write_all(&value)
                .unwrap();
        }
        db.create_stream("\u{5}SummaryInformation")
            .unwrap()
            .write_all(summary)
            .unwrap();
        db.into_inner().into_inner()
    }

    #[test]
    fn renamed_package_is_read_only_and_only_exposes_selected_properties() {
        let data = package(
            Version::V3,
            PACKAGE,
            "File",
            b"Caf\xe9\n\x1b[31m",
            &summary(),
        );
        let text = report("renamed.bin", &data, &["info"]);
        assert!(text.contains("Windows Installer (MSI)"), "{text}");
        assert!(text.contains("Café\\n\\u{1b}[31m"), "{text}");
        assert!(text.contains(ID) && text.contains("x64;1033"));
        assert!(!text.contains("not-for-display") && !text.contains('\x1b'));
        assert!(!text.contains("signature"));
        let auto = report("automatic.msi", &data, &[]);
        assert!(!auto.contains(ID) && !auto.contains("Café"));
    }

    #[test]
    fn product_names_use_the_declared_code_page_without_lossy_fallback() {
        for (page, bytes, expected) in [
            (936u16, &b"\xb0\xb2\xd7\xb0\xb0\xfc"[..], "安装包"),
            (950, b"\xa6w\xb8\xcb", "安裝"),
            (932, b"\x90\xbb\x95\x69", "製品"),
            (949, b"\xbc\xb3\xc4\xa1", "설치"),
            (1251, b"\xd2\xe5\xf1\xf2", "Тест"),
            (0, b"Neutral", "Neutral"),
            (0, b"\xe9", "unreadable (code page 0)"),
            (936, b"\xb0", "unreadable (code page 936)"),
            (65535, b"\xff", "unreadable (code page 65535)"),
        ] {
            let data = package(Version::V3, PACKAGE, "File", bytes, &summary());
            let mut db = CompoundFile::open(Cursor::new(data)).unwrap();
            db.open_stream(table("_StringPool"))
                .unwrap()
                .write_all(&page.to_le_bytes())
                .unwrap();
            let text = report("codepage.msi", &db.into_inner().into_inner(), &["info"]);
            let product = format!("Product      : {expected}");
            assert!(text.lines().any(|line| line == product), "{page}: {text}");
            assert!(text.contains(ID) && text.contains("x64;1033"));
        }
    }

    fn number(data: &[u8], at: usize) -> usize {
        u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize
    }

    #[test]
    fn adjacent_red_nodes_do_not_relax_chain_or_directory_checks() {
        let mut data = package(Version::V3, PACKAGE, "File", b"Red", &[]);
        let root = (1 + number(&data, 48)) * 512;
        let fat = (1 + number(&data, 76)) * 512;
        let mut dir = number(&data, 48);
        // Colour all stream siblings red, including their parent in the tree.
        while dir != 0xffff_fffe {
            let start = (dir + 1) * 512;
            for entry in data[start..start + 512].as_chunks_mut::<128>().0 {
                if entry[66] == 2 {
                    entry[67] = 0;
                }
            }
            dir = number(&data, fat + 4 * dir);
        }
        assert!(CompoundFile::open_strict(Cursor::new(&data)).is_err());
        let text = report("red.msi", &data, &["info", "--verify-signature"]);
        assert!(
            text.contains(ID) && text.contains("MSI signature: not found"),
            "{text}"
        );

        let first = number(&data, 48);
        for (at, value) in [(64, 0), (fat + first * 4, first), (root + 76, 0)] {
            let mut broken = data.clone();
            broken[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
            assert!(!report("loop.msi", &broken, &["info"]).contains("Windows Installer"));
        }
    }

    #[test]
    fn only_one_unused_end_marker_may_follow_the_mini_stream() {
        let mut data = package(Version::V4, PACKAGE, "File", b"Padding", &[]);
        let root = (1 + number(&data, 48)) * 4096;
        let mini = (1 + number(&data, 60)) * 4096;
        let count = number(&data, root + 120) / 64;
        let tail = mini + 4 * count;
        assert_eq!(number(&data, tail), u32::MAX as usize);
        data[tail] = 0xfe;
        assert!(CompoundFile::open_strict(Cursor::new(&data)).is_err());
        let text = report("padding.msi", &data, &["info"]);
        assert!(text.contains(ID) && text.contains("Padding"), "{text}");

        for (at, value) in [(tail + 4, 0xffff_fffe), (tail, 0), (mini, count as u32)] {
            let mut broken = data.clone();
            broken[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(!report("tail.msi", &broken, &["info"]).contains("Windows Installer"));
        }
    }

    #[test]
    fn long_references_utf8_and_invalid_summary_keep_the_product() {
        let mut broken = summary();
        broken[44..48].fill(0xff);
        let data = package(Version::V4, PACKAGE, "File", "安装包".as_bytes(), &broken);
        let text = report("utf8.msi", &data, &["info", "--verify-signature"]);
        assert!(text.contains("安装包") && text.contains(ID), "{text}");
        assert!(!text.contains("Template") && !text.contains("Catalog signature"));
        assert!(text.contains("MSI signature: not found (no embedded MSI signature stream)"));
    }

    #[test]
    fn signature_streams_alone_never_establish_trust() {
        let data = package(Version::V3, PACKAGE, "File", b"Example", &summary());
        for (stream, payload) in [
            ("\u{5}DigitalSignature", b"not a signature".as_slice()),
            ("\u{5}DigitalSignature", &[]),
            ("\u{5}MsiDigitalSignatureEx", &[1; 32]),
        ] {
            let mut db = CompoundFile::open(Cursor::new(data.clone())).unwrap();
            db.create_stream(stream)
                .unwrap()
                .write_all(payload)
                .unwrap();
            let bytes = db.into_inner().into_inner();
            let plain = report("plain.msi", &bytes, &["info"]);
            assert!(!plain.contains("MSI signature"));
            let text = report("test.bin", &bytes, &["info", "--verify-signature"]);
            assert!(text.contains(ID) && text.contains("x64;1033"), "{text}");
            assert!(!text.contains("Catalog signature") && !text.contains("Embedded signature"));
            let status = text
                .lines()
                .find_map(|line| line.strip_prefix("MSI signature: "))
                .unwrap();
            if payload.is_empty() || stream.ends_with("Ex") {
                assert_eq!(status, "not checked (invalid MSI signature stream)");
            } else {
                #[cfg(windows)]
                assert!(
                    status.starts_with("failed (") || status.starts_with("not verified ("),
                    "{text}"
                );
                #[cfg(not(windows))]
                assert_eq!(status, "not checked (requires Windows)");
            }
        }
    }

    #[test]
    fn a_package_can_retain_the_signature_table_of_a_merged_module() {
        let data = package(Version::V3, PACKAGE, "ModuleSignature", b"Merged", &[]);
        let mut db = CompoundFile::open(Cursor::new(data)).unwrap();
        // Add Feature alongside Property and ModuleSignature.
        db.create_stream(table("_Tables"))
            .unwrap()
            .write_all(&[1, 0, 8, 0, 9, 0])
            .unwrap();
        let text = report(
            "merged.msi",
            &db.into_inner().into_inner(),
            &["info", "--verify-signature"],
        );
        assert!(text.contains(ID) && text.contains("Merged"), "{text}");
        assert!(text.contains("MSI signature: not found"));
    }

    #[test]
    fn other_compound_documents_and_merge_modules_do_not_match() {
        for (clsid, extra) in [
            ("000C1086-0000-0000-C000-000000000046", "File"),
            ("00000000-0000-0000-0000-000000000000", "File"),
            (PACKAGE, "ModuleSignature"),
            (PACKAGE, "TargetImages"),
        ] {
            let data = package(Version::V3, clsid, extra, b"Sample", &[]);
            let text = report("other.msi", &data, &["info"]);
            assert!(!text.contains("Windows Installer") && !text.contains(ID));
        }
    }

    #[test]
    fn invalid_string_references_and_truncated_tables_do_not_leak_partial_metadata() {
        let data = package(Version::V3, PACKAGE, "File", b"Example", &summary());
        for (key, bytes) in [
            ("_StringPool", &[0, 0, 0, 0, 0, 0, 1, 0][..]),
            ("_StringData", b"missing".as_slice()),
            ("_Tables", &[1, 0, 2]),
            ("Property", &[2, 0, 3, 0, 5, 0, 99, 0]),
            ("Property", &[2, 0, 3, 0, 3, 0, 5, 0, 6, 0, 7, 0]),
        ] {
            let mut db = CompoundFile::open(Cursor::new(data.clone())).unwrap();
            db.create_stream(table(key))
                .unwrap()
                .write_all(bytes)
                .unwrap();
            let broken = db.into_inner().into_inner();
            let text = report("broken.msi", &broken, &["info"]);
            assert_eq!(text.trim_end().lines().count(), 6, "{key}: {text}");
        }
    }

    #[test]
    fn metadata_budgets_bound_output_and_reject_oversized_allocation_tables() {
        let mut data = package(Version::V3, PACKAGE, "File", &[b'x'; 1025], &[]);
        let text = report("limited.msi", &data, &["info"]);
        assert!(text.contains("inspection limit reached") && text.contains(ID));
        assert!(!text.contains("xxxxxxxx"));
        data[64..68].fill(0xff);
        assert!(!report("oversize.msi", &data, &["info"]).contains("Windows Installer"));
    }
}
