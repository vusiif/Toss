#![cfg(feature = "hash")]

use std::path::Path;
use std::process::Command;

#[test]
fn hash_prints_sha256_in_input_order_even_for_corrupt_files() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let output = Command::new(env!("CARGO_BIN_EXE_toss"))
        .arg("hash")
        .arg(fixtures.join("archive/corrupt/truncated.zip"))
        .arg(fixtures.join("image/truncated.png"))
        .output()
        .expect("toss runs");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).expect("ASCII SHA-256"),
        concat!(
            "0b818d4a3007b4a07938f2cb33bd3d04ce99925fb25c8762ef1765831883ad44\n",
            "88560348d1567cbe4fa73eeeeaca2f5ccc1bc72199b7d87ddea2198b54fc63bb\n",
        )
    );
}

#[test]
fn hash_rejects_directories_without_outputting_a_digest() {
    let output = Command::new(env!("CARGO_BIN_EXE_toss"))
        .arg("hash")
        .arg(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("toss runs");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a regular file"));
}
