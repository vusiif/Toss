//! Word (.docx) document viewing, inspection, and dispatch integration tests (§4.C, §5).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(feature = "word")]
#[path = "support/encrypted.rs"]
mod encrypted;

/// A scratch directory that cleans itself up.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("toss-word-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Calculate CRC32 checksum for ZIP entries.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB88320 & (!((crc & 1).wrapping_sub(1))));
        }
    }
    !crc
}

/// Write a minimal uncompressed (STORE) ZIP archive to `path`.
fn create_test_docx(path: &Path, body_xml: &str) {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
    <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
    <Default Extension="xml" ContentType="application/xml"/>
    <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
    <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
    <w:body>
        {body_xml}
    </w:body>
</w:document>"#
    );

    let entries: [(&str, &[u8]); 3] = [
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("word/document.xml", document_xml.as_bytes()),
    ];

    let mut file = std::fs::File::create(path).expect("create docx file");
    let mut cd_records = Vec::new();
    let mut offset = 0u32;

    for (name, content) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(content);
        let size = content.len() as u32;

        // Local header: 30 bytes + name_len
        file.write_all(&0x04034b50u32.to_le_bytes()).unwrap();
        file.write_all(&20u16.to_le_bytes()).unwrap();
        file.write_all(&0u16.to_le_bytes()).unwrap();
        file.write_all(&0u16.to_le_bytes()).unwrap(); // 0 = store
        file.write_all(&0u16.to_le_bytes()).unwrap();
        file.write_all(&0u16.to_le_bytes()).unwrap();
        file.write_all(&crc.to_le_bytes()).unwrap();
        file.write_all(&size.to_le_bytes()).unwrap();
        file.write_all(&size.to_le_bytes()).unwrap();
        file.write_all(&(name_bytes.len() as u16).to_le_bytes())
            .unwrap();
        file.write_all(&0u16.to_le_bytes()).unwrap();
        file.write_all(name_bytes).unwrap();
        file.write_all(content).unwrap();

        // Central directory header: 46 bytes + name_len
        let mut cd = Vec::new();
        cd.extend_from_slice(&0x02014b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);

        cd_records.push(cd);
        offset += 30 + name_bytes.len() as u32 + size;
    }

    let cd_offset = offset;
    let mut cd_size = 0u32;
    for cd in &cd_records {
        file.write_all(cd).unwrap();
        cd_size += cd.len() as u32;
    }

    // End of central directory record: 22 bytes
    file.write_all(&0x06054b50u32.to_le_bytes()).unwrap();
    file.write_all(&0u16.to_le_bytes()).unwrap();
    file.write_all(&0u16.to_le_bytes()).unwrap();
    file.write_all(&(cd_records.len() as u16).to_le_bytes())
        .unwrap();
    file.write_all(&(cd_records.len() as u16).to_le_bytes())
        .unwrap();
    file.write_all(&cd_size.to_le_bytes()).unwrap();
    file.write_all(&cd_offset.to_le_bytes()).unwrap();
    file.write_all(&0u16.to_le_bytes()).unwrap();
    file.flush().unwrap();
}

/// Run the toss binary with given arguments.
fn toss(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_toss"))
        .args(args)
        .output()
        .expect("toss binary runs")
}

#[test]
fn info_inspects_docx_without_launching_viewer_or_extracting() {
    let scratch = Scratch::new("info");
    let doc_path = scratch.path().join("sample.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Sample paragraph for info</w:t></w:r></w:p>"#,
    );

    let output = toss(&["info".as_ref(), doc_path.as_os_str()]);
    assert!(
        output.status.success(),
        "info must exit with code 0: {:?}",
        output
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Detected type: document"),
        "expected document detection in info output: {}",
        stdout
    );
    assert!(
        output.stderr.is_empty(),
        "stderr should be empty on success"
    );

    // Must not extract anything to the directory
    let extracted_dir = scratch.path().join("sample");
    assert!(
        !extracted_dir.exists(),
        "toss info must never extract files to disk"
    );
}

#[test]
fn info_inspects_uppercase_docx() {
    let scratch = Scratch::new("info_uppercase");
    let doc_path = scratch.path().join("TEST.DOCX");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Uppercase extension test</w:t></w:r></w:p>"#,
    );

    let output = toss(&["info".as_ref(), doc_path.as_os_str()]);
    assert!(output.status.success(), "info must exit 0: {:?}", output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Detected type: document"),
        "expected document detection for .DOCX: {}",
        stdout
    );
}

