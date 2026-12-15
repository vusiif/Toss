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
    let checked = toss(&[Path::new("test"), &path]);
    assert_eq!(checked.status.code(), Some(3), "{}", stderr(&checked));
    assert!(checked.stdout.is_empty());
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

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn utf8_ustar_names_survive_listing_and_extraction_with_or_without_gzip() {
    let mut tar = Vec::new();
    let name = "内部/报告.txt";
    member(&mut tar, name, b'0', "", b"hello");
    tar.extend_from_slice(&[0; 1024]);
    for (file, bytes) in [("test.tgz", gzip(&tar)), ("test.tar", tar)] {
        let scratch = Scratch::new("tar-utf8");
        let path = scratch.path().join(file);
        std::fs::write(&path, bytes).unwrap();
        let listing = toss(&[Path::new("list"), &path]);
        assert!(listing.status.success(), "{}", stderr(&listing));
        assert!(String::from_utf8(listing.stdout).unwrap().contains(name));
        let checked = toss(&[Path::new("test"), &path]);
        assert!(checked.status.success(), "{}", stderr(&checked));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
        let output = toss(&[&path]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            std::fs::read(scratch.path().join("test").join(name)).unwrap(),
            b"hello"
        );
    }
}

#[test]
fn gzip_tar_lists_and_extracts_under_the_base_name() {
    let mut tar = Vec::new();
    let data = vec![b'a'; 128 * 1024 + 1];
    member(&mut tar, "docs/note", b'0', "", &data);
    tar.extend_from_slice(&[0; 1024]);
    let bytes = gzip(&tar);
    for name in [
        "report.v1.tar.gz",
        "report.v1.TaR.GZ",
        "report.v1.tgz",
        "report.v1.TGZ",
        "report.v1.bin",
    ] {
        let scratch = Scratch::new("tgz-name");
        let path = scratch.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        let listing = toss(&[Path::new("list"), &path]);
        assert!(listing.status.success(), "{name}: {}", stderr(&listing));
        let rows = String::from_utf8(listing.stdout).unwrap();
        assert_eq!(rows.lines().nth(1), Some("file\t131073\t\"docs/note\""));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
        let output = if name.ends_with(".bin") {
            toss(&[Path::new("extract"), &path])
        } else {
            toss(&[&path])
        };
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        assert_eq!(
            std::fs::read(scratch.path().join("report.v1/docs/note")).unwrap(),
            data
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn gzip_tar_checks_the_entire_stream_before_publishing_anything() {
    let scratch = Scratch::new("tgz-invalid");
    let path = scratch.path().join("invalid.tar.gz");
    let mut tar = Vec::new();
    member(&mut tar, "first", b'0', "", b"abc");
    // TAR ends before the decoder reaches the gzip trailer, even with read-ahead.
    tar.resize(256 * 1024, 0);
    let valid = gzip(&tar);
    std::fs::write(&path, &valid).unwrap();
    let control = toss(&[Path::new("list"), &path]);
    assert!(control.status.success(), "{}", stderr(&control));
    let end = valid.len();
    let mut crc = valid.clone();
    crc[end - 8] ^= 1;
    let mut size = valid.clone();
    size[end - 4] ^= 1;
    let mut hidden = tar[..4096].to_vec();
    hidden[3072] = 1;
    for (label, bytes) in [
        ("not tar", gzip(b"plain text")),
        ("hidden data after TAR end", gzip(&hidden)),
        ("nested gzip", gzip(&valid)),
        ("bad CRC", crc),
        ("bad length", size),
        ("truncated", valid[..end - 1].to_vec()),
        ("trailing garbage", [valid.as_slice(), b"junk"].concat()),
        ("second gzip member", valid.repeat(2)),
    ] {
        std::fs::write(&path, bytes).unwrap();
        for verb in ["list", "test", "extract"] {
            let output = toss(&[Path::new(verb), &path]);
            assert!(!output.status.success(), "{verb} accepted {label}");
            if verb != "extract" {
                assert!(output.stdout.is_empty(), "partial {verb} for {label}");
            }
            assert_eq!(
                std::fs::read_dir(scratch.path()).unwrap().count(),
                1,
                "{verb}: {label}"
            );
        }
    }
}

#[test]
fn gzip_tar_keeps_path_and_declared_size_checks() {
    let scratch = Scratch::new("tgz-policy");
    let path = scratch.path().join("sample.tgz");
    let mut tar = Vec::new();
    member(&mut tar, "first", b'0', "", b"abc");
    member(&mut tar, "../escape", b'0', "", b"def");
    tar.extend_from_slice(&[0; 1024]);
    std::fs::write(&path, gzip(&tar)).unwrap();
    let limited = toss(&[
        Path::new("extract"),
        Path::new("--max-total-bytes"),
        Path::new("5"),
        &path,
    ]);
    assert!(!limited.status.success());
    assert!(
        stderr(&limited).contains("declared total bytes"),
        "{}",
        stderr(&limited)
    );
    let output = toss(&[&path]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("escape the output directory"),
        "{}",
        stderr(&output)
    );
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
}

// Python lzma.compress(simple.tar) with the default single CRC64 block.
const SIMPLE_XZ: &[u8] = include_bytes!("../corpus/archive/valid/simple.tar.xz");

#[test]
fn xz_tar_lists_and_extracts_under_the_base_name() {
    for name in [
        "report.v1.tar.xz",
        "report.v1.TaR.XZ",
        "report.v1.txz",
        "report.v1.TXZ",
        "report.v1.bin",
    ] {
        let scratch = Scratch::new("txz-name");
        let path = scratch.path().join(name);
        std::fs::write(&path, SIMPLE_XZ).unwrap();
        let listing = toss(&[Path::new("list"), &path]);
        assert!(listing.status.success(), "{name}: {}", stderr(&listing));
        let rows = String::from_utf8(listing.stdout).unwrap();
        assert_eq!(rows.lines().nth(1), Some("file\t6\t\"docs/note.txt\""));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
        let output = if name.ends_with(".bin") {
            toss(&[Path::new("extract"), &path])
        } else {
            toss(&[&path])
        };
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        assert_eq!(
            std::fs::read(scratch.path().join("report.v1/docs/note.txt")).unwrap(),
            b"hello\n"
        );
        assert_eq!(std::fs::read(&path).unwrap(), SIMPLE_XZ);
    }
}

#[test]
fn xz_tar_checks_the_block_index_and_footer_before_publishing() {
    let scratch = Scratch::new("txz-invalid");
    let path = scratch.path().join("invalid.tar.xz");
    // The 12-byte index and 12-byte footer follow the block's CRC64.
    let end = SIMPLE_XZ.len();
    let flip = |offset: usize| {
        let mut bytes = SIMPLE_XZ.to_vec();
        bytes[end - offset] ^= 1;
        bytes
    };
    for (label, bytes) in [
        ("block CRC64", flip(25)),
        ("index CRC32", flip(13)),
        ("footer CRC32", flip(12)),
        ("truncated", SIMPLE_XZ[..end - 1].to_vec()),
        ("trailing garbage", [SIMPLE_XZ, b"junk"].concat()),
        ("unaligned stream padding", [SIMPLE_XZ, &[0, 0]].concat()),
        ("second XZ stream", SIMPLE_XZ.repeat(2)),
    ] {
        std::fs::write(&path, bytes).unwrap();
        for verb in ["list", "test", "extract"] {
            let output = toss(&[Path::new(verb), &path]);
            assert_eq!(
                output.status.code(),
                Some(6),
                "{verb} {label}: {}",
                stderr(&output)
            );
            assert!(output.stdout.is_empty(), "partial {verb} for {label}");
            assert_eq!(
                std::fs::read_dir(scratch.path()).unwrap().count(),
                1,
                "{verb}: {label}"
            );
        }
    }
}

#[test]
fn xz_tar_accepts_aligned_padding_but_requires_a_payload_check() {
    let scratch = Scratch::new("txz-check");
    let unchecked = super::sample(scratch.path(), "limits/unchecked.tar.xz");
    for verb in ["list", "test", "extract"] {
        let result = toss(&[Path::new(verb), &unchecked]);
        assert_eq!(result.status.code(), Some(3), "{}", stderr(&result));
        assert!(result.stdout.is_empty());
    }
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    let path = scratch.path().join("padded.tar.xz");
    std::fs::write(&path, [SIMPLE_XZ, &[0; 8]].concat()).unwrap();
    let result = toss(&[&path]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(
        std::fs::read(scratch.path().join("padded/docs/note.txt")).unwrap(),
        b"hello\n"
    );
}

#[test]
fn xz_tar_rejects_an_oversized_dictionary_even_for_a_tiny_payload() {
    // Same bytes as simple.tar.xz except LZMA2 property 30 (128 MiB)
    // at offset 16 and the recomputed block header CRC32 at 20..24.
    let scratch = Scratch::new("txz-memory");
    let path = super::sample(scratch.path(), "limits/dictionary-128m.tar.xz");
    for verb in ["list", "test", "extract"] {
        let output = toss(&[Path::new(verb), &path]);
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("memory"),
            "{verb}: {}",
            stderr(&output)
        );
        assert!(output.stdout.is_empty());
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}
