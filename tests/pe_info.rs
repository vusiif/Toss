//! Exercise the CLI with synthetic PE headers and data only, on every host.

use std::{fs, mem::DropGuard, path::Path, process::Command};

const X86: u16 = 0x014c;
const OPTIONAL: usize = 0x80 + 4 + 20; // PE signature and COFF header

fn put16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

// One initialized, read-only section at RVA 0x1000, file offset 0x200.
// No entry point, code, compiler, Windows SDK or installed binaries required.
fn image(machine: u16, dll: bool, subsystem: u16) -> Vec<u8> {
    let pe32 = machine == X86;
    let optional_size = if pe32 { 224 } else { 240 };
    let mut data = vec![0; 0x400];
    data[..2].copy_from_slice(b"MZ");
    put32(&mut data, 0x3c, 0x80);
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    put16(&mut data, 0x84, machine);
    put16(&mut data, 0x86, 1);
    put16(&mut data, 0x94, optional_size);
    let flags = 0x0002 | if dll { 0x2000 } else { 0 } | if pe32 { 0x0100 } else { 0x0020 };
    put16(&mut data, 0x96, flags);

    let section = OPTIONAL + usize::from(optional_size);
    let header = &mut data[OPTIONAL..section];
    put16(header, 0, if pe32 { 0x10b } else { 0x20b });
    put32(header, 8, 0x200); // SizeOfInitializedData
    put32(header, if pe32 { 28 } else { 24 }, 0x400000); // ImageBase
    put32(header, 32, 0x1000); // SectionAlignment
    put32(header, 36, 0x200); // FileAlignment
    put16(header, 40, 6);
    put16(header, 48, 6);
    put32(header, 56, 0x2000); // SizeOfImage
    put32(header, 60, 0x200); // SizeOfHeaders
    put16(header, 68, subsystem);
    put32(header, if pe32 { 92 } else { 108 }, 16);

    let section = &mut data[section..];
    section[..6].copy_from_slice(b".rdata");
    put32(section, 8, 0x200);
    put32(section, 12, 0x1000);
    put32(section, 16, 0x200);
    put32(section, 20, 0x200);
    put32(section, 36, 0x4000_0040);
    data[0x3ff] = 1;
    data
}

fn field<'a>(report: &'a str, label: &str) -> &'a str {
    report
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(key, value)| (key.trim() == label).then(|| value.trim()))
        .unwrap_or_else(|| panic!("missing {label} in {report}"))
}

fn report(name: &str, data: &[u8], verb: Option<&str>) -> String {
    report_with_args(name, data, verb.as_slice())
}

fn report_with_args(name: &str, data: &[u8], args: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("toss-pe-{}-{name}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let _cleanup = DropGuard::new(&dir, |path| {
        let _ = fs::remove_dir_all(path);
    });
    let path = dir.join(name);
    fs::write(&path, data).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_toss"))
        .current_dir(&dir)
        .args(args)
        .arg(name)
        .output()
        .unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
    assert!(output.stderr.is_empty(), "{name}: {output:?}");
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let text = String::from_utf8(output.stdout).unwrap();
    let extension = Path::new(name).extension().unwrap().to_str().unwrap();
    assert_eq!(field(&text, "Filename"), name);
    assert_eq!(field(&text, "Path"), name);
    assert_eq!(field(&text, "Extension"), extension);
    assert!(field(&text, "Size").starts_with(&format!("{} bytes", data.len())));
    assert!(!field(&text, "Modified time").is_empty());
    text
}

fn assert_basic_only(text: &str) {
    assert_eq!(field(text, "Detected type"), "unknown");
    assert_eq!(text.trim_end().lines().count(), 6, "{text}");
}

#[test]
fn automatic_mode_keeps_the_basic_report_for_pe_files() {
    assert_basic_only(&report("auto.exe", &image(X86, false, 3), None));
}

#[test]
fn an_exe_extension_and_mz_alone_do_not_identify_a_pe_image() {
    assert_basic_only(&report("short.exe", b"MZ", Some("info")));
}