#[cfg(feature = "word")]
#[test]
fn encrypted_word_files_are_unsupported_and_skipped_in_a_batch() {
    let scratch = Scratch::new("encrypted");
    let plain = scratch.path().join("plain.docx");
    create_test_docx(&plain, "<w:p><w:r><w:t>SECRET</w:t></w:r></w:p>");
    let mut members = std::fs::read(&plain).unwrap();
    encrypted::mark_zip_members(&mut members);
    for (name, bytes) in [
        ("office.docx", encrypted::office_package()),
        ("office.doc", encrypted::office_package()),
        ("members.docx", members),
    ] {
        let path = scratch.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let out = toss(&[path.as_os_str()]);
        assert_eq!(out.status.code(), Some(3), "{name}: {out:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("cannot open protected file"));

        let out = toss(&[path.as_os_str(), plain.as_os_str()]);
        assert_eq!(out.status.code(), Some(3), "{name}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("1 succeeded, 0 failed, 1 skipped"),
            "{name}: {out:?}"
        );
    }
}

#[test]
fn word_missing_file_reports_exit_code_4() {
    let scratch = Scratch::new("missing");
    let missing_path = scratch.path().join("no_such_file_here.docx");

    let output = toss(&[missing_path.as_os_str()]);
    assert_eq!(
        output.status.code(),
        Some(4),
        "missing input must exit with code 4 (NotFound): {:?}",
        output
    );
}

#[test]
#[cfg(feature = "word")]
fn word_corrupt_file_reports_exit_code_6() {
    let scratch = Scratch::new("corrupt");
    let corrupt_path = scratch.path().join("corrupt.docx");
    // Write invalid data to a .docx file
    std::fs::write(
        &corrupt_path,
        b"PK\x03\x04not a valid zip package content at all",
    )
    .unwrap();

    let output = toss(&[corrupt_path.as_os_str()]);
    assert_eq!(
        output.status.code(),
        Some(6),
        "corrupt docx must exit with code 6 (CorruptInput): {:?}",
        output
    );
}

#[test]
#[cfg(all(unix, feature = "word"))]
fn word_unreadable_file_reports_exit_code_5() {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid is a POSIX libc function with no preconditions and no side effects.
    let is_root = unsafe { geteuid() } == 0;
    if is_root {
        eprintln!(
            "SKIPPING word_unreadable_file_reports_exit_code_5: running as root bypasses mode 000"
        );
        return;
    }

    let scratch = Scratch::new("unreadable");
    let doc_path = scratch.path().join("unreadable.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Secret Content</w:t></w:r></w:p>"#,
    );

    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&doc_path, std::fs::Permissions::from_mode(0o000)).unwrap();

    // 1. Automatic mode
    let output_auto = toss(&[doc_path.as_os_str()]);
    assert_eq!(
        output_auto.status.code(),
        Some(5),
        "unreadable docx in automatic mode must exit with code 5 (PermissionDenied): {:?}",
        output_auto
    );

    // 2. Explicit view verb
    let output_view = toss(&["view".as_ref(), doc_path.as_os_str()]);
    assert_eq!(
        output_view.status.code(),
        Some(5),
        "unreadable docx in explicit view mode must exit with code 5 (PermissionDenied): {:?}",
        output_view
    );

    // Restore permissions so scratch cleanup succeeds
    let _ = std::fs::set_permissions(&doc_path, std::fs::Permissions::from_mode(0o644));
}

#[test]
#[cfg(all(unix, feature = "word"))]
fn test_validate_docx_file_preserves_package_error_type() {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid is a POSIX libc function with no preconditions and no side effects.
    let is_root = unsafe { geteuid() } == 0;
    if is_root {
        eprintln!(
            "SKIPPING test_validate_docx_file_preserves_package_error_type: running as root bypasses mode 000"
        );
        return;
    }

    let scratch = Scratch::new("typed_err");
    let doc_path = scratch.path().join("typed_unreadable.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Typed Error Content</w:t></w:r></w:p>"#,
    );

    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&doc_path, std::fs::Permissions::from_mode(0o000)).unwrap();

    let err = doxx::document::load_document(&doc_path, doxx::document::ImageOptions::default())
        .expect_err("load_document on mode 000 file must fail");

    // Precise regression assertion: PackageError must be discoverable via downcast
    let pkg_err = err.downcast_ref::<doxx::document::PackageError>().expect(
        "error must be discoverable as doxx::document::PackageError before top-level mapping",
    );

    match pkg_err {
        doxx::document::PackageError::IoError(io_err) => {
            assert_eq!(
                io_err.kind(),
                std::io::ErrorKind::PermissionDenied,
                "PackageError must contain std::io::ErrorKind::PermissionDenied"
            );
        }
        other => panic!("expected PackageError::IoError, got: {:?}", other),
    }

    let _ = std::fs::set_permissions(&doc_path, std::fs::Permissions::from_mode(0o644));
}

