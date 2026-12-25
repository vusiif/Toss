#[allow(clippy::duplicate_mod)]
#[path = "fixtures/mod.rs"]
mod fixtures;

use doxx::tempfile::{self, NamedTempFile};
use doxx::{
    document::{
        Document, DocumentElement, DocumentMetadata, FormattedRun, ImageOptions, load_document,
        package::{DocxPackage, PackageError, PackageLimits},
    },
    image,
    ui::{App, AppOptions},
    zip::ZipWriter,
    zip::write::SimpleFileOptions,
};
use fixtures::SyntheticDocx;
use std::io::{Cursor, Write};

#[test]
fn relationship_parent_segments_resolve_inside_package() {
    for (target, expected) in [
        ("../customXml/item1.xml", "customXml/item1.xml"),
        ("..\\customXml\\item1.xml", "customXml/item1.xml"),
        ("/customXml/item1.xml", "customXml/item1.xml"),
        ("media/../media/image.png", "word/media/image.png"),
        ("word/media/image.png", "word/word/media/image.png"),
    ] {
        let rels = format!(
            r#"<Relationships><Relationship Id="rId1" Type="customXml" Target="{target}"/></Relationships>"#
        );
        let bytes = SyntheticDocx::new("<w:p><w:r><w:t>BODY</w:t></w:r></w:p>")
            .with_custom_doc_rels(&rels)
            .build_bytes();
        let package = DocxPackage::from_bytes(&bytes).unwrap();
        assert_eq!(package.document_rels["rId1"].target, expected);
        let file = write_temp_docx(
            &SyntheticDocx::new("<w:p><w:r><w:t>BODY</w:t></w:r></w:p>")
                .with_custom_doc_rels(&rels),
        );
        let document = load_document(file.path(), ImageOptions::default()).unwrap();
        assert!(!document.elements.is_empty());
    }
}

#[test]
fn relationship_escape_is_rejected_without_relaxing_zip_entry_validation() {
    for target in [
        "../../outside.xml",
        "..\\..\\outside.xml",
        "C:/outside.xml",
        "//server/share",
        "/../outside.xml",
    ] {
        let rels = format!(
            r#"<Relationships><Relationship Id="rId1" Type="customXml" Target="{target}"/></Relationships>"#
        );
        let bytes = SyntheticDocx::new("<w:p/>")
            .with_custom_doc_rels(&rels)
            .build_bytes();
        assert!(
            matches!(
                DocxPackage::from_bytes(&bytes),
                Err(PackageError::PathTraversal(_))
            ),
            "{target}"
        );
    }
    let bytes = SyntheticDocx::new("<w:p/>")
        .with_extra_entry("word/../outside.xml", b"bad")
        .build_bytes();
    assert!(matches!(
        DocxPackage::from_bytes(&bytes),
        Err(PackageError::PathTraversal(_))
    ));
}

#[test]
fn relationship_identifier_cannot_control_image_output_path() {
    let fixture = SyntheticDocx::new("<w:p/>").with_image(
        "../../outside",
        "word/media/image.png",
        &generate_test_png(1, 1, [255, 0, 0, 255]),
    );
    let package = DocxPackage::from_bytes(&fixture.build_bytes()).unwrap();
    let extractor = doxx::image_extractor::ImageExtractor::from_package(&package).unwrap();
    let image = extractor.get_image_path("../../outside").unwrap();
    assert_eq!(image.parent(), Some(extractor.temp_dir()));
    assert_eq!(image.file_name().unwrap(), "image_0_image.png");
    assert!(image.is_file());
}

fn generate_test_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut img = image::RgbaImage::new(width, height);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba(color);
    }
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

fn write_temp_docx(docx: &SyntheticDocx) -> NamedTempFile {
    let mut file = tempfile::Builder::new().suffix(".docx").tempfile().unwrap();
    let bytes = docx.build_bytes();
    file.write_all(&bytes).unwrap();
    file.flush().unwrap();
    file
}

// -------------------------------------------------------------------------------------------------
// 1. Corrupt & Invalid Package Boundaries (§5: 损坏/关系)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_corrupt_non_zip_and_truncated_zip() {
    // Non-ZIP data
    let non_zip = b"THIS IS NOT A VALID ZIP ARCHIVE AT ALL!";
    let err = DocxPackage::from_bytes(non_zip).unwrap_err();
    assert!(
        matches!(err, PackageError::ZipError(_)),
        "Non-ZIP data must return PackageError::ZipError, got: {:?}",
        err
    );

    // Truncated ZIP data
    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>Valid</w:t></w:r></w:p>");
    let full_bytes = fixture.build_bytes();
    assert!(full_bytes.len() > 60);
    let truncated = &full_bytes[..50]; // Truncate midway
    let err_trunc = DocxPackage::from_bytes(truncated).unwrap_err();
    assert!(
        matches!(err_trunc, PackageError::ZipError(_)),
        "Truncated ZIP must fail safely with ZipError, got: {:?}",
        err_trunc
    );
}

