//! Explicit inspection must never run the input's automatic action.

use std::path::Path;
use std::process::Command;

fn inspect(path: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_toss"))
        .arg("info")
        .arg(path)
        .output()
        .expect("toss runs")
}

#[test]
fn info_inspects_images_media_and_archives_without_opening_them() {
    // Invalid payloads would fail if routed to a decoder or extractor. Info
    // only needs metadata, including in a build with those handlers enabled.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    for path in [
        root.join("image/truncated.png"),
        root.join("media/truncated.mp4"),
        root.join("archive/corrupt/truncated.zip"),
    ] {
        let result = inspect(&path);
        assert!(result.status.success(), "{path:?}: {result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("Size"));
    }
}

#[test]
fn version_prints_the_package_version_on_stdout() {
    for flag in ["--version", "-V"] {
        let result = Command::new(env!("CARGO_BIN_EXE_toss"))
            .arg(flag)
            .output()
            .expect("toss runs");
        assert!(result.status.success(), "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        assert_eq!(
            String::from_utf8_lossy(&result.stdout).trim_end(),
            concat!("toss ", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn info_inspects_directory_without_creating_an_archive() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let result = inspect(&root.join("src"));
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("directory"));
}

#[test]
fn info_preserves_missing_path_exit_code() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-info-input-for-toss");
    let result = inspect(&path);
    assert_eq!(result.status.code(), Some(4), "{result:?}");
}

#[test]
fn info_reports_format_summaries_and_valid_json_across_supported_formats() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");

    // Images: PNG, JPEG, GIF, BMP, WebP (animated), ICO, TIFF
    for (rel, format, must_have_dims) in [
        ("image/odd.png", "PNG", true),
        ("image/block.jpg", "JPEG", true),
        ("image/small.gif", "GIF", true),
        ("image/odd.bmp", "BMP", true),
        ("image/animated.webp", "WebP", true),
        ("image/sizes.ico", "ICO", true),
        ("image/odd.tif", "TIFF", true),
    ] {
        let path = corpus.join(rel);
        let text_out = inspect(&path);
        assert!(text_out.status.success(), "{rel}: {text_out:?}");
        let text = String::from_utf8(text_out.stdout).unwrap();
        assert!(text.contains(format), "{rel}: missing {format}:\n{text}");
        if must_have_dims {
            assert!(text.contains("Dimensions"), "{rel}:\n{text}");
        }

        let json_out = Command::new(env!("CARGO_BIN_EXE_toss"))
            .args(["info", "--json"])
            .arg(&path)
            .output()
            .expect("toss runs");
        assert!(json_out.status.success(), "{rel}: {json_out:?}");
        assert!(json_out.stderr.is_empty(), "{rel}: {json_out:?}");
        let value: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
        assert_eq!(value["detected_type"], "image", "{rel}: {value}");
        assert_eq!(value["is_directory"], false);
        assert!(value["size"].as_u64().is_some());
        assert_eq!(value["details"]["format"], format, "{rel}: {value}");
        if must_have_dims {
            assert!(
                value["details"]["dimensions"]
                    .as_str()
                    .is_some_and(|d| d.contains('x')),
                "{rel}: {value}"
            );
        }
        if rel == "image/animated.webp" {
            assert_eq!(value["details"]["animated"], "yes", "{value}");
        }
        if rel == "image/sizes.ico" {
            assert!(value["details"]["images"].as_str().is_some(), "{value}");
        }
        if rel == "image/odd.tif" {
            assert_eq!(value["details"]["pages"], "1", "{value}");
        }
    }

    // Audio headers (WAV and FLAC)
    for (rel, format) in [("media/tone.wav", "WAV"), ("media/tone.flac", "FLAC")] {
        let path = corpus.join(rel);
        let json_out = Command::new(env!("CARGO_BIN_EXE_toss"))
            .args(["info", "--json"])
            .arg(&path)
            .output()
            .expect("toss runs");
        assert!(json_out.status.success(), "{rel}: {json_out:?}");
        let value: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
        assert_eq!(value["details"]["format"], format, "{rel}: {value}");
        assert!(
            value["details"]["sample_rate"]
                .as_str()
                .is_some_and(|s| s.ends_with("Hz")),
            "{rel}: {value}"
        );
        assert!(value["details"]["channels"].as_str().is_some(), "{value}");
    }

    // Archives (ZIP with EOCD entry count, 7z, TAR.XZ)
    let zip_out = Command::new(env!("CARGO_BIN_EXE_toss"))
        .args(["info", "--json"])
        .arg(corpus.join("archive/valid/simple.zip"))
        .output()
        .expect("toss runs");
    assert!(zip_out.status.success());
    let zip_val: serde_json::Value = serde_json::from_slice(&zip_out.stdout).unwrap();
    assert_eq!(zip_val["detected_type"], "archive");
    assert_eq!(zip_val["details"]["format"], "ZIP");
    assert!(
        zip_val["details"]["entries"].as_str().is_some(),
        "{zip_val}"
    );

    // PDF (encrypted fixture reports Format + Encryption when pdf feature is on)
    let pdf_out = Command::new(env!("CARGO_BIN_EXE_toss"))
        .args(["info", "--json"])
        .arg(corpus.join("pdf/aes-256.pdf"))
        .output()
        .expect("toss runs");
    assert!(pdf_out.status.success());
    let pdf_val: serde_json::Value = serde_json::from_slice(&pdf_out.stdout).unwrap();
    assert_eq!(pdf_val["detected_type"], "PDF");
    assert!(
        pdf_val["details"]["format"]
            .as_str()
            .is_some_and(|s| s.starts_with("PDF")),
        "{pdf_val}"
    );
    if cfg!(feature = "pdf") {
        assert_eq!(pdf_val["details"]["encryption"], "password-protected");
    }

    // Directory + corrupt files in a single multi-path `--json` invocation (NDJSON)
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let multi = Command::new(env!("CARGO_BIN_EXE_toss"))
        .args(["info", "--json"])
        .arg(&dir)
        .arg(corpus.join("image/truncated.png"))
        .arg(corpus.join("archive/corrupt/truncated.zip"))
        .output()
        .expect("toss runs");
    assert!(multi.status.success(), "{multi:?}");
    assert!(multi.stderr.is_empty(), "{multi:?}");
    let stdout = String::from_utf8(multi.stdout).unwrap();
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        3,
        "expected one JSON object per input:\n{stdout}"
    );
    let dir_val: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(dir_val["is_directory"], true);
    assert!(dir_val["size"].is_null());
    assert_eq!(dir_val["detected_type"], "directory");
    for line in &lines[1..] {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["is_directory"], false);
        assert!(v["details"].is_object());
    }
}

