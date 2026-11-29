#![cfg(all(
    feature = "file-parts",
    any(windows, target_os = "linux", target_os = "macos")
))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch() -> tempfile::TempDir {
    let root = std::env::var_os("TOSS_FILE_PARTS_TEST_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".sandbox-test/file-parts")
        });
    fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}

fn run(work: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_toss"))
        .current_dir(work)
        .args(args)
        .output()
        .unwrap()
}

fn assert_success(output: Output) {
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn splits_and_rejoins_multiple_buffers_and_an_empty_file() {
    let root = scratch();
    let work = root.path();
    let data: Vec<_> = (0..150_037).map(|index| (index % 251) as u8).collect();
    fs::write(work.join("原始 数据.bin"), &data).unwrap();
    assert_success(run(work, &["split", "原始 数据.bin", "70001", "pieces"]));
    assert_eq!(
        fs::metadata(work.join("pieces/part-000001")).unwrap().len(),
        70_001
    );
    assert_eq!(
        fs::metadata(work.join("pieces/part-000003")).unwrap().len(),
        10_035
    );
    assert_success(run(work, &["join", "pieces/manifest.json", "restored.bin"]));
    assert_eq!(fs::read(work.join("restored.bin")).unwrap(), data);
    assert_eq!(fs::read(work.join("原始 数据.bin")).unwrap(), data);

    fs::write(work.join("empty.bin"), []).unwrap();
    assert_success(run(work, &["split", "empty.bin", "8", "empty-pieces"]));
    assert_eq!(fs::read_dir(work.join("empty-pieces")).unwrap().count(), 1);
    assert_success(run(
        work,
        &["join", "empty-pieces/manifest.json", "empty-restored.bin"],
    ));
    assert_eq!(
        fs::metadata(work.join("empty-restored.bin")).unwrap().len(),
        0
    );
}

#[test]
fn bad_missing_or_reordered_parts_leave_no_output() {
    let root = scratch();
    let work = root.path();
    fs::write(work.join("sample"), b"abcdefgh").unwrap();
    assert_success(run(work, &["split", "sample", "4", "pieces"]));
    let first = work.join("pieces/part-000001");
    let second = work.join("pieces/part-000002");

    fs::write(&first, b"abc").unwrap();
    let output = run(work, &["join", "pieces/manifest.json", "joined"]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("part size"));

    fs::write(&first, b"efgh").unwrap();
    fs::write(&second, b"abcd").unwrap();
    let output = run(work, &["join", "pieces/manifest.json", "joined"]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("SHA-256"));
    fs::write(&first, b"abcd").unwrap();
    fs::remove_file(&second).unwrap();
    let output = run(work, &["join", "pieces/manifest.json", "joined"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");

    assert!(!work.join("joined").exists());
    assert!(!fs::read_dir(work).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".toss-join-")
    }));
}

#[test]
fn refuses_existing_destinations_and_checks_its_part_limit() {
    let root = scratch();
    let work = root.path();
    fs::write(work.join("sample"), vec![b'a'; 10_001]).unwrap();
    assert_eq!(
        run(work, &["split", "sample", "1", "too-many"])
            .status
            .code(),
        Some(2)
    );
    assert!(!work.join("too-many").exists());
    assert_eq!(
        run(work, &["split", "sample", "0", "zero"]).status.code(),
        Some(2)
    );
    assert_success(run(work, &["split", "sample", "12000", "pieces"]));
    assert_eq!(
        run(work, &["split", "sample", "12000", "pieces"])
            .status
            .code(),
        Some(1)
    );
    fs::write(work.join("joined"), b"keep").unwrap();
    assert_eq!(
        run(work, &["join", "pieces/manifest.json", "joined"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read(work.join("joined")).unwrap(), b"keep");
}

#[test]
fn concurrent_joins_publish_at_most_one_file() {
    let root = scratch();
    let work = root.path();
    let data = vec![42; 512 * 1024];
    fs::write(work.join("sample"), &data).unwrap();
    assert_success(run(work, &["split", "sample", "262144", "pieces"]));
    let child = || {
        Command::new(env!("CARGO_BIN_EXE_toss"))
            .current_dir(work)
            .args(["join", "pieces/manifest.json", "joined"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut first = child();
    let mut second = child();
    let mut codes = [first.wait().unwrap().code(), second.wait().unwrap().code()];
    codes.sort_unstable();
    assert_eq!(codes, [Some(0), Some(1)]);
    assert_eq!(fs::read(work.join("joined")).unwrap(), data);
}

#[test]
fn rejects_an_inconsistent_manifest_before_writing_output() {
    let root = scratch();
    let work = root.path();
    fs::write(
        work.join("manifest.json"),
        br#"{"version":1,"total_bytes":1,"part_bytes":0,"sha256":[]}"#,
    )
    .unwrap();
    let output = run(work, &["join", "manifest.json", "joined"]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(!work.join("joined").exists());
}

#[cfg(unix)]
#[test]
fn refuses_symbolic_links_to_part_files() {
    let root = scratch();
    let work = root.path();
    fs::write(work.join("sample"), b"abcd").unwrap();
    assert_success(run(work, &["split", "sample", "4", "pieces"]));
    let part = work.join("pieces/part-000001");
    fs::remove_file(&part).unwrap();
    std::os::unix::fs::symlink(work.join("sample"), part).unwrap();
    let output = run(work, &["join", "pieces/manifest.json", "joined"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!work.join("joined").exists());
}
