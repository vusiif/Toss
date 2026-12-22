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
