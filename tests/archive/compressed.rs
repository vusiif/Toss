use super::{Path, Scratch, sample, stderr, toss};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

// Python lzma.compress(simple.tar) with the default single CRC64 block.
const SIMPLE_XZ: &[u8] = include_bytes!("../corpus/archive/valid/simple.tar.xz");
const SIMPLE_TAR: &[u8] = include_bytes!("../corpus/archive/valid/simple.tar");

#[test]
fn standalone_gzip_decompresses_automatically_explicitly_and_verifies() {
    let payload = b"2026-12-31 INFO standalone gzip payload\n".repeat(4096);
    let bytes = gzip(&payload);

    for (name, expected_name, explicit) in [
        ("server.log.gz", "server.log", false),
        ("dump.sql.GZ", "dump.sql", true),
        ("README.gz", "README", false),
    ] {
        let scratch = Scratch::new("gz-single");
        let path = scratch.path().join(name);
        std::fs::write(&path, &bytes).unwrap();

        let checked = toss(&[Path::new("test"), &path]);
        assert!(checked.status.success(), "{name}: {}", stderr(&checked));
        assert!(
            String::from_utf8_lossy(&checked.stdout).contains(&format!("{} bytes", payload.len()))
        );
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);

        let output = if explicit {
            toss(&[Path::new("extract"), &path])
        } else {
            toss(&[&path])
        };
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        assert_eq!(
            std::fs::read(scratch.path().join(expected_name)).unwrap(),
            payload
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn standalone_xz_decompresses_automatically_explicitly_and_verifies() {
    for (name, expected_name, explicit) in [
        ("payload.bin.xz", "payload.bin", false),
        ("dump.raw.XZ", "dump.raw", true),
    ] {
        let scratch = Scratch::new("xz-single");
        let path = scratch.path().join(name);
        std::fs::write(&path, SIMPLE_XZ).unwrap();

        let checked = toss(&[Path::new("test"), &path]);
        assert!(checked.status.success(), "{name}: {}", stderr(&checked));
        assert!(
            String::from_utf8_lossy(&checked.stdout)
                .contains(&format!("{} bytes", SIMPLE_TAR.len()))
        );
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);

        let output = if explicit {
            toss(&[Path::new("extract"), &path])
        } else {
            toss(&[&path])
        };
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        assert_eq!(
            std::fs::read(scratch.path().join(expected_name)).unwrap(),
            SIMPLE_TAR
        );
        assert_eq!(std::fs::read(&path).unwrap(), SIMPLE_XZ);
    }
}

#[test]
fn standalone_compressed_never_overwrites_an_existing_output_file() {
    let scratch = Scratch::new("gz-conflict");
    let path = scratch.path().join("notes.txt.gz");
    let existing = scratch.path().join("notes.txt");
    std::fs::write(&path, gzip(b"new content")).unwrap();
    std::fs::write(&existing, b"keep me").unwrap();

    let output = toss(&[&path]);
    assert!(!output.status.success(), "must refuse overwrite");
    assert!(
        stderr(&output).contains("already exists"),
        "{}",
        stderr(&output)
    );
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep me");
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 2);
}

#[test]
fn standalone_compressed_enforces_output_byte_caps_without_residue() {
    let scratch = Scratch::new("gz-limits");
    let path = scratch.path().join("data.bin.gz");
    let payload = b"0123456789";
    std::fs::write(&path, gzip(payload)).unwrap();

    let too_small = toss(&[
        Path::new("extract"),
        Path::new("--max-file-bytes"),
        Path::new("9"),
        &path,
    ]);
    assert!(!too_small.status.success());
    assert!(
        stderr(&too_small).contains("limit exceeded"),
        "{}",
        stderr(&too_small)
    );
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);

    let exact = toss(&[
        Path::new("extract"),
        Path::new("--max-total-bytes"),
        Path::new("10"),
        &path,
    ]);
    assert!(exact.status.success(), "{}", stderr(&exact));
    assert_eq!(
        std::fs::read(scratch.path().join("data.bin")).unwrap(),
        payload
    );
}

#[test]
fn standalone_gzip_rejects_corrupt_truncated_and_trailing_data() {
    let scratch = Scratch::new("gz-invalid");
    let path = scratch.path().join("bad.log.gz");
    let valid = gzip(b"hello world");
    let end = valid.len();
    let mut bad_crc = valid.clone();
    bad_crc[end - 8] ^= 1;
    let mut bad_size = valid.clone();
    bad_size[end - 4] ^= 1;

    for (label, bytes) in [
        ("not gzip", b"plain text".to_vec()),
        ("bad CRC", bad_crc),
        ("bad length", bad_size),
        ("truncated", valid[..end - 1].to_vec()),
        ("trailing garbage", [valid.as_slice(), b"junk"].concat()),
        ("one trailing byte", [valid.as_slice(), b"\x1f"].concat()),
        (
            "truncated second member",
            [valid.as_slice(), &valid[..end - 1]].concat(),
        ),
        ("bad second member", {
            let mut bytes = valid.repeat(2);
            bytes[2 * end - 8] ^= 1;
            bytes
        }),
    ] {
        std::fs::write(&path, bytes).unwrap();
        for verb in ["test", "extract"] {
            let output = toss(&[Path::new(verb), &path]);
            assert_eq!(
                output.status.code(),
                Some(6),
                "{verb} {label}: {}",
                stderr(&output)
            );
            assert_eq!(
                std::fs::read_dir(scratch.path()).unwrap().count(),
                1,
                "{verb}: {label}"
            );
        }
    }
}