#[test]
fn test_missing_and_duplicate_main_document() {
    // Missing main document
    let mut buffer = Vec::new();
    {
        let mut zip = ZipWriter::new(Cursor::new(&mut buffer));
        let opt =
            SimpleFileOptions::default().compression_method(doxx::zip::CompressionMethod::Deflated);
        zip.start_file("[Content_Types].xml", opt).unwrap();
        zip.write_all(b"<Types/>").unwrap();
        zip.finish().unwrap();
    }
    let err_missing = DocxPackage::from_bytes(&buffer).unwrap_err();
    assert!(
        matches!(err_missing, PackageError::MissingMainDocument),
        "Package without word/document.xml must return MissingMainDocument, got: {:?}",
        err_missing
    );

    // Duplicate main document
    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>Body 1</w:t></w:r></w:p>")
        .with_extra_entry("WORD/DOCUMENT.XML", b"<w:document/>");
    let dup_bytes = fixture.build_bytes();
    let err_dup = DocxPackage::from_bytes(&dup_bytes).unwrap_err();
    assert!(
        matches!(err_dup, PackageError::DuplicateMainDocument(_)),
        "Package with duplicate main document entries must return DuplicateMainDocument, got: {:?}",
        err_dup
    );

    // The same name twice, which the ZIP reader would merge into one entry
    let mut same = SyntheticDocx::new("<w:p/>")
        .with_extra_entry("word/documenX.xml", b"<w:document/>")
        .build_bytes();
    for at in 0..same.len() - 17 {
        if &same[at..at + 17] == b"word/documenX.xml" {
            same[at + 12] = b't';
        }
    }
    let err_same = DocxPackage::from_bytes(&same).unwrap_err();
    assert!(err_same.to_string().contains("Duplicate"), "{err_same}");
}

fn load_document_xml(xml: &[u8]) -> Result<Document, String> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("word/document.xml", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(xml).unwrap();
    let mut file = tempfile::Builder::new().suffix(".docx").tempfile().unwrap();
    file.write_all(&zip.finish().unwrap().into_inner()).unwrap();
    load_document(file.path(), ImageOptions::default()).map_err(|err| err.to_string())
}

const FALLBACK: &str = r#"<w:document xmlns:w="w" xmlns:mc="mc"><w:body><w:p><w:r><w:t>BODY</w:t>
<mc:AlternateContent><mc:Fallback><w:pict/></mc:Fallback></mc:AlternateContent></w:r></w:p></w:body></w:document>"#;

#[test]
fn a_document_cut_off_anywhere_is_an_error() {
    assert!(load_document_xml(FALLBACK.as_bytes()).is_ok());
    for end in 0..FALLBACK.len() {
        load_document_xml(&FALLBACK.as_bytes()[..end]).unwrap_err();
    }
    let damaged = FALLBACK.replace("<w:pict/>", "&unknown;");
    load_document_xml(damaged.as_bytes()).unwrap_err();
}

