use super::*;
use crate::backend::archive::{ArchiveInput, ExtractRequest, budget::ExtractionLimits};

#[test]
fn verification_enforces_member_and_payload_limits() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/archive/valid");
    let path = corpus.join("simple.tar");
    let limits = ExtractionLimits {
        entries: 1,
        total_bytes: 6,
        file_bytes: 6,
    };
    assert_eq!(Reader::verify(&path, None, limits).unwrap(), 1);
    for smaller in [
        ExtractionLimits {
            entries: 0,
            ..limits
        },
        ExtractionLimits {
            file_bytes: 5,
            ..limits
        },
        ExtractionLimits {
            total_bytes: 5,
            ..limits
        },
    ] {
        assert!(matches!(
            Reader::verify(&path, None, smaller),
            Err(ArchiveError::BudgetExceeded(_))
        ));
    }
}

#[test]
fn compressed_tar_can_use_the_limit_estimate_or_scan_for_an_exact_size() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/archive/valid/simple.tar.xz");
    let limits = ExtractionLimits::default();
    assert!(
        Reader::preflight(&path, None, limits, &|| true)
            .unwrap()
            .is_none()
    );
    let measured = Reader::preflight(&path, None, limits, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(measured.declared_bytes, 6);
    assert_eq!(measured.entries, 1);
    assert!(!measured.incomplete);
}

#[test]
fn compressed_tar_validates_the_trailer_even_when_preflight_stops_early() {
    use crate::backend::archive::types::CompressionMethod;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/archive/valid");
    encoder
        .write_all(&std::fs::read(corpus.join("simple.tar")).unwrap())
        .unwrap();
    encoder.write_all(&vec![0; 128 * 1024]).unwrap();
    // multiblock.tar.xz is simple.tar padded to 192 KiB in three 64 KiB
    // blocks. Its last two blocks are beyond the end of TAR.
    let xz = std::fs::read(corpus.join("multiblock.tar.xz")).unwrap();
    for (compression, mut bytes) in [
        (CompressionMethod::Gzip, encoder.finish().unwrap()),
        (CompressionMethod::Xz, xz),
    ] {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("truncated.bin");
        let output = scratch.path().join("staging");
        std::fs::create_dir(&output).unwrap();
        bytes.pop();
        std::fs::write(&path, bytes).unwrap();
        let probe = Reader::probe(&path).unwrap();
        assert_eq!(probe.format, ArchiveFormat::Tar);
        assert_eq!(probe.compression, compression);
        let limits = ExtractionLimits::default();
        assert!(
            Reader::preflight(&path, None, limits, &|| true)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            Reader::preflight(&path, None, limits, &|| false),
            Err(ArchiveError::CorruptArchive(_))
        ));
        let summary =
            Reader::summary_with_timeout(&path, None, limits, std::time::Duration::ZERO, &|| false)
                .unwrap()
                .unwrap();
        assert!(summary.incomplete);
        let result = Reader::extract(&ExtractRequest {
            password: None,
            input: ArchiveInput::single(path),
            output_root: output,
            limits,
        });
        assert!(
            matches!(result, Err(ArchiveError::CorruptArchive(_))),
            "{result:?}"
        );
    }
}

#[test]
fn partial_preflight_never_reports_a_complete_space_estimate() {
    use crate::backend::archive::budget::space_required;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/archive/valid/simple.zip");
    let summary = Reader::summary_with_timeout(
        &path,
        None,
        ExtractionLimits::default(),
        std::time::Duration::ZERO,
        &|| false,
    )
    .unwrap()
    .unwrap();
    assert!(summary.incomplete);
    assert_eq!(summary.entries, 1);
    assert_eq!(space_required(summary, 4096, 0), None);
    let complete = Reader::preflight(&path, None, ExtractionLimits::default(), &|| {
        panic!("ZIP needs no early query")
    })
    .unwrap()
    .unwrap();
    assert!(!complete.incomplete);
    assert!(complete.entries > summary.entries);
}

#[test]
fn preflight_counts_links_without_charging_their_payload_as_file_bytes() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/archive/security/symlink.zip");
    let limits = ExtractionLimits {
        entries: 2,
        file_bytes: 5,
        total_bytes: 5,
    };
    let summary = Reader::preflight(&path, None, limits, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(summary.entries, 2);
    assert_eq!(summary.regular_files, 1);
    assert_eq!(summary.declared_bytes, 5);
    assert_eq!(summary.unknown_sizes, 0);

    assert!(matches!(
        Reader::preflight(
            &path,
            None,
            ExtractionLimits {
                entries: 1,
                ..limits
            },
            &|| false,
        ),
        Err(ArchiveError::BudgetExceeded(_))
    ));
}

#[test]
fn every_registered_format_checks_declared_and_actual_bytes_independently() {
    use crate::backend::archive::budget::ExtractionBudget;
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".sandbox-test/reliability-20261102/native");
    std::fs::create_dir_all(&root).unwrap();
    for name in [
        "simple.zip",
        "simple.7z",
        "simple.tar",
        "simple.tar.xz",
        "simple-rar4.rar",
        "simple-rar5.rar",
    ] {
        let directory = tempfile::tempdir_in(&root).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/archive/valid")
            .join(name);
        let limits = ExtractionLimits {
            total_bytes: 1,
            file_bytes: 1,
            entries: 100_000,
        };
        // Exercise the streaming guard directly so an earlier header
        // rejection cannot conceal a missing check before the write.
        let mut reader = Reader::from_path(&path, None, limits.total_bytes).unwrap();
        let mut budget = ExtractionBudget::new(limits);
        let mut buffer = [0; 4096];
        let mut sent = 0;
        let (err, blocked) = loop {
            let entry = reader
                .next_header("extract")
                .unwrap()
                .expect("nonempty payload");
            let member = reader.describe_entry(entry);
            budget.member().unwrap();
            if let Err(err) = reader.stream_member("extract", &mut budget, &mut buffer, |data| {
                sent += data.len();
                Ok(())
            }) {
                break (err, member.path);
            }
        };
        assert!(
            matches!(err, ArchiveError::BudgetExceeded(_)),
            "{name}: {err:?}"
        );
        assert!(sent <= 1, "over-budget block reached the sink: {name}");

        let result = Reader::extract(&ExtractRequest {
            password: None,
            input: ArchiveInput::single(path),
            output_root: directory.path().to_owned(),
            limits,
        });
        assert!(
            matches!(&result, Err(ArchiveError::BudgetExceeded(reason)) if reason.contains("declared file bytes")),
            "{name}: {result:?}"
        );
        // Earlier empty files are allowed in staging. The rejected member
        // itself must never be opened, even as an empty placeholder.
        assert!(
            !directory.path().join(&blocked).exists(),
            "{name}: {blocked:?}"
        );
    }
}