#[test]
fn standalone_xz_rejects_corrupt_unchecked_and_oversized_dictionary_streams() {
    let scratch = Scratch::new("xz-invalid");
    let path = scratch.path().join("bad.bin.xz");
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
        ("unaligned padding", [SIMPLE_XZ, &[0, 0]].concat()),
        (
            "unaligned padding between streams",
            [SIMPLE_XZ, &[0, 0], SIMPLE_XZ].concat(),
        ),
        (
            "truncated second stream",
            [SIMPLE_XZ, &SIMPLE_XZ[..end - 1]].concat(),
        ),
        ("bad second stream", [SIMPLE_XZ, &flip(25)].concat()),
    ] {
        std::fs::write(&path, bytes).unwrap();
        for verb in ["test", "extract"] {
            let output = toss(&[Path::new(verb), &path]);
            assert_eq!(
                output.status.code(),
                Some(6),
                "{verb} {label}: {}",
                stderr(&output)
            );
            assert_eq!(
                std::fs::read_dir(scratch.path()).unwrap().count(),
                1,
                "{verb}: {label}"
            );
        }
    }

    // Aligned zero padding is accepted.
    let padded = scratch.path().join("padded.bin.xz");
    std::fs::write(&padded, [SIMPLE_XZ, &[0; 8]].concat()).unwrap();
    let ok = toss(&[&padded]);
    assert!(ok.status.success(), "{}", stderr(&ok));
    assert_eq!(
        std::fs::read(scratch.path().join("padded.bin")).unwrap(),
        SIMPLE_TAR
    );

    // Unchecked XZ and 128 MiB dictionary XZ stay refused.
    let unchecked = scratch.path().join("unchecked.bin.xz");
    std::fs::copy(
        sample(scratch.path(), "limits/unchecked.tar.xz"),
        &unchecked,
    )
    .unwrap();
    let res = toss(&[&unchecked]);
    assert_eq!(res.status.code(), Some(3), "{}", stderr(&res));

    let dict = scratch.path().join("dict.bin.xz");
    std::fs::copy(
        sample(scratch.path(), "limits/dictionary-128m.tar.xz"),
        &dict,
    )
    .unwrap();
    let res = toss(&[&dict]);
    assert!(!res.status.success());
    assert!(stderr(&res).contains("memory"), "{}", stderr(&res));
}

/// `cat a.gz b.gz` and `cat a.xz b.xz` are valid files of both formats.
#[test]
fn standalone_files_joined_from_several_streams_decompress_whole() {
    let empty = gzip(b"");
    let cases = [
        (
            "joined.log.gz",
            [gzip(b"first\n"), empty, gzip(b"second\n")].concat(),
            b"first\nsecond\n".to_vec(),
        ),
        ("joined.bin.xz", SIMPLE_XZ.repeat(2), SIMPLE_TAR.repeat(2)),
        (
            "padded.bin.xz",
            [SIMPLE_XZ, &[0; 4], SIMPLE_XZ, &[0; 8]].concat(),
            SIMPLE_TAR.repeat(2),
        ),
    ];
    for (name, bytes, expected) in cases {
        let scratch = Scratch::new("joined");
        let path = scratch.path().join(name);
        std::fs::write(&path, bytes).unwrap();

        let checked = toss(&[Path::new("test"), &path]);
        assert!(checked.status.success(), "{name}: {}", stderr(&checked));

        // The cap covers all the streams together, not each one.
        let cap = (expected.len() - 1).to_string();
        let refused = toss(&[
            Path::new("extract"),
            Path::new("--max-file-bytes"),
            Path::new(&cap),
            &path,
        ]);
        assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
        assert!(stderr(&refused).contains("limit exceeded"));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);

        let output = toss(&[&path]);
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        // Scripts and people read this path, so no `\\\\?\\` form on Windows.
        assert!(!String::from_utf8_lossy(&output.stdout).contains(r"\\?\"));
        assert_eq!(
            std::fs::read(path.with_extension("")).unwrap(),
            expected,
            "{name}"
        );
    }
}

#[test]
fn standalone_compressed_rejects_password_stdin() {
    let scratch = Scratch::new("gz-pw");
    let path = scratch.path().join("note.txt.gz");
    std::fs::write(&path, gzip(b"abc")).unwrap();

    for args in [
        [Path::new("extract"), Path::new("--password-stdin"), &path],
        [Path::new("test"), Path::new("--password-stdin"), &path],
    ] {
        let output = toss(&args);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}