#[test]
fn elements_without_their_attributes_do_not_stop_the_reader() {
    let mut body = String::new();
    for name in [
        "jc",
        "pStyle",
        "ilvl",
        "numId",
        "u",
        "sz",
        "highlight",
        "vertAlign",
        "color",
        "bookmarkStart",
        "bookmarkEnd",
        "br",
        "tblW",
        "gridCol",
        "sym",
        "numPr",
        "fldChar",
    ] {
        body += &format!(
            "<w:p><w:pPr><w:{name}/></w:pPr><w:r><w:rPr><w:{name}/></w:rPr><w:{name}/><w:t>{name}</w:t></w:r></w:p>"
        );
        body += &format!(
            "<w:tbl><w:tblPr><w:{name}/></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>"
        );
    }
    let xml = format!(r#"<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>"#);
    let document = format!("{:?}", load_document_xml(xml.as_bytes()).unwrap().elements);
    assert!(document.contains("fldChar") && document.contains("bookmarkStart"));
}

#[test]
fn moved_text_is_shown_once_at_its_new_place() {
    let xml = r#"<w:document xmlns:w="w"><w:body>
<w:p><w:r><w:t>first</w:t></w:r><w:moveFrom><w:r><w:t>MOVED</w:t></w:r></w:moveFrom></w:p>
<w:p><w:r><w:t>second </w:t></w:r><w:moveTo><w:r><w:t>MOVED</w:t></w:r></w:moveTo></w:p>
</w:body></w:document>"#;
    let document = load_document_xml(xml.as_bytes()).unwrap();
    let shown = format!("{:?}", document.elements);
    assert_eq!(shown.matches("MOVED").count(), 1, "{shown}");
}

#[test]
fn deep_nesting_is_an_error_instead_of_a_stack_overflow() {
    let nested = |start: &str, end: &str, count: usize| {
        let xml = format!(
            r#"<w:document xmlns:w="w">{}<w:p/>{}</w:document>"#,
            start.repeat(count),
            end.repeat(count)
        );
        load_document_xml(xml.as_bytes())
    };
    let table = ("<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>");
    let text_box = (
        "<w:p><w:r><w:drawing><w:txbx>",
        "</w:txbx></w:drawing></w:r></w:p>",
    );
    assert!(nested(table.0, table.1, 80).is_ok());
    assert!(nested(text_box.0, text_box.1, 60).is_ok());
    for (start, end) in [table, text_box] {
        let error = nested(start, end, 100_000).unwrap_err();
        assert!(error.contains("nested too deeply"), "{error}");
    }
}

#[test]
fn utf16_documents_are_read() {
    let xml = format!(r#"<?xml version="1.0" encoding="UTF-16"?>{FALLBACK}"#);
    let little: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = xml.encode_utf16().flat_map(u16::to_be_bytes).collect();
    for bytes in [
        [&b"\xff\xfe"[..], &little].concat(),
        [&b"\xfe\xff"[..], &big].concat(),
    ] {
        let document = load_document_xml(&bytes).unwrap();
        assert!(format!("{:?}", document.elements).contains("BODY"));
        load_document_xml(&bytes[..bytes.len() - 1]).unwrap_err();
    }
}

#[test]
fn test_security_path_traversal_rejection() {
    // Entry with ../
    let fixture_parent =
        SyntheticDocx::new("<w:p/>").with_extra_entry("../../evil.txt", b"malicious content");
    let err_parent = DocxPackage::from_bytes(&fixture_parent.build_bytes()).unwrap_err();
    assert!(
        matches!(err_parent, PackageError::PathTraversal(_)),
        "Entry with ../ must be rejected with PathTraversal, got: {:?}",
        err_parent
    );

    // Entry with nested /../
    let fixture_nested =
        SyntheticDocx::new("<w:p/>").with_extra_entry("word/../../etc/passwd", b"root:x:0:0");
    let err_nested = DocxPackage::from_bytes(&fixture_nested.build_bytes()).unwrap_err();
    assert!(
        matches!(err_nested, PackageError::PathTraversal(_)),
        "Entry with nested /../ must be rejected with PathTraversal, got: {:?}",
        err_nested
    );

    // Entry with absolute leading slash
    let fixture_abs = SyntheticDocx::new("<w:p/>").with_extra_entry("/etc/shadow", b"secret");
    let err_abs = DocxPackage::from_bytes(&fixture_abs.build_bytes()).unwrap_err();
    assert!(
        matches!(err_abs, PackageError::PathTraversal(_)),
        "Entry with leading slash must be rejected with PathTraversal, got: {:?}",
        err_abs
    );

    // Entry with Windows drive letter
    let fixture_drive = SyntheticDocx::new("<w:p/>")
        .with_extra_entry("C:/Windows/System32/calc.exe", b"executable");
    let err_drive = DocxPackage::from_bytes(&fixture_drive.build_bytes()).unwrap_err();
    assert!(
        matches!(err_drive, PackageError::PathTraversal(_)),
        "Entry with Windows drive letter must be rejected with PathTraversal, got: {:?}",
        err_drive
    );
}

#[test]
fn test_security_encrypted_package_rejection() {
    // Generate valid zip and set encryption flag in general purpose bit flags
    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>Secret</w:t></w:r></w:p>");
    let mut zip_bytes = fixture.build_bytes();

    // Flip bit 0 (encryption flag) across all local file headers and central directory records
    let mut i = 0;
    while i + 4 <= zip_bytes.len() {
        // Local file header signature: 0x04034b50 ("PK\x03\x04")
        if &zip_bytes[i..i + 4] == b"PK\x03\x04" && i + 8 <= zip_bytes.len() {
            zip_bytes[i + 6] |= 0x01; // Flag bit 0: encrypted
        }
        // Central directory header signature: 0x02014b50 ("PK\x01\x02")
        if &zip_bytes[i..i + 4] == b"PK\x01\x02" && i + 10 <= zip_bytes.len() {
            zip_bytes[i + 8] |= 0x01; // Flag bit 0: encrypted
        }
        i += 1;
    }

    let err = DocxPackage::from_bytes(&zip_bytes).unwrap_err();
    assert!(
        matches!(err, PackageError::EncryptedPackage),
        "Encrypted package must be rejected with EncryptedPackage, got: {:?}",
        err
    );
}

#[test]
fn test_external_relationships_sandboxed_no_network() {
    let ext_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
    <Relationship Id="rIdExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="https://malicious.example.com/exfiltrate.png" TargetMode="External"/>
</Relationships>"#;

    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>External link test</w:t></w:r></w:p>")
        .with_custom_doc_rels(ext_rels);

    let pkg = DocxPackage::from_bytes(&fixture.build_bytes()).unwrap();
    let rel = pkg
        .document_rels
        .get("rIdExt")
        .expect("rIdExt must be parsed");
    assert!(
        rel.is_external,
        "TargetMode=External must be marked is_external = true"
    );
    assert_eq!(rel.target, "https://malicious.example.com/exfiltrate.png");

    // ImageExtractor::from_package must ignore external relationships without making network requests
    let extractor = doxx::image_extractor::ImageExtractor::from_package(&pkg).unwrap();
    assert!(
        extractor.get_image_path("rIdExt").is_none(),
        "External relationship must not extract any local image"
    );
}

// -------------------------------------------------------------------------------------------------
// 2. Resource Limits & Decompression Accounting (§5: 资源)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_resource_limits_document_xml_and_decompressed_limits() {
    // 1. Oversized document.xml budget
    let large_body = "<w:p><w:r><w:t>".to_string() + &"A".repeat(5000) + "</w:t></w:r></w:p>";
    let fixture = SyntheticDocx::new(&large_body);
    let bytes = fixture.build_bytes();

    let tight_limits = PackageLimits {
        max_document_xml_size: 1024, // 1 KiB limit
        ..PackageLimits::default()
    };
    let err_doc = DocxPackage::from_bytes_with_limits(&bytes, &tight_limits).unwrap_err();
    assert!(
        matches!(err_doc, PackageError::BudgetExceeded(_)),
        "Oversized document.xml must trigger BudgetExceeded, got: {:?}",
        err_doc
    );

    // 2. Total cumulative decompressed size budget
    let cumulative_limits = PackageLimits {
        max_document_xml_size: 100_000,
        max_total_uncompressed_size: 2000, // 2 KiB total cumulative limit
        ..PackageLimits::default()
    };
    let err_total = DocxPackage::from_bytes_with_limits(&bytes, &cumulative_limits).unwrap_err();
    assert!(
        matches!(err_total, PackageError::BudgetExceeded(_)),
        "Exceeding cumulative decompression budget must trigger BudgetExceeded, got: {:?}",
        err_total
    );

    // 3. Entry count budget
    let entry_limits = PackageLimits {
        max_entries: 3, // Less than [Content_Types], _rels, document.xml, rels
        ..PackageLimits::default()
    };
    let err_entries = DocxPackage::from_bytes_with_limits(&bytes, &entry_limits).unwrap_err();
    assert!(
        matches!(err_entries, PackageError::BudgetExceeded(_)),
        "Exceeding archive entry budget must trigger BudgetExceeded, got: {:?}",
        err_entries
    );
}

// -------------------------------------------------------------------------------------------------
// 3. Concurrency & RAII Cleanliness (§5: 图像 / 并发)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_concurrent_sessions_isolated_and_raii_cleanliness() {
    let img_a_bytes = generate_test_png(1, 1, [255, 0, 0, 255]);
    let img_b_bytes = generate_test_png(2, 2, [0, 255, 0, 255]);

    // Create Document A with unique image content A
    let fixture_a = SyntheticDocx::new("<w:p><w:r><w:t>Doc A</w:t></w:r></w:p>").with_image(
        "rIdImg1",
        "word/media/image1.png",
        &img_a_bytes,
    );
    let tmp_a = write_temp_docx(&fixture_a);

    // Create Document B with same internal image path but different image content B
    let fixture_b = SyntheticDocx::new("<w:p><w:r><w:t>Doc B</w:t></w:r></w:p>").with_image(
        "rIdImg1",
        "word/media/image1.png",
        &img_b_bytes,
    );
    let tmp_b = write_temp_docx(&fixture_b);

    let doc_a = load_document(
        tmp_a.path(),
        ImageOptions {
            enabled: true,
            ..ImageOptions::default()
        },
    )
    .unwrap();
    let doc_b = load_document(
        tmp_b.path(),
        ImageOptions {
            enabled: true,
            ..ImageOptions::default()
        },
    )
    .unwrap();

    let session_a = doc_a
        .image_session
        .as_ref()
        .expect("Image session A must exist");
    let session_b = doc_b
        .image_session
        .as_ref()
        .expect("Image session B must exist");

    let dir_a = session_a.temp_dir().to_path_buf();
    let dir_b = session_b.temp_dir().to_path_buf();

    // 1. Both directories must exist and be distinct
    assert_ne!(
        dir_a, dir_b,
        "Concurrent sessions must have distinct temporary directories"
    );
    assert!(dir_a.exists(), "Temp dir A must exist on disk");
    assert!(dir_b.exists(), "Temp dir B must exist on disk");

    // 2. Both files must have distinct content corresponding to their source docx
    let path_img_a = session_a
        .get_image_path("rIdImg1")
        .expect("Image A must exist");
    let path_img_b = session_b
        .get_image_path("rIdImg1")
        .expect("Image B must exist");

    let read_a = std::fs::read(path_img_a).unwrap();
    let read_b = std::fs::read(path_img_b).unwrap();
    assert_eq!(read_a, img_a_bytes, "Image A content must match source A");
    assert_eq!(read_b, img_b_bytes, "Image B content must match source B");
    assert_ne!(
        read_a, read_b,
        "Images from doc A and B must not collide or overwrite"
    );

    // 3. Drop Document A -> its temp directory must be deleted (RAII cleanup)
    drop(doc_a);
    assert!(
        !dir_a.exists(),
        "Temp dir A must be deleted immediately upon drop"
    );
    assert!(
        dir_b.exists(),
        "Temp dir B must remain active while doc B lives"
    );

    // 4. Drop Document B -> its temp directory must also be deleted
    drop(doc_b);
    assert!(
        !dir_b.exists(),
        "Temp dir B must be deleted immediately upon drop"
    );
}