#[test]
#[cfg(all(feature = "word", feature = "content-detection"))]
fn content_detection_routes_word_files_with_conflicting_extensions() {
    let scratch = Scratch::new("content-detection");
    let docx = scratch.path().join("renamed.zip");
    create_test_docx(&docx, "<w:p><w:r><w:t>Detected DOCX</w:t></w:r></w:p>");
    let doc = scratch.path().join("legacy.docx");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/word-legacy/nested_tables.doc"),
        &doc,
    )
    .unwrap();
    let modern = toss(&[docx.as_os_str()]);
    assert!(modern.status.success(), "{modern:?}");
    assert!(String::from_utf8_lossy(&modern.stdout).contains("Detected DOCX"));
    assert!(!scratch.path().join("renamed").exists());
    let legacy = toss(&[doc.as_os_str()]);
    assert!(legacy.status.success(), "{legacy:?}");
    assert!(!legacy.stdout.is_empty());
}

#[test]
#[cfg(feature = "word")]
fn word_auto_mode_and_view_verb_redirected_stdout() {
    let scratch = Scratch::new("view");
    let doc_path = scratch.path().join("document.docx");
    create_test_docx(
        &doc_path,
        r#"
        <w:p><w:r><w:t>Welcome to Toss Word Viewer!</w:t></w:r></w:p>
        <w:p><w:r><w:t>Section 1: Architecture &amp; Design</w:t></w:r></w:p>
        "#,
    );

    // 1. Automatic mode: `toss document.docx`
    let output_auto = toss(&[doc_path.as_os_str()]);
    assert!(
        output_auto.status.success(),
        "auto mode must exit 0 on redirected stdout: {:?}",
        output_auto
    );
    let stdout_auto = String::from_utf8_lossy(&output_auto.stdout);
    assert!(
        stdout_auto.contains("Welcome to Toss Word Viewer!"),
        "stdout must contain paragraph text: {}",
        stdout_auto
    );
    assert!(
        stdout_auto.contains("Section 1: Architecture & Design"),
        "stdout must contain section text: {}",
        stdout_auto
    );
    // Must contain no ANSI escape sequences
    assert!(
        !stdout_auto.contains("\x1b["),
        "stdout must not contain ANSI escape codes when redirected"
    );

    // 2. Explicit view verb: `toss view document.docx`
    let output_view = toss(&["view".as_ref(), doc_path.as_os_str()]);
    assert!(
        output_view.status.success(),
        "view verb must exit 0 on redirected stdout: {:?}",
        output_view
    );
    let stdout_view = String::from_utf8_lossy(&output_view.stdout);
    assert!(
        stdout_view.contains("Welcome to Toss Word Viewer!"),
        "stdout must contain paragraph text: {}",
        stdout_view
    );
    assert!(
        !stdout_view.contains("\x1b["),
        "stdout must not contain ANSI escape codes when redirected"
    );
}

#[test]
#[cfg(all(feature = "word", feature = "archive"))]
fn word_explicit_extract_verb_extracts_archive() {
    let scratch = Scratch::new("extract");
    let doc_path = scratch.path().join("archive_test.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Content inside zip</w:t></w:r></w:p>"#,
    );

    let output = toss(&["extract".as_ref(), doc_path.as_os_str()]);
    assert!(
        output.status.success(),
        "toss extract archive_test.docx must succeed: {:?}",
        output
    );

    // Extraction should produce `archive_test/` directory with members
    let extracted_dir = scratch.path().join("archive_test");
    assert!(
        extracted_dir.is_dir(),
        "explicit extract must create output directory: {:?}",
        extracted_dir
    );
    assert!(
        extracted_dir.join("[Content_Types].xml").exists(),
        "extracted directory must contain members"
    );
    assert!(
        extracted_dir.join("word/document.xml").exists(),
        "extracted directory must contain word/document.xml"
    );
}

#[test]
#[cfg(not(feature = "word"))]
fn word_disabled_reports_unsupported_and_never_auto_extracts() {
    let scratch = Scratch::new("disabled");
    let doc_path = scratch.path().join("unsupported.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Content that should not be extracted</w:t></w:r></w:p>"#,
    );

    let output = toss(&[doc_path.as_os_str()]);
    assert_eq!(
        output.status.code(),
        Some(3),
        "without word feature, toss docx must exit 3 (UnsupportedFormat): {:?}",
        output
    );

    // Must NEVER automatically extract
    let extracted_dir = scratch.path().join("unsupported");
    assert!(
        !extracted_dir.exists(),
        "unsupported docx must NEVER be automatically extracted into a directory"
    );
}

