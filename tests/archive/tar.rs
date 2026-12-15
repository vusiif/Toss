use super::{Path, Scratch, stderr, toss};

/// Small ustar fixtures built in memory, independent of the host's tar tools.
fn member(tar: &mut Vec<u8>, name: &str, kind: u8, target: &str, data: &[u8]) {
    let mut header = [0_u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].fill(b'0');
    header[116..123].fill(b'0');
    header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[156] = kind;
    header[157..157 + target.len()].copy_from_slice(target.as_bytes());
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    checksum(&mut header);
    tar.extend_from_slice(&header);
    tar.extend_from_slice(data);
    tar.resize(tar.len().next_multiple_of(512), 0);
}

fn checksum(header: &mut [u8]) {
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().copied().map(u32::from).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

fn files_and_links() -> Vec<u8> {
    let mut tar = Vec::new();
    member(&mut tar, "docs/", b'5', "", b"");
    member(&mut tar, "docs/note", b'0', "", b"abc");
    // PAX explicitly permits a hard link to include a body.
    member(&mut tar, "PaxHeader", b'x', "", b"13 path=hard\n");
    member(&mut tar, "hard", b'1', "docs/note", b"abc");
    member(&mut tar, "soft", b'2', "docs/note", b"");
    tar
}

#[test]
fn list_recognizes_renamed_tar_and_keeps_links_distinct_from_files() {
    let scratch = Scratch::new("tar-list");
    let path = scratch.path().join("renamed.bin");
    let mut tar = files_and_links();
    member(&mut tar, "line\nbreak\t", b'0', "", b"");
    tar.extend_from_slice(&[0; 1024]);
    std::fs::write(&path, &tar).unwrap();

    let output = toss(&[Path::new("list"), &path]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        text.lines().skip(1).collect::<Vec<_>>(),
        [
            "dir\t0\t\"docs/\"",
            "file\t3\t\"docs/note\"",
            "other\t3\t\"hard\"",
            "other\t0\t\"soft\"",
            "file\t0\t\"line\\nbreak\\t\"",
        ]
    );
    assert_eq!(std::fs::read(&path).unwrap(), tar);
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn automatic_and_explicit_tar_extraction_skip_links_even_with_data() {
    let mut tar = files_and_links();
    tar.extend_from_slice(&[0; 1024]);
    for explicit in [false, true] {
        let scratch = Scratch::new("tar-extract");
        let path = scratch.path().join("sample.tar");
        std::fs::write(&path, &tar).unwrap();
        let output = if explicit {
            // The hard link's body must not double the regular-file budget.
            toss(&[
                Path::new("extract"),
                Path::new("--max-total-bytes"),
                Path::new("3"),
                &path,
            ])
        } else {
            toss(&[&path])
        };
        assert!(output.status.success(), "{}", stderr(&output));
        let root = scratch.path().join("sample");
        assert_eq!(std::fs::read(root.join("docs/note")).unwrap(), b"abc");
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn sparse_tar_lists_logical_size_but_does_not_expand_holes() {
    let scratch = Scratch::new("tar-sparse");
    let path = scratch.path().join("sparse.tar");
    let mut tar = Vec::new();
    member(&mut tar, "sparse", b'S', "", b"a");
    // Old GNU sparse header, one stored byte at offset 4095.
    tar[257..265].copy_from_slice(b"ustar  \0");
    tar[386..398].copy_from_slice(b"00000007777\0");
    tar[398..410].copy_from_slice(b"00000000001\0");
    tar[483..495].copy_from_slice(b"00000010000\0");
    checksum(&mut tar[..512]);
    tar.extend_from_slice(&[0; 1024]);
    std::fs::write(&path, tar).unwrap();
    let listing = toss(&[Path::new("list"), &path]);
    assert!(listing.status.success(), "{}", stderr(&listing));
    assert!(
        String::from_utf8(listing.stdout)
            .unwrap()
            .contains("file\t4096\t\"sparse\"")
    );
    let capped = toss(&[
        Path::new("extract"),
        Path::new("--max-file-bytes"),
        Path::new("100"),
        &path,
    ]);
    assert!(!capped.status.success());
    assert!(
        stderr(&capped).contains("declared file bytes"),
        "{}",
        stderr(&capped)
    );
    let output = toss(&[&path]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains("sparse TAR"));
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn tar_extraction_rejects_traversal_and_zero_blocks_without_leaving_output() {
    let scratch = Scratch::new("tar-reject");
    let path = scratch.path().join("invalid.tar");
    let mut tar = Vec::new();
    member(&mut tar, "first", b'0', "", b"a");
    member(&mut tar, "../escape", b'0', "", b"b");
    tar.extend_from_slice(&[0; 1024]);
    for bytes in [&tar[..], &[0_u8; 1024][..]] {
        std::fs::write(&path, bytes).unwrap();
        let output = toss(&[Path::new("extract"), &path]);
        assert!(!output.status.success(), "accepted {} bytes", bytes.len());
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}

#[test]
fn list_rejects_zero_blocks_and_bad_tar_checksums_without_partial_output() {
    let scratch = Scratch::new("tar-invalid");
    let path = scratch.path().join("invalid.tar");
    let mut tar = Vec::new();
    member(&mut tar, "first", b'0', "", b"");
    member(&mut tar, "second", b'0', "", b"");
    tar.extend_from_slice(&[0; 1024]);
    tar[512] ^= 1;
    for bytes in [&[0_u8; 1024][..], &tar[..], &tar[512..]] {
        std::fs::write(&path, bytes).unwrap();
        let output = toss(&[Path::new("list"), &path]);
        assert!(!output.status.success(), "accepted {} bytes", bytes.len());
        assert!(output.stdout.is_empty(), "{output:?}");
    }
}

#[test]
fn a_truncated_tar_payload_never_publishes_a_partial_file() {
    let scratch = Scratch::new("tar-truncated");
    let path = scratch.path().join("short.tar");
    let mut tar = Vec::new();
    member(&mut tar, "first", b'0', "", b"first");
    member(&mut tar, "last", b'0', "", b"last");
    tar.truncate(3 * 512 + 2);
    std::fs::write(&path, tar).unwrap();
    let output = toss(&[&path]);
    assert_eq!(output.status.code(), Some(6), "{}", stderr(&output));
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
}