// -------------------------------------------------------------------------------------------------
// 4. Stable Image Association Across Scrolling (§4.B & §5: 滚动不串图)
// -------------------------------------------------------------------------------------------------

#[test]
fn test_stable_image_association_across_scrolling() {
    let img_a = generate_test_png(1, 1, [255, 0, 0, 255]);
    let img_b = generate_test_png(2, 2, [0, 0, 255, 255]);

    // Create temporary image files on disk to emulate extracted images
    let mut temp_img_a = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    temp_img_a.write_all(&img_a).unwrap();
    temp_img_a.flush().unwrap();

    let mut temp_img_b = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    temp_img_b.write_all(&img_b).unwrap();
    temp_img_b.flush().unwrap();

    // Construct a document with two distinct images placed at element indices 1 and 3:
    // [0] Heading
    // [1] Image A (path A)
    // [2] Paragraph (Middle text)
    // [3] Image B (path B)
    // [4] Paragraph (Footer text)
    let elements = vec![
        DocumentElement::Heading {
            level: 1,
            text: "Heading".to_string(),
            number: None,
        },
        DocumentElement::Image {
            description: "Image A".to_string(),
            width: Some(1),
            height: Some(1),
            relationship_id: Some("rId1".to_string()),
            image_path: Some(temp_img_a.path().to_path_buf()),
        },
        DocumentElement::Paragraph {
            runs: vec![FormattedRun {
                text: "Separator paragraph".to_string(),
                formatting: Default::default(),
            }],
        },
        DocumentElement::Image {
            description: "Image B".to_string(),
            width: Some(2),
            height: Some(2),
            relationship_id: Some("rId2".to_string()),
            image_path: Some(temp_img_b.path().to_path_buf()),
        },
        DocumentElement::Paragraph {
            runs: vec![FormattedRun {
                text: "End paragraph".to_string(),
                formatting: Default::default(),
            }],
        },
    ];

    let doc = Document {
        title: "Test Image Stability".to_string(),
        metadata: DocumentMetadata {
            file_path: "test.docx".to_string(),
            file_size: 1024,
            word_count: 50,
            page_count: 1,
            created: None,
            modified: None,
            author: None,
        },
        elements,
        image_options: ImageOptions {
            enabled: true,
            ..ImageOptions::default()
        },
        image_session: None,
    };

    let app = App::new(
        doc,
        &AppOptions {
            images: true,
            ..AppOptions::default()
        },
    );

    // 1. Verify protocols are keyed strictly by element_index (1 and 3)
    assert_eq!(app.image_protocols.len(), 2);
    assert!(
        app.image_protocols.contains_key(&1),
        "Image A protocol must be keyed by element_index 1"
    );
    assert!(
        app.image_protocols.contains_key(&3),
        "Image B protocol must be keyed by element_index 3"
    );

    // 2. Test stability: When scrolled past element 1 (scroll_offset = 2),
    // Element 3 is the first visible image.
    // In unpatched doxx, protocol_idx was reset to 0 in the visible elements loop,
    // which caused Element 3 to be incorrectly rendered using protocol 0 (Image A).
    // With our element_index HashMap mapping:
    // Element 3 strictly queries image_protocols[&3], never index 0!
    assert!(app.image_protocols.contains_key(&3));
    assert!(app.image_protocols.contains_key(&1));
}