#[test]
#[cfg(feature = "word")]
fn word_spaces_and_unicode_in_path() {
    let scratch = Scratch::new("unicode_path");
    let doc_path = scratch.path().join("文档 项目 2026.docx");
    create_test_docx(
        &doc_path,
        r#"<w:p><w:r><w:t>Unicode path test passed successfully.</w:t></w:r></w:p>"#,
    );

    let output = toss(&[doc_path.as_os_str()]);
    assert!(
        output.status.success(),
        "must handle unicode path: {:?}",
        output
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Unicode path test passed successfully."),
        "expected text in stdout: {}",
        stdout
    );
}

#[test]
#[cfg(feature = "word")]
fn word_sequential_documents_processed_in_order() {
    let scratch = Scratch::new("sequential");
    let doc_a = scratch.path().join("first.docx");
    let doc_b = scratch.path().join("second.docx");

    create_test_docx(
        &doc_a,
        r#"<w:p><w:r><w:t>First Document Content</w:t></w:r></w:p>"#,
    );
    create_test_docx(
        &doc_b,
        r#"<w:p><w:r><w:t>Second Document Content</w:t></w:r></w:p>"#,
    );

    let output = toss(&[doc_a.as_os_str(), doc_b.as_os_str()]);
    assert!(
        output.status.success(),
        "sequential docs must succeed: {:?}",
        output
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("First Document Content"),
        "stdout must contain first doc: {}",
        stdout
    );
    assert!(
        stdout.contains("Second Document Content"),
        "stdout must contain second doc: {}",
        stdout
    );
}

#[cfg(feature = "word")]
#[path = "../third_party/doxx/tests/regression_phase_a.rs"]
mod regression_phase_a;

#[cfg(feature = "word")]
#[path = "../third_party/doxx/tests/regression_phase_b.rs"]
mod regression_phase_b;

#[cfg(feature = "word")]
#[path = "../third_party/doxx/tests/regression_image_budget.rs"]
mod regression_image_budget;

#[cfg(feature = "word")]
#[allow(clippy::duplicate_mod)]
#[path = "../third_party/doxx/tests/fixtures/mod.rs"]
mod media_export_fixtures;

#[cfg(feature = "word")]
#[test]
fn redirected_word_keeps_image_markers_without_writing_temp_images() {
    let scratch = Scratch::new("metadata-only-export");
    let path = scratch.path().join("picture.docx");
    let mut png = Vec::new();
    doxx::image::RgbaImage::new(2, 2)
        .write_to(
            &mut std::io::Cursor::new(&mut png),
            doxx::image::ImageFormat::Png,
        )
        .unwrap();
    let fixture =
        media_export_fixtures::SyntheticDocx::new(media_export_fixtures::PICTURE_PARAGRAPH)
            .with_image("rIdPhoto", "word/media/photo.png", &png);
    std::fs::write(&path, fixture.build_bytes()).unwrap();
    let not_a_directory = scratch.path().join("temp-is-a-file");
    std::fs::write(&not_a_directory, b"not a directory").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_toss"))
        .arg(&path)
        .env("TEMP", &not_a_directory)
        .env("TMP", &not_a_directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("[Image]"));
    assert!(text.contains("After the image is a complete ordinary sentence."));
}

#[cfg(feature = "word")]
#[test]
fn pdf_preview_key_is_scoped_and_preserves_reading_state() {
    use doxx::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use doxx::{App, AppOptions, ViewMode};
    let scratch = Scratch::new("pdf-key-scope");
    let path = scratch.path().join("preview.docx");
    create_test_docx(&path, "<w:p><w:r><w:t>Preview</w:t></w:r></w:p>");
    let doc =
        doxx::document::load_document(&path, doxx::document::ImageOptions::default()).unwrap();
    let mut app = App::new(doc, &AppOptions::default());
    let key = KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE);
    app.handle_key_event(key);
    assert!(!app.pdf_open_requested);
    assert!(
        app.status_message
            .as_deref()
            .unwrap()
            .contains("unavailable in this build")
    );
    app.document.metadata.file_path = "legacy.doc".into();
    app.handle_key_event(key);
    assert!(!app.pdf_open_requested);
    let message = app.status_message.as_deref().unwrap();
    assert!(message.contains("PDF preview is unavailable") && message.contains("word-pdf"));
    app.pdf_available = true;
    app.page_line_offset = 3;
    app.handle_key_event(key);
    assert!(std::mem::take(&mut app.pdf_open_requested));
    assert_eq!(app.page_line_offset, 3);
    assert_eq!(app.scroll_offset, 0);
    app.current_view = ViewMode::Search;
    app.handle_key_event(key);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert!(!app.pdf_open_requested);
    assert_eq!(app.search_query, "p");
    app.current_view = ViewMode::Document;
    app.show_help = true;
    app.handle_key_event(key);
    assert!(!app.pdf_open_requested);
}