#[cfg(not(feature = "inspect"))]
#[test]
fn info_without_inspect_keeps_the_basic_report_for_pe_files() {
    assert_basic_only(&report("minimal.exe", &image(X86, false, 3), Some("info")));
}

#[cfg(feature = "inspect")]
mod inspect {
    use super::*;

    const X64: u16 = 0x8664;
    const ARM64: u16 = 0xaa64;
    const VERIFY: &[&str] = &["info", "--verify-signature"];

    fn assert_no_catalog(text: &str) {
        let catalog = field(text, "Catalog signature");
        #[cfg(windows)]
        assert_eq!(catalog, "not found (no matching local catalog)", "{text}");
        #[cfg(not(windows))]
        assert_eq!(catalog, "not checked (requires Windows)", "{text}");
    }

    #[test]
    fn verification_distinguishes_missing_and_unreadable_tables() {
        let mut data = image(X64, false, 3);
        let text = report_with_args("no-table.exe", &data, VERIFY);
        assert_eq!(
            field(&text, "Embedded signature"),
            "not found (no embedded certificate table)"
        );
        assert_no_catalog(&text);

        directory(&mut data, 4, 0x400, 16);
        let text = report_with_args("bad-table.exe", &data, VERIFY);
        assert_eq!(field(&text, "Certificate table"), "invalid");
        assert_eq!(
            field(&text, "Embedded signature"),
            "not checked (unreadable certificate table)"
        );
        let catalog = field(&text, "Catalog signature");
        assert!(
            catalog.starts_with("not checked (") || catalog.starts_with("not found ("),
            "{text}"
        );

        let text = report_with_args("unrecognized.exe", b"MZ", VERIFY);
        assert_eq!(
            field(&text, "Embedded signature"),
            "not checked (no readable PE image)"
        );
        assert_eq!(
            field(&text, "Catalog signature"),
            "not checked (no readable PE image)"
        );
    }

    #[test]
    fn info_identifies_pe_by_content_and_keeps_the_actual_extension() {
        for (name, machine, dll, subsystem, format, arch, kind, ui) in [
            (
                "console.exe",
                X86,
                false,
                3,
                "PE32",
                "x86",
                "EXE",
                "Windows console",
            ),
            (
                "library.DLL",
                X64,
                true,
                2,
                "PE32+",
                "x86-64",
                "DLL",
                "Windows GUI",
            ),
            (
                "renamed.bin",
                ARM64,
                false,
                2,
                "PE32+",
                "ARM64",
                "EXE",
                "Windows GUI",
            ),
        ] {
            let text = report(name, &image(machine, dll, subsystem), Some("info"));
            assert_eq!(field(&text, "Detected type"), "Windows PE");
            assert_eq!(field(&text, "PE format"), format);
            assert_eq!(field(&text, "Machine"), arch);
            assert_eq!(field(&text, "Image kind"), kind);
            assert_eq!(field(&text, "Subsystem"), ui);
            assert_eq!(field(&text, "Certificate table"), "not found");
            assert_eq!(field(&text, "File version"), "not found");
            assert_eq!(field(&text, "Delay imports"), "none");
        }
    }

    fn directory(data: &mut [u8], index: usize, address: u32, size: u32) {
        let prefix = match &data[OPTIONAL..OPTIONAL + 2] {
            [0x0b, 1] => 96,
            [0x0b, 2] => 112,
            _ => panic!("unexpected PE magic"),
        };
        let offset = OPTIONAL + prefix + index * 8;
        put32(data, offset, address);
        put32(data, offset + 4, size);
    }

    #[test]
    fn delay_imports_use_rvas_or_legacy_pe32_addresses_and_keep_table_order() {
        for (machine, attributes, base) in [(X64, 1, 0), (X86, 1, 0), (X86, 0, 0x400000)] {
            let mut data = image(machine, false, 3);
            directory(&mut data, 13, 0x1000, 96);
            for (offset, rva) in [(0x200, 0x1080), (0x220, 0x1090)] {
                put32(&mut data, offset, attributes);
                put32(&mut data, offset + 4, base + rva);
            }
            data[0x280..0x287].copy_from_slice(b"z\n.dll\0");
            data[0x290..0x296].copy_from_slice(b"a.dll\0");
            directory(&mut data, 1, 0x3000, 40);
            let text = report("delay.exe", &data, Some("info"));
            assert_eq!(field(&text, "Delay imports"), r"z\n.dll, a.dll");
            assert_eq!(field(&text, "Imports"), "invalid");
        }
    }