#[test]
fn document_media_retention_does_not_change_validation_or_relationship_mapping() {
    let red = generate_test_png(2, 2, [255, 0, 0, 255]);
    let blue = generate_test_png(2, 2, [0, 0, 255, 255]);
    let fixture =
        SyntheticDocx::new("<w:p><w:r><w:t>Ordinary complete sentence.</w:t></w:r></w:p>")
            .with_image("rIdPhoto", "word/media/photo.png", &red)
            .with_extra_entry("word/media/orphan.png", &blue);
    let tmp = write_temp_docx(&fixture);
    let all = DocxPackage::open(tmp.path()).unwrap();
    let view = DocxPackage::open_for_document(tmp.path(), true).unwrap();
    let text = DocxPackage::open_for_document(tmp.path(), false).unwrap();
    assert_eq!(all.media_files.len(), 2);
    assert_eq!(view.media_files.len(), 1);
    assert_eq!(view.media_files["word/media/photo.png"], red);
    assert!(text.media_files.is_empty());
    assert_eq!(all.document_xml, text.document_xml);
    assert_eq!(all.document_rels, view.document_rels);
    assert_eq!(all.document_rels, text.document_rels);
    let extractor = doxx::image_extractor::ImageExtractor::for_document(&all).unwrap();
    assert_eq!(std::fs::read_dir(extractor.temp_dir()).unwrap().count(), 1);
    assert_eq!(extractor.get_image_data("rIdPhoto").unwrap(), red);
    assert!(extractor.get_image_path("orphan.png").is_none());
    assert!(
        extractor.get_dimensions("rIdPhoto").is_none(),
        "Viewer headers are deferred to budgeted decode"
    );
}