#[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
#[test]
fn preview_worker_converts_doc_and_docx_to_pdf() {
    let scratch = Scratch::new("wordf-preview");
    let docx = scratch.path().join("preview.docx");
    create_test_docx(&docx, "<w:p><w:r><w:t>WorDF preview</w:t></w:r></w:p>");
    let doc =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/word-legacy/nested_tables.doc");
    for path in [&doc, &docx] {
        let result = Command::new(env!("CARGO_BIN_EXE_toss"))
            .arg("--internal-docx-pdf")
            .arg(path)
            .env("DOCXIDE_NO_FONT_CACHE", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{path:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stdout.starts_with(b"%PDF-"), "{path:?}");
    }
}

#[cfg(feature = "word")]
#[test]
fn cached_screen_layout_matches_fresh_layout_across_paging_search_and_resize() {
    use doxx::ratatui::{Terminal, backend::TestBackend, layout::Rect};
    use doxx::{App, AppOptions, widgets::LayoutCache};

    let scratch = Scratch::new("layout-cache");
    let path = scratch.path().join("table.docx");
    let mut body = String::from(
        "<w:p><w:r><w:rPr><w:color w:val=\"FF0000\"/></w:rPr><w:t>NEEDLE 中文 🙂 colored paragraph</w:t></w:r></w:p><w:tbl>",
    );
    for row in 0..70 {
        body.push_str(&format!("<w:tr><w:tc><w:p><w:r><w:t>ROW-{row} 中文表格 NEEDLE</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Long cell 🙂 with enough words to wrap at narrow widths {row}</w:t></w:r></w:p></w:tc></w:tr>"));
    }
    body.push_str("</w:tbl><w:p><w:r><w:t>TABLE-END</w:t></w:r></w:p>");
    create_test_docx(&path, &body);
    let document =
        doxx::document::load_document(&path, doxx::document::ImageOptions::default()).unwrap();
    let table_index = document
        .elements
        .iter()
        .position(|element| matches!(element, doxx::DocumentElement::Table { .. }))
        .unwrap();
    let options = AppOptions {
        color: true,
        ..Default::default()
    };
    let mut warm = App::new(document.clone(), &options);
    let mut cold = App::new(document, &options);
    let mut warm_terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut cold_terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    for step in 0..40 {
        for app in [&mut warm, &mut cold] {
            match step {
                1..=10 | 26..=30 => app.turn_page(true),
                11..=20 | 31..=35 => app.turn_page(false),
                21 => {
                    app.scroll_offset = 0;
                    app.page_line_offset = 0;
                    app.search_results = doxx::document::search_document(&app.document, "NEEDLE");
                }
                22 => app.search_results.clear(),
                23 => app.color_enabled = false,
                24 => app.color_enabled = true,
                _ => {}
            }
        }
        if step == 25 || step == 36 {
            let (width, height) = if step == 25 { (47, 17) } else { (100, 30) };
            for terminal in [&mut warm_terminal, &mut cold_terminal] {
                terminal.backend_mut().resize(width, height);
                terminal.resize(Rect::new(0, 0, width, height)).unwrap();
            }
        }
        cold.layout_cache = LayoutCache::new();
        warm_terminal
            .draw(|f| doxx::ui::render_document(f, f.area(), &mut warm))
            .unwrap();
        cold_terminal
            .draw(|f| doxx::ui::render_document(f, f.area(), &mut cold))
            .unwrap();
        assert_eq!(
            warm_terminal.backend().buffer(),
            cold_terminal.backend().buffer(),
            "frame {step}"
        );
        assert_eq!(
            (
                warm.scroll_offset,
                warm.page_line_offset,
                warm.next_page_position
            ),
            (
                cold.scroll_offset,
                cold.page_line_offset,
                cold.next_page_position
            ),
            "position {step}"
        );
        if step == 0 {
            assert!(
                warm.layout_cache
                    .get(table_index, warm.page_size.0)
                    .is_some()
            );
        }
    }
}

#[cfg(feature = "word")]
#[test]
fn layout_cache_bounds_entries_bytes_and_invalidates_style() {
    use doxx::{ratatui::text::Line, widgets::LayoutCache};
    use std::borrow::Cow;

    let mut cache = LayoutCache::new();
    cache.check_layout(80, true);
    cache.get_or_insert_with(0, 80, || vec![Line::from("retained")]);
    assert!(matches!(
        cache.get_or_insert_with(0, 80, || panic!("cache hit must borrow")),
        Cow::Borrowed(_)
    ));
    cache.check_layout(80, false);
    assert!(cache.get(0, 80).is_none());
    for index in 0..300 {
        cache.insert(index, 80, vec![Line::from("small line")]);
    }
    assert!(cache.get(0, 80).is_none());
    assert!(cache.get(299, 80).is_some());
    cache.check_width(40);
    assert!(cache.get(299, 80).is_none());
    let oversized =
        cache.get_or_insert_with(400, 40, || vec![Line::from("x".repeat(17 * 1024 * 1024))]);
    assert!(matches!(oversized, Cow::Owned(_)));
    drop(oversized);
    assert!(cache.get(400, 40).is_none());
    for index in 0..3 {
        cache.insert(index, 40, vec![Line::from("x".repeat(6 * 1024 * 1024))]);
    }
    assert!(cache.get(0, 40).is_none());
    assert!(cache.get(1, 40).is_some() && cache.get(2, 40).is_some());
    for _ in 0..300 {
        cache.insert(2, 40, vec![Line::from("replacement")]);
    }
    assert!(cache.get(1, 40).is_some());
}
#[cfg(feature = "word")]
#[test]
fn docx_block_conversion_preserves_order_run_styles_and_code_text() {
    use doxx::document::{DocumentElement, load_document_for_text};

    let scratch = Scratch::new("block-conversion");
    let path = scratch.path().join("blocks.docx");
    create_test_docx(
        &path,
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading</w:t></w:r></w:p>
        <w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t>世界</w:t></w:r>
          <w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="SourceCode"/></w:pPr>
          <w:r><w:t>left</w:t><w:tab/></w:r><w:r><w:t>right</w:t></w:r></w:p>
        "#,
    );
    let doc = load_document_for_text(&path).unwrap();
    let [
        DocumentElement::Heading { text, .. },
        DocumentElement::Paragraph { runs },
        DocumentElement::CodeBlock { text: code },
    ] = doc.elements.as_slice()
    else {
        panic!("unexpected block order: {:?}", doc.elements);
    };
    assert_eq!(text, "Heading");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].text, "Hello世界");
    assert!(!runs[0].formatting.bold);
    assert_eq!(runs[1].text, "bold");
    assert!(runs[1].formatting.bold);
    assert_eq!(code, "left\tright");
}

