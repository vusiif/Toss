#![cfg(feature = "epub")]

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn scratch() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".sandbox-test/epub");
    fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

fn book(path: &Path, version: &str, root: &str, body: &str, encrypted: bool) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    zip.start_file(
        "mimetype",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let container = format!(
        r#"<?xml version="1.0"?>
        <container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
          <rootfiles><rootfile full-path="{root}" media-type="application/oebps-package+xml"/></rootfiles>
        </container>"#
    );
    let package = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="{version}">
          <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>测试 Book</dc:title></metadata>
          <manifest><item id="later" href="text/Later.xhtml" media-type="application/xhtml+xml"/>
            <item id="first" href="text/First%20chapter.xhtml" media-type="application/xhtml+xml"/></manifest>
          <spine><itemref idref="first"/><itemref idref="later"/></spine>
        </package>"#
    );
    let chapter = format!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml">
        <head><title>First Chapter</title><style>unused-css</style></head>
        <body><script>unused-script</script><p>{body}</p>
        <img src="https://example.invalid/pixel.png" alt="External illustration"/></body></html>"#
    );
    for (name, contents) in [
        ("META-INF/container.xml", container.as_str()),
        ("OPS/package.opf", package.as_str()),
        (
            "OPS/text/Later.xhtml",
            "<html><head><title>Later Chapter</title></head><body><p>Second marker</p></body></html>",
        ),
        ("OPS/text/First chapter.xhtml", chapter.as_str()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    if encrypted {
        zip.start_file("META-INF/encryption.xml", options).unwrap();
        zip.write_all(b"<encryption/>").unwrap();
    }
    zip.finish().unwrap();
}

fn run(path: &Path, explicit: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_toss"));
    if explicit {
        command.arg("view");
    }
    command.arg(path).output().unwrap()
}

#[test]
fn auto_and_view_read_epub_2_and_3_in_spine_order() {
    let root = scratch();
    for (filename, version) in [("测试书.EPUB", "2.0"), ("fixture.epub", "3.0")] {
        let path = root.path().join(filename);
        book(
            &path,
            version,
            "OPS/package.opf",
            "First <em>marker</em> &amp; text&nbsp;正文&#x1F642;&#32;&#x2003;end &custom;",
            false,
        );
        let initial = fs::read(&path).unwrap();
        let auto = run(&path, false);
        assert!(auto.status.success(), "{auto:?}");
        assert!(auto.stderr.is_empty(), "{auto:?}");
        let output = String::from_utf8(auto.stdout).unwrap();
        assert!(
            output.contains("First marker & text 正文🙂 end &custom;"),
            "{output}"
        );
        assert!(output.find("First Chapter").unwrap() < output.find("Later Chapter").unwrap());
        assert!(
            !output.contains("unused-") && !output.contains('\u{1b}'),
            "{output}"
        );
        let explicit = run(&path, true);
        assert!(explicit.status.success(), "{explicit:?}");
        assert_eq!(explicit.stdout, output.as_bytes());
        assert_eq!(fs::read(&path).unwrap(), initial);
    }
    #[cfg(feature = "content-detection")]
    {
        let renamed = root.path().join("spreadsheet.xlsx");
        fs::rename(root.path().join("fixture.epub"), &renamed).unwrap();
        let auto = run(&renamed, false);
        assert!(auto.status.success(), "{auto:?}");
        assert!(String::from_utf8_lossy(&auto.stdout).contains("First Chapter"));
    }
}

#[test]
fn refuses_encryption_and_out_of_container_paths() {
    let root = scratch();
    for (index, package, encrypted, code, diagnostic) in [
        (0, "OPS/package.opf", true, 3, "DRM-protected"),
        (
            1,
            "%2e%2e/OPS/package.opf",
            false,
            6,
            "invalid EPUB package path",
        ),
    ] {
        let path = root.path().join(format!("bad-{index}.epub"));
        book(&path, "3.0", package, "Text", encrypted);
        let result = run(&path, false);
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains(diagnostic));
    }
}

#[test]
fn rejects_excessive_expanded_chapter_data() {
    let root = scratch();
    let path = root.path().join("oversized.epub");
    book(
        &path,
        "3.0",
        "OPS/package.opf",
        &"a".repeat(2 * 1024 * 1024),
        false,
    );
    let result = run(&path, false);
    assert_eq!(result.status.code(), Some(6), "{result:?}");
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("size budget"));
}

#[test]
fn rejects_too_many_rendered_blocks() {
    let root = scratch();
    let path = root.path().join("blocks.epub");
    let markup = format!("</p>{}<p>", "<p>x</p>".repeat(65_536));
    book(&path, "3.0", "OPS/package.opf", &markup, false);
    let result = run(&path, false);
    assert_eq!(result.status.code(), Some(6), "{result:?}");
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("block budget"));
}

#[test]
fn epub_with_valid_uppercase_damaged_and_oversized_webp_exports_cleanly() {
    let root = scratch();
    let path = root.path().join("webp-book.epub");
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/image");
    let odd = fs::read(corpus.join("odd.webp")).unwrap();
    let animated = fs::read(corpus.join("animated.webp")).unwrap();
    let mut oversized = animated.clone();
    oversized[24..27].copy_from_slice(&39_999_u32.to_le_bytes()[..3]);

    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    zip.start_file(
        "mimetype",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let container = r#"<?xml version="1.0"?>
        <container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
          <rootfiles><rootfile full-path="OPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles>
        </container>"#;
    let package = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
          <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>WebP Book</dc:title></metadata>
          <manifest><item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
          <spine><itemref idref="ch1"/></spine>
        </package>"#;
    let chapter = r#"<html xmlns="http://www.w3.org/1999/xhtml">
        <head><title>WebP Chapter</title></head>
        <body>
          <p>Before pictures</p>
          <img src="../images/odd.webp" alt="Lossless"/>
          <img src="../images/ANIM.WEBP" alt="Animated"/>
          <img src="../images/broken.webp" alt="Broken"/>
          <img src="../images/huge.webp" alt="Oversized"/>
          <p>After pictures</p>
        </body></html>"#;
    for (name, bytes) in [
        ("META-INF/container.xml", container.as_bytes()),
        ("OPS/package.opf", package.as_bytes()),
        ("OPS/text/ch1.xhtml", chapter.as_bytes()),
        ("OPS/images/odd.webp", odd.as_slice()),
        ("OPS/images/ANIM.WEBP", animated.as_slice()),
        ("OPS/images/broken.webp", &odd[..16]),
        ("OPS/images/huge.webp", oversized.as_slice()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();

    let initial = fs::read(&path).unwrap();
    let auto = run(&path, false);
    assert!(auto.status.success(), "{auto:?}");
    assert!(auto.stderr.is_empty(), "{auto:?}");
    let text = String::from_utf8(auto.stdout).unwrap();
    assert!(text.contains("WebP Chapter"), "{text}");
    assert!(text.contains("Before pictures"), "{text}");
    assert!(text.contains("After pictures"), "{text}");
    assert_eq!(text.matches("[Image]").count(), 4, "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    assert_eq!(fs::read(&path).unwrap(), initial);
}