    #[test]
    fn bad_delay_imports_leave_ordinary_imports_intact() {
        for (machine, attributes, name, size) in [
            (X64, 1, 0x1080, 63),           // truncated terminator
            (X64, 1, 0x11ff, 64),           // unterminated name at section end
            (X64, 1, 0x3000, 64),           // unmapped RVA
            (X64, 0x8000_0000, 0x1080, 64), // reserved bit
            (X64, 0, 0x401080, 64),         // legacy VA on PE32+
            (X86, 0, 0x1080, 64),           // VA below image base
        ] {
            let mut data = image(machine, false, 3);
            directory(&mut data, 13, 0x1000, size);
            put32(&mut data, 0x200, attributes);
            put32(&mut data, 0x204, name);
            directory(&mut data, 1, 0x1040, 40);
            put32(&mut data, 0x24c, 0x1080);
            put32(&mut data, 0x250, 0x1090);
            data[0x280..0x286].copy_from_slice(b"a.dll\0");
            let text = report("bad-delay.exe", &data, Some("info"));
            assert_eq!(field(&text, "Imports"), "a.dll");
            assert_eq!(field(&text, "Delay imports"), "invalid");
        }
    }

    #[test]
    fn both_import_tables_fit_at_the_limit_and_reject_an_extra_descriptor() {
        let mut data = image(X64, false, 3);
        data.resize(0x2200, 0);
        put32(&mut data, OPTIONAL + 56, 0x3000);
        let section = OPTIONAL + 240;
        put32(&mut data, section + 8, 0x2000);
        put32(&mut data, section + 16, 0x2000);
        directory(&mut data, 1, 0x1000, 130 * 20);
        directory(&mut data, 13, 0x1c00, 130 * 32);
        data[0x200..].fill(0);
        data[0xd00..0xd06].copy_from_slice(b"a.dll\0");
        for i in 0..129 {
            put32(&mut data, 0x200 + i * 20 + 12, 0x1b00);
            put32(&mut data, 0xe00 + i * 32, 1);
            put32(&mut data, 0xe00 + i * 32 + 4, 0x1b00);
            if i >= 127 {
                let text = report("many.exe", &data, Some("info"));
                for label in ["Imports", "Delay imports"] {
                    if i == 127 {
                        assert_eq!(field(&text, label), ["a.dll"; 128].join(", "));
                    } else {
                        assert_eq!(field(&text, label), "inspection limit reached");
                    }
                }
            }
        }
    }

    #[test]
    fn version_follows_resource_offsets_and_skips_a_broken_language() {
        let mut data = image(X64, true, 2);
        directory(&mut data, 2, 0x1000, 0x100);
        // Each child offset is relative to the resource directory, except
        // for the final data RVA. The first language has an invalid leaf.
        for (base, id, child) in [
            (0x200, 16, 0x8000_0018),
            (0x218, 1, 0x8000_0030),
            (0x230, 0x409, 0xff),
        ] {
            put16(&mut data, base + 14, 1);
            put32(&mut data, base + 16, id);
            put32(&mut data, base + 20, child);
        }
        put16(&mut data, 0x230 + 14, 2);
        put32(&mut data, 0x248, 0x804);
        put32(&mut data, 0x24c, 0x50);
        put32(&mut data, 0x250, 0x1080);
        put32(&mut data, 0x254, 92);
        let blob = &mut data[0x280..];
        put16(blob, 0, 92);
        put16(blob, 2, 52);
        for (i, unit) in "VS_VERSION_INFO".encode_utf16().enumerate() {
            put16(blob, 6 + i * 2, unit);
        }
        put32(blob, 40, 0xfeef_04bd);
        put32(blob, 48, 0x0001_0002);
        put32(blob, 52, 0x0003_0004);
        let text = report("version.dll", &data, Some("info"));
        assert_eq!(field(&text, "File version"), "1.2.3.4");

        put32(&mut data, 0x254, 65536);
        let text = report("oversize.dll", &data, Some("info"));
        assert_eq!(field(&text, "File version"), "inspection limit reached");
        assert_eq!(field(&text, "Imports"), "none");
    }