#[cfg(feature = "word")]
mod search_reliability {
    use doxx::ratatui::{Terminal, backend::TestBackend, style::Color};
    use doxx::{App, AppOptions, document::*};
    fn paragraph(text: &str) -> DocumentElement {
        DocumentElement::Paragraph {
            runs: vec![FormattedRun {
                text: text.into(),
                formatting: TextFormatting::default(),
            }],
        }
    }
    fn document(elements: Vec<DocumentElement>) -> Document {
        Document {
            title: "search".into(),
            metadata: DocumentMetadata {
                file_path: "search.docx".into(),
                file_size: 0,
                word_count: 0,
                page_count: 1,
                created: None,
                modified: None,
                author: None,
            },
            elements,
            image_options: ImageOptions::default(),
            image_session: None,
        }
    }
    #[test]
    fn repeated_unicode_matches_keep_original_byte_offsets_and_share_text() {
        let doc = document(vec![paragraph("İx ERROR 中文🙂 error Σ σ ς")]);
        let hits = search_document(&doc, "error");
        assert_eq!(hits.len(), 2);
        assert!(std::sync::Arc::ptr_eq(&hits[0].text, &hits[1].text));
        for hit in &hits {
            assert_eq!(
                hit.text
                    .get(hit.start_pos..hit.end_pos)
                    .unwrap()
                    .to_ascii_lowercase(),
                "error"
            );
        }
        let hit = &search_document(&doc, "x")[0];
        assert_eq!((hit.start_pos, hit.end_pos), (2, 3));
        assert_eq!(search_document(&doc, "σ").len(), 3);
        let hit = &search_document(&doc, "中文🙂")[0];
        assert_eq!(&hit.text[hit.start_pos..hit.end_pos], "中文🙂");
    }
    #[test]
    fn reused_search_buffer_keeps_prior_hits_and_empty_list_positions() {
        let run = |text: &str| FormattedRun {
            text: text.to_owned(),
            formatting: TextFormatting::default(),
        };
        let doc = document(vec![
            DocumentElement::Paragraph {
                runs: vec![run("É er"), run("ror repeated")],
            },
            DocumentElement::List {
                items: vec![
                    ListItem {
                        runs: vec![],
                        level: 0,
                    },
                    ListItem {
                        runs: vec![run("ER"), run("ROR")],
                        level: 0,
                    },
                    ListItem {
                        runs: vec![run("single error")],
                        level: 0,
                    },
                ],
                ordered: false,
            },
            DocumentElement::Paragraph {
                runs: vec![run("no"), run(" match")],
            },
        ]);
        let hits = search_document(&doc, "error");
        assert_eq!(hits.len(), 3);
        assert_eq!(&*hits[0].text, "É error repeated");
        assert_eq!((hits[0].start_pos, hits[0].end_pos), (3, 8));
        assert_eq!((hits[1].part_index, &*hits[1].text), (1, "ERROR"));
        assert_eq!((hits[2].part_index, &*hits[2].text), (2, "single error"));
    }

