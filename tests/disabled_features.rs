//! Check disabled handlers through the CLI, with inputs that pass argument
//! parsing and path resolution even in a build without optional dependencies.

#![cfg(not(all(
    feature = "archive",
    feature = "epub",
    feature = "file-parts",
    feature = "hash"
)))]

use std::{fs, mem::DropGuard, process::Command};

fn check_disabled(name: &str, commands: &[&[&str]]) {
    let root = std::env::temp_dir().join(format!("toss-disabled-{}-{name}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _cleanup = DropGuard::new(&root, |path| {
        let _ = fs::remove_dir_all(path);
    });
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("book.epub"), b"sample").unwrap();
    fs::write(root.join("manifest.json"), b"{}").unwrap();
    fs::write(
        root.join("sample.zip"),
        include_bytes!("corpus/archive/valid/simple.zip"),
    )
    .unwrap();
    fs::write(root.join("note.log.gz"), [0x1f, 0x8b, 0x08, 0x00]).unwrap();

    for args in commands {
        let output = Command::new(env!("CARGO_BIN_EXE_toss"))
            .current_dir(&root)
            .args(*args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(3), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        assert!(!output.stderr.is_empty(), "{args:?}: missing diagnostic");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 5, "{args:?}");
    }
}

#[cfg(not(feature = "archive"))]
#[test]
fn disabled_archive_refuses_automatic_and_explicit_actions() {
    check_disabled(
        "archive",
        &[
            &["sample.zip"],
            &["list", "sample.zip"],
            &["test", "sample.zip"],
            &["extract", "sample.zip"],
            &["extract", "--max-total-bytes", "1", "sample.zip"],
            &["note.log.gz"],
            &["extract", "note.log.gz"],
            &["test", "note.log.gz"],
            &["folder"],
            &["pack", "folder"],
        ],
    );
}

#[cfg(not(feature = "epub"))]
#[test]
fn disabled_epub_refuses_automatic_and_explicit_viewing() {
    check_disabled("epub", &[&["book.epub"], &["view", "book.epub"]]);
}

#[cfg(not(feature = "file-parts"))]
#[test]
fn disabled_file_parts_refuses_split_and_join() {
    check_disabled(
        "parts",
        &[
            &["split", "sample.zip", "64", "parts"],
            &["join", "manifest.json", "joined.zip"],
        ],
    );
}

#[cfg(not(feature = "hash"))]
#[test]
fn disabled_hash_refuses_existing_files() {
    check_disabled("hash", &[&["hash", "sample.zip"]]);
}