    #[test]
    fn truncated_sections_are_not_reported_as_pe_images() {
        let mut data = image(X64, false, 3);
        data.pop();
        assert_basic_only(&report("truncated.exe", &data, Some("info")));
    }

    #[test]
    fn imports_stay_on_one_line_and_a_certificate_directory_is_not_verification() {
        let mut data = image(X64, false, 3);
        directory(&mut data, 1, 0x1000, 40); // descriptor and null terminator
        put32(&mut data, 0x200 + 12, 0x1040); // Name RVA
        put32(&mut data, 0x200 + 16, 0x1080); // FirstThunk RVA
        let name = b"test\x1b[31m\nmodule.dll\0";
        data[0x240..0x240 + name.len()].copy_from_slice(name);

        // Security uses an aligned file offset outside the section, not an RVA.
        // The payload is deliberately inert and contains no real signature.
        directory(&mut data, 4, 0x400, 16);
        data.resize(0x410, 0);
        put32(&mut data, 0x400, 16);
        put16(&mut data, 0x404, 0x0200);
        put16(&mut data, 0x406, 2);
        let text = report("embedded.exe", &data, Some("info"));
        let imports = field(&text, "Imports");
        assert!(
            imports.contains("test") && imports.contains("module.dll"),
            "{text}"
        );
        assert!(!text.contains('\x1b'), "{text:?}");
        assert_eq!(field(&text, "Certificate table"), "present (not verified)");
        assert!(!text.contains("Embedded signature"));
        assert!(!text.contains("Catalog signature"));

        let text = report_with_args("fake-cert.exe", &data, VERIFY);
        assert_eq!(field(&text, "Certificate table"), "present");
        let status = field(&text, "Embedded signature");
        #[cfg(windows)]
        assert!(
            status.starts_with("not verified") || status.starts_with("failed"),
            "{text}"
        );
        #[cfg(not(windows))]
        assert_eq!(status, "not checked (requires Windows)");
        assert_no_catalog(&text);
    }

    #[test]
    fn invalid_directories_do_not_suppress_the_pe_header() {
        let mut data = image(X64, true, 2);
        directory(&mut data, 1, 0x3000, 40); // unmapped import RVA
        directory(&mut data, 2, 0x3000, 16); // unmapped resource RVA
        directory(&mut data, 4, 0x400, 16); // past end of file
        let text = report("invalid.dll", &data, Some("info"));
        assert_eq!(field(&text, "Detected type"), "Windows PE");
        assert_eq!(field(&text, "PE format"), "PE32+");
        assert_eq!(field(&text, "Machine"), "x86-64");
        assert_eq!(field(&text, "Image kind"), "DLL");
        assert_eq!(field(&text, "Subsystem"), "Windows GUI");
        assert_eq!(field(&text, "File version"), "invalid");
        assert_eq!(field(&text, "Imports"), "invalid");
        assert_eq!(field(&text, "Certificate table"), "invalid");
    }

    #[test]
    fn pe_info_json_includes_structured_pe_details() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.dll");
        fs::write(&path, image(X64, true, 2)).unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_toss"))
            .args(["info", "--json", "--verify-signature"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["detected_type"], "Windows PE");
        assert_eq!(value["details"]["pe_format"], "PE32+");
        assert_eq!(value["details"]["image_kind"], "DLL");
        assert_eq!(value["details"]["machine"], "x86-64");
        assert_eq!(value["details"]["subsystem"], "Windows GUI");
        assert!(value["details"]["embedded_signature"].as_str().is_some());
        assert!(value["details"]["catalog_signature"].as_str().is_some());
    }
}