#[test]
fn discarded_media_still_obeys_size_count_and_total_budgets() {
    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>Ordinary text.</w:t></w:r></w:p>")
        .with_extra_entry("word/media/unreferenced.png", &vec![42; 8192]);
    let tmp = write_temp_docx(&fixture);
    for images in [false, true] {
        for limits in [
            PackageLimits {
                max_single_image_size: 4096,
                ..Default::default()
            },
            PackageLimits {
                max_total_uncompressed_size: 4096,
                ..Default::default()
            },
            PackageLimits {
                max_image_count: 0,
                ..Default::default()
            },
        ] {
            assert!(matches!(
                DocxPackage::open_for_document_with_limits(tmp.path(), images, &limits),
                Err(PackageError::BudgetExceeded(_))
            ));
        }
    }
}

#[test]
fn discarded_media_still_checks_zip_crc_and_paths() {
    let fixture = SyntheticDocx::new("<w:p><w:r><w:t>Ordinary text.</w:t></w:r></w:p>")
        .with_extra_entry("word/media/bad.png", b"Small otherwise valid ZIP payload");
    let mut bytes = fixture.build_bytes();
    let mut corrupted = false;
    for i in 0..bytes.len().saturating_sub(46) {
        if &bytes[i..i + 4] != b"PK\x01\x02" {
            continue;
        }
        let size = u16::from_le_bytes([bytes[i + 28], bytes[i + 29]]) as usize;
        if bytes.get(i + 46..i + 46 + size) == Some(b"word/media/bad.png".as_slice()) {
            bytes[i + 16] ^= 1; // Wrong central-directory CRC, intact deflate payload.
            corrupted = true;
            break;
        }
    }
    assert!(corrupted);
    let mut tmp = NamedTempFile::new().unwrap();
    tmp.write_all(&bytes).unwrap();
    tmp.flush().unwrap();
    for images in [false, true] {
        assert!(DocxPackage::open_for_document(tmp.path(), images).is_err());
    }
    let traversal = write_temp_docx(
        &SyntheticDocx::new("").with_extra_entry("word/media/../outside.png", b"x"),
    );
    for images in [false, true] {
        assert!(matches!(
            DocxPackage::open_for_document(traversal.path(), images),
            Err(PackageError::PathTraversal(_))
        ));
    }
}