#[test]
fn info_json_reports_multipage_tiff_and_standalone_gzip() {
    let dir = tempfile::tempdir().unwrap();

    // Minimal valid 2-page little-endian classic TIFF (IFD0 -> IFD1 -> 0).
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II\x2a\0");
    tiff.extend_from_slice(&8_u32.to_le_bytes());
    // IFD 0 at offset 8: 2 entries (2+24+4 = 30 bytes -> next IFD at 38)
    tiff.extend_from_slice(&2_u16.to_le_bytes());
    // Tag 256 (ImageWidth) = 64 (LONG)
    tiff.extend_from_slice(&256_u16.to_le_bytes());
    tiff.extend_from_slice(&4_u16.to_le_bytes());
    tiff.extend_from_slice(&1_u32.to_le_bytes());
    tiff.extend_from_slice(&64_u32.to_le_bytes());
    // Tag 257 (ImageLength) = 32 (LONG)
    tiff.extend_from_slice(&257_u16.to_le_bytes());
    tiff.extend_from_slice(&4_u16.to_le_bytes());
    tiff.extend_from_slice(&1_u32.to_le_bytes());
    tiff.extend_from_slice(&32_u32.to_le_bytes());
    tiff.extend_from_slice(&38_u32.to_le_bytes());
    // IFD 1 at offset 38: 1 entry -> next IFD 0
    tiff.extend_from_slice(&1_u16.to_le_bytes());
    tiff.extend_from_slice(&256_u16.to_le_bytes());
    tiff.extend_from_slice(&4_u16.to_le_bytes());
    tiff.extend_from_slice(&1_u32.to_le_bytes());
    tiff.extend_from_slice(&64_u32.to_le_bytes());
    tiff.extend_from_slice(&0_u32.to_le_bytes());

    let tiff_path = dir.path().join("scan.tif");
    std::fs::write(&tiff_path, &tiff).unwrap();

    let gz_path = dir.path().join("server.log.gz");
    std::fs::write(&gz_path, [0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0, 3]).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_toss"))
        .args(["info", "--json"])
        .arg(&tiff_path)
        .arg(&gz_path)
        .output()
        .expect("toss runs");
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");

    let tiff_val: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(tiff_val["details"]["format"], "TIFF");
    assert_eq!(tiff_val["details"]["dimensions"], "64x32");
    assert_eq!(tiff_val["details"]["pages"], "2");

    let gz_val: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(gz_val["detected_type"], "compressed file");
    assert_eq!(gz_val["details"]["format"], "gzip");
}

#[cfg(target_os = "linux")]
#[test]
fn fifo_detection_never_waits_for_a_writer() {
    use std::os::unix::fs::symlink;

    // Bound each invocation so a blocking open fails the test instead of hanging CI.
    fn run(verb: Option<&str>, path: &Path) -> std::process::Output {
        let result = Command::new("timeout")
            .args(["5", env!("CARGO_BIN_EXE_toss")])
            .args(verb)
            .arg(path)
            .output()
            .expect("timeout runs toss");
        assert_ne!(
            result.status.code(),
            Some(124),
            "{verb:?} blocked on {path:?}"
        );
        result
    }

    let root = tempfile::tempdir().unwrap();
    let fifo = root.path().join("pending.log");
    let link = root.path().join("link.log");
    let csv = root.path().join("table.csv");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    symlink(&fifo, &link).unwrap();
    symlink(&fifo, &csv).unwrap();

    // A recognized extension must not dispatch the pipe to a file handler either.
    for path in [&fifo, &link, &csv] {
        for verb in [None, Some("info")] {
            let result = run(verb, path);
            assert!(result.status.success(), "{verb:?} {path:?}: {result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            assert!(String::from_utf8_lossy(&result.stdout).contains("Detected type: unknown"));
        }
        let result = run(Some("view"), path);
        assert_eq!(result.status.code(), Some(3), "{path:?}: {result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
    }

    // Symlinks to regular files still participate in header detection.
    let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/image/odd.png");
    let photo = root.path().join("photo.log");
    symlink(image, &photo).unwrap();
    let result = run(Some("info"), &photo);
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("Detected type: image"));
}