    #[test]
    fn all_matches_include_run_boundaries_lists_and_table_cells() {
        let mut doc = document(vec![paragraph("ER")]);
        if let DocumentElement::Paragraph { runs } = &mut doc.elements[0] {
            runs.push(FormattedRun {
                text: "ROR error".into(),
                formatting: TextFormatting::default(),
            });
        }
        let item = ListItem {
            runs: vec![FormattedRun {
                text: "error error".into(),
                formatting: TextFormatting::default(),
            }],
            level: 0,
        };
        doc.elements.push(DocumentElement::List {
            items: vec![item],
            ordered: false,
        });
        let cell = TableCell {
            content: "error error".into(),
            alignment: TextAlignment::Left,
            formatting: TextFormatting::default(),
            data_type: CellDataType::Text,
        };
        doc.elements.push(DocumentElement::Table {
            table: TableData {
                headers: vec![],
                rows: vec![vec![cell]],
                metadata: TableMetadata {
                    column_count: 1,
                    row_count: 1,
                    has_headers: false,
                    column_widths: vec![20],
                    column_alignments: vec![TextAlignment::Left],
                    title: None,
                },
            },
        });
        let hits = search_document(&doc, "error");
        assert_eq!(hits.len(), 6);
        for hit in hits {
            assert_eq!(
                hit.text
                    .get(hit.start_pos..hit.end_pos)
                    .unwrap()
                    .to_ascii_lowercase(),
                "error"
            );
        }
    }
    #[test]
    fn match_budget_is_reported_without_a_copy_per_match() {
        let doc = document(vec![paragraph(&"error ".repeat(10_000))]);
        let report = search_document_with_status(&doc, "error");
        assert_eq!(report.results.len(), MAX_SEARCH_RESULTS);
        assert!(report.limited);
        assert!(
            report
                .results
                .iter()
                .all(|hit| std::sync::Arc::ptr_eq(&hit.text, &report.results[0].text))
        );
        assert!(
            search_document_with_status(&doc, &"a".repeat(MAX_SEARCH_QUERY_BYTES + 1))
                .error
                .is_some()
        );
        let mut app = App::new(doc, &AppOptions::default());
        app.search_query = "error".into();
        app.refresh_search();
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("Search limit reached")
        );
    }
    #[test]
    fn long_plain_paragraph_caches_only_complete_layouts() {
        use doxx::widgets::{DocumentWidget, LayoutCache};
        use std::collections::HashMap;

        let doc = document(vec![paragraph(&format!("{}END", "abcdefgh".repeat(20)))]);
        let mut terminal = Terminal::new(TestBackend::new(8, 2)).unwrap();
        let mut cache = LayoutCache::new();
        let mut images = HashMap::new();
        // Initial draw only needs a prefix. A later page builds the full
        // layout, which must still give the same first and last screens.
        for (offset, expected, first) in [
            (0, Some((0, 2)), "abcdefgh"),
            (2, Some((0, 4)), "abcdefgh"),
            (20, None, "END"),
            (0, Some((0, 2)), "abcdefgh"),
        ] {
            let mut next = None;
            terminal
                .draw(|frame| {
                    next = DocumentWidget::new(&doc.elements).render_page(
                        frame.area(),
                        frame,
                        &mut images,
                        &mut cache,
                        offset,
                    );
                })
                .unwrap();
            assert_eq!(next, expected);
            let line: String = (0..8)
                .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
                .collect();
            assert_eq!(line.trim_end(), first);
            if let Some(lines) = cache.get(0, 8) {
                assert_eq!(lines.len(), 21);
            }
        }
        assert!(cache.get(0, 8).is_some());
    }

    #[test]
    fn highlighted_paragraph_pages_keep_blank_lines_and_the_separator() {
        use doxx::widgets::{DocumentWidget, LayoutCache};
        use std::collections::HashMap;

        let doc = document(vec![
            paragraph("É ERROR\n\n中文 error\n"),
            DocumentElement::Heading {
                level: 1,
                text: "AFTER".into(),
                number: None,
            },
        ]);
        let matches = search_document(&doc, "error");
        let mut terminal = Terminal::new(TestBackend::new(16, 2)).unwrap();
        let mut images = HashMap::new();
        let mut cache = LayoutCache::new();
        for (anchor, expected, text, highlight) in [
            ((0, 0), Some((0, 2)), "É ERROR", Some((2, Color::Yellow))),
            (
                (0, 2),
                Some((1, 0)),
                "中文 error",
                Some((5, Color::Indexed(240))),
            ),
            ((1, 0), None, "AFTER", None),
        ] {
            let mut next = None;
            terminal
                .draw(|frame| {
                    next = DocumentWidget::new(&doc.elements)
                        .scroll_offset(anchor.0)
                        .search_results(&matches)
                        .render_page(frame.area(), frame, &mut images, &mut cache, anchor.1);
                })
                .unwrap();
            assert_eq!(next, expected);
            let buffer = terminal.backend().buffer();
            let first: String = (0..16)
                .filter(|&x| anchor != (0, 2) || !matches!(x, 1 | 3))
                .map(|x| buffer[(x, 0)].symbol())
                .collect();
            // The wide glyphs on page two cover columns 1 and 3.
            assert_eq!(first.trim_end(), text);
            assert!((0..16).all(|x| buffer[(x, 1)].symbol() == " "));
            if let Some((column, color)) = highlight {
                assert_eq!(buffer[(column, 0)].bg, color);
            }
        }
    }

    #[test]
    fn paragraph_navigation_scrolls_to_each_match_and_highlights_original_unicode() {
        let doc = document(vec![paragraph(&format!(
            "İ 中文🙂 {}TARGET {}target",
            "padding ".repeat(30),
            "between ".repeat(30)
        ))]);
        let mut app = App::new(doc, &AppOptions::default());
        let mut terminal = Terminal::new(TestBackend::new(24, 10)).unwrap();
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        app.search_query = "target".into();
        app.refresh_search();
        assert_eq!(app.search_results.len(), 2);
        app.current_search_index = 1;
        app.next_search_result();
        let first = app.page_line_offset;
        assert!(first > 0);
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.bg == Color::Yellow)
        );
        app.next_search_result();
        assert!(app.page_line_offset > first);
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.bg == Color::Yellow)
        );
        app.prev_search_result();
        assert_eq!(app.page_line_offset, first);
    }
    #[test]
    fn current_match_has_a_distinct_highlight_after_unicode_prefix() {
        let mut app = App::new(
            document(vec![paragraph("İ target target")]),
            &AppOptions::default(),
        );
        app.search_query = "target".into();
        app.refresh_search();
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        let cells = &terminal.backend().buffer().content;
        assert_eq!(
            cells.iter().filter(|cell| cell.bg == Color::Yellow).count(),
            6
        );
        assert_eq!(
            cells
                .iter()
                .filter(|cell| cell.bg == Color::Indexed(240))
                .count(),
            6
        );
    }
    #[test]
    fn table_search_navigation_reaches_the_selected_row() {
        let cell = |text: String| TableCell {
            content: text,
            alignment: TextAlignment::Left,
            formatting: TextFormatting::default(),
            data_type: CellDataType::Text,
        };
        let element = DocumentElement::Table {
            table: TableData {
                headers: vec![],
                rows: (0..40)
                    .map(|row| {
                        vec![cell(if row == 39 {
                            "needle".into()
                        } else {
                            format!("row {row}")
                        })]
                    })
                    .collect(),
                metadata: TableMetadata {
                    column_count: 1,
                    row_count: 40,
                    has_headers: false,
                    column_widths: vec![20],
                    column_alignments: vec![TextAlignment::Left],
                    title: None,
                },
            },
        };
        let mut app = App::new(document(vec![element]), &AppOptions::default());
        let mut terminal = Terminal::new(TestBackend::new(30, 10)).unwrap();
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        app.search_query = "needle".into();
        app.refresh_search();
        app.next_search_result();
        assert!(app.page_line_offset >= 39);
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), &mut app))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("needle"));
    }
    #[test]
    fn oversized_matching_source_text_reports_the_retention_limit() {
        let doc = document(vec![paragraph(&"x".repeat(MAX_SEARCH_TEXT_BYTES + 1))]);
        let outcome = search_document_with_status(&doc, "x");
        assert!(outcome.limited);
        assert!(outcome.results.is_empty());
    }
}