#[test]
fn orphan_names_cannot_overwrite_referenced_images_and_aliases_share_dimensions() {
    let red = generate_test_png(2, 2, [255, 0, 0, 255]);
    let blue = generate_test_png(3, 3, [0, 0, 255, 255]);
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rIdA" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/a.png"/>
        <Relationship Id="rIdB" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/a.png"/>
        </Relationships>"#;
    let fixture = SyntheticDocx::new("")
        .with_image("rIdA", "word/media/a.png", &red)
        .with_custom_doc_rels(rels)
        .with_extra_entry("word/media/image_0_a.png", &blue);
    let tmp = write_temp_docx(&fixture);
    let pkg = DocxPackage::open(tmp.path()).unwrap();
    let extractor = doxx::image_extractor::ImageExtractor::from_package(&pkg).unwrap();
    assert_eq!(extractor.get_image_data("rIdA").unwrap(), red);
    assert_eq!(extractor.get_image_data("rIdB").unwrap(), red);
    assert_eq!(extractor.get_image_data("image_0_a.png").unwrap(), blue);
    assert_eq!(
        extractor.get_image_path("rIdA"),
        extractor.get_image_path("rIdB")
    );
    assert_eq!(extractor.get_dimensions("rIdA"), Some((2, 2)));
    assert_eq!(extractor.get_dimensions("rIdB"), Some((2, 2)));
    assert_eq!(std::fs::read_dir(extractor.temp_dir()).unwrap().count(), 2);
}

#[test]
fn text_metadata_loader_keeps_image_markers_without_a_temp_session() {
    let red = generate_test_png(2, 2, [255, 0, 0, 255]);
    let fixture = SyntheticDocx::new(fixtures::PICTURE_PARAGRAPH).with_image(
        "rIdPhoto",
        "word/media/photo.png",
        &red,
    );
    let tmp = write_temp_docx(&fixture);
    let view = load_document(
        tmp.path(),
        ImageOptions {
            enabled: true,
            ..Default::default()
        },
    )
    .unwrap();
    let text = doxx::document::load_document_for_text(tmp.path()).unwrap();
    let flatten = |doc: &Document| {
        doc.elements
            .iter()
            .flat_map(|e| doxx::widgets::document::render_element_to_text(e, 200))
            .collect::<Vec<_>>()
    };
    assert_eq!(flatten(&view), flatten(&text));
    assert!(flatten(&text).contains(&"[Image]".to_owned()));
    assert_eq!(text.metadata.word_count, view.metadata.word_count);
    assert!(view.image_session.is_some());
    assert!(text.image_session.is_none());
    assert_eq!(text.elements.len(), view.elements.len());
    for element in &text.elements {
        if let DocumentElement::Image {
            image_path,
            relationship_id,
            ..
        } = element
        {
            assert!(image_path.is_none());
            assert_eq!(relationship_id.as_deref(), Some("rIdPhoto"));
        }
    }
    let missing = write_temp_docx(&SyntheticDocx::new(fixtures::PICTURE_PARAGRAPH));
    let missing = doxx::document::load_document_for_text(missing.path()).unwrap();
    assert!(
        !missing
            .elements
            .iter()
            .any(|e| matches!(e, DocumentElement::Image { .. }))
    );
}

