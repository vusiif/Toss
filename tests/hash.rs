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

#[test]
fn hash_supports_explicit_sha1_crc32_and_combined_digests_in_one_pass() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("abc.txt");
    std::fs::write(&sample, b"abc").unwrap();

    // Known NIST / IEEE 802.3 vectors for "abc".
    let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let sha1 = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let crc32 = "352441c2";

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_toss"))
            .arg("hash")
            .args(args)
            .arg(&sample)
            .output()
            .expect("toss runs")
    };

    let out = run(&["--sha1"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("sha1:{sha1}\n")
    );

    let out = run(&["--crc32"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("crc32:{crc32}\n")
    );

    let out = run(&["--crc32", "--sha1", "--sha256"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("sha256:{sha256} sha1:{sha1} crc32:{crc32}\n")
    );

    let dup = run(&["--sha1", "--sha1"]);
    assert_eq!(dup.status.code(), Some(2), "{dup:?}");
}
