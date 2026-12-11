use super::*;
use crate::backend::archive::{ArchiveInput, ExtractRequest, budget::ExtractionLimits};
#[test]
fn every_registered_format_enforces_actual_bytes_without_preflight() {
    let _serial = super::tests::exclusive();
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".sandbox-test/reliability-20261102/native");
    std::fs::create_dir_all(&root).unwrap();
    for name in [
        "simple.zip",
        "simple.7z",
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
        let result = Reader::extract(&ExtractRequest {
            input: ArchiveInput::single(path),
            output_root: directory.path().to_owned(),
            limits,
        });
        assert!(
            matches!(result, Err(ArchiveError::BudgetExceeded(_))),
            "{name}: {result:?}"
        );
        fn bytes(root: &Path) -> u64 {
            std::fs::read_dir(root)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    if entry.path().is_dir() {
                        bytes(&entry.path())
                    } else {
                        entry.metadata().unwrap().len()
                    }
                })
                .sum()
        }
        assert!(
            bytes(directory.path()) <= 1,
            "over-budget block reached disk: {name}"
        );
    }
}