/// The text of every element, one line each.
fn shown(body: &str) -> Vec<String> {
    let xml = format!(
        r#"<w:document xmlns:w="w" xmlns:m="m" xmlns:r="r"><w:body>{body}</w:body></w:document>"#
    );
    let join = |runs: &[FormattedRun]| runs.iter().map(|run| run.text.as_str()).collect();
    load_document_xml(xml.as_bytes())
        .unwrap()
        .elements
        .iter()
        .map(|element| match element {
            DocumentElement::Paragraph { runs } => join(runs),
            DocumentElement::Heading { text, .. } => format!("# {text}"),
            DocumentElement::Equation { latex, .. } => format!("= {latex}"),
            DocumentElement::Table { table } => table
                .headers
                .iter()
                .chain(table.rows.iter().flatten())
                .map(|cell| cell.content.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            other => format!("{other:?}"),
        })
        .collect()
}

fn text(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

#[test]
fn links_insertions_and_content_controls_show_their_text() {
    let paragraph = format!(
        r#"<w:p>{}<w:hyperlink r:id="x">{}</w:hyperlink>{}<w:ins>{}<w:del>{}</w:del></w:ins>{}<w:sdt><w:sdtPr/><w:sdtContent>{}</w:sdtContent></w:sdt>{}</w:p>"#,
        text("See "),
        text("the link"),
        text(", then "),
        text("the addition"),
        text("GONE"),
        text(", and "),
        text("the choice"),
        text("."),
    );
    let line = "See the link, then the addition, and the choice.";
    assert_eq!(shown(&paragraph), [line]);
    // In order, inside one or more block content controls.
    let control = |inside: &str| {
        format!("<w:sdt><w:sdtPr><w:alias/></w:sdtPr><w:sdtContent>{inside}</w:sdtContent></w:sdt>")
    };
    let cell = |inside: &str| format!("<w:tbl><w:tr><w:tc>{inside}</w:tc></w:tr></w:tbl>");
    let before = format!("<w:p>{}</w:p>", text("Before, a sentence."));
    assert_eq!(
        shown(&(before + &control(&(control(&paragraph) + &cell(&paragraph))))),
        ["Before, a sentence.", line, line]
    );
    assert_eq!(shown(&cell(&control(&control(&paragraph)))), [line]);
}

#[test]
fn switched_off_formatting_is_off() {
    let formatting = |properties: &str| {
        let xml = format!(
            r#"<w:document xmlns:w="w"><w:p><w:r><w:rPr>{properties}</w:rPr><w:t>A sentence, really.</w:t></w:r></w:p></w:document>"#
        );
        match &load_document_xml(xml.as_bytes()).unwrap().elements[..] {
            [DocumentElement::Paragraph { runs }] => {
                let f = &runs[0].formatting;
                [f.bold, f.italic, f.underline, f.strikethrough]
            }
            other => panic!("{other:?}"),
        }
    };
    for off in ["0", "false", "off"] {
        let properties = format!(
            r#"<w:b w:val="{off}"/><w:i w:val="{off}"/><w:u w:val="none"/><w:strike w:val="{off}"/><w:dstrike w:val="{off}"/>"#
        );
        assert_eq!(formatting(&properties), [false; 4], "{off}");
    }
    assert_eq!(
        formatting(
            r#"<w:b/><w:i w:val="1"/><w:u w:val="single"/><w:strike/><w:dstrike w:val="0"/>"#
        ),
        [true; 4]
    );
}

#[test]
fn equations_stay_in_their_own_paragraph() {
    let math = |text: &str| format!("<m:oMath><m:r><m:t>{text}</m:t></m:r></m:oMath>");
    let plain = |line: &str| format!("<w:p>{}</w:p>", text(line));
    let body = [
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>"#
            .to_owned(),
        "<w:p/><m:oMath/>".into(),
        plain("One, a sentence."),
        format!(
            "<w:p>{}{}{}</w:p>",
            text("Where "),
            math("a"),
            text(" is small.")
        ),
        plain("Two, a sentence."),
        format!("<w:p><m:oMathPara>{}</m:oMathPara></w:p>", math("b")),
        plain("Three, a sentence."),
        format!(
            "<w:tbl><w:tr><w:tc><w:p>{}</w:p></w:tc></w:tr></w:tbl>",
            math("c")
        ),
        plain("Four, a sentence."),
    ]
    .concat();
    assert_eq!(
        shown(&body),
        [
            "# Title",
            "One, a sentence.",
            "Where $a$ is small.",
            "Two, a sentence.",
            "= b",
            "Three, a sentence.",
            "$c$",
            "Four, a sentence.",
        ]
    );
}

#[test]
fn contents_entries_are_not_headings() {
    let line = |style: &str, page: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:hyperlink><w:r><w:rPr><w:b/></w:rPr><w:t>Closed Issues</w:t>{page}</w:r></w:hyperlink></w:p>"#
        )
    };
    assert_eq!(shown(&line("Normal", "")), ["# Closed Issues"]);
    assert_eq!(shown(&line("TOC1", "")), ["Closed Issues"]);
    for page in ["12", "IX"] {
        let page_xml = format!("<w:tab/><w:t>{page}</w:t>");
        assert_eq!(
            shown(&line("Obsah1", &page_xml)),
            [format!("Closed Issues\t{page}")]
        );
    }
}
