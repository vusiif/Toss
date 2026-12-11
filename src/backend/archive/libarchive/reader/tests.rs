use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use super::{Reader, live};
use crate::backend::archive::types::ArchiveFormat;

/// Serialises the tests that construct a `Reader`.
///
/// **Every test in this module must call [`exclusive`] first**, including
/// those that never look at [`live`]. The counter is process-wide and
/// `Reader::new` bumps it, so a `probe` test running alongside a cleanup
/// test is enough for the latter to see a reader it did not create.
///
/// Rust runs tests on threads, which is why this failed on Linux and
/// passed on Windows: the overlap is a matter of timing, and a
/// timing-dependent assertion is no assertion at all.
static GUARD: Mutex<()> = Mutex::new(());

pub(super) fn exclusive() -> MutexGuard<'static, ()> {
    GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn manifest(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// An archive that really opens, and a file that really refuses to.
const READABLE: &str = "third_party/libarchive/contrib/oss-fuzz/corpus.zip";
const NOT_AN_ARCHIVE: &str = "Cargo.toml";

#[test]
fn a_reader_is_released_after_a_successful_open() {
    let _serial = exclusive();
    assert_eq!(live(), 0, "a previous test leaked a reader");

    {
        let mut reader = Reader::new().expect("libarchive allocates");
        assert_eq!(live(), 1);

        reader.register(ArchiveFormat::Zip);
        reader
            .open(&manifest(READABLE))
            .expect("a real archive opens");
    }

    assert_eq!(live(), 0, "the success path must release the reader");
}

#[test]
fn a_reader_is_released_after_a_failed_open() {
    let _serial = exclusive();
    assert_eq!(live(), 0, "a previous test leaked a reader");

    {
        let mut reader = Reader::new().expect("libarchive allocates");
        assert_eq!(live(), 1);

        reader.register(ArchiveFormat::Zip);
        let err = reader
            .open(&manifest(NOT_AN_ARCHIVE))
            .expect_err("a plain file is not an archive");

        // The container was never recognised, so this is "unsupported",
        // not "corrupt" — the two must stay apart for routing (§42).
        assert!(
            matches!(
                err,
                crate::backend::archive::ArchiveError::UnsupportedFormat
            ),
            "expected a refusal to recognise the format, got {err:?}"
        );
    }

    assert_eq!(live(), 0, "the failure path must release the reader too");
}

#[test]
fn a_reader_refuses_a_path_it_cannot_open_without_panic() {
    let _serial = exclusive();
    let mut reader = Reader::new().expect("libarchive allocates");
    reader.register(ArchiveFormat::Zip);

    let err = reader
        .open(&manifest("no-such-file-for-the-reader"))
        .expect_err("the file does not exist");
    assert!(
        matches!(
            err,
            crate::backend::archive::ArchiveError::BackendFailure(_)
        ),
        "got {err:?}"
    );
}

fn corpus(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join("archive")
        .join(relative)
}

// ---- §45 step 5: probe and list ----

#[test]
fn probe_identifies_every_container_v01_claims_to_read() {
    let _serial = exclusive();
    // §18.1 names ZIP, 7z and the RAR family; RAR4 and RAR5 are one
    // format here even though libarchive reports two codes (§6).
    let cases = [
        ("valid/simple.zip", ArchiveFormat::Zip),
        ("valid/simple.7z", ArchiveFormat::SevenZip),
        ("valid/simple-rar4.rar", ArchiveFormat::Rar),
        ("valid/simple-rar5.rar", ArchiveFormat::Rar),
    ];

    for (name, expected) in cases {
        let probe = Reader::probe(&corpus(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(
            probe.format, expected,
            "{name} was read as the wrong format"
        );
    }
}

#[test]
fn list_reports_every_member_with_a_usable_name() {
    let _serial = exclusive();
    for name in [
        "valid/simple.zip",
        "valid/simple.7z",
        "valid/simple-rar4.rar",
        "valid/simple-rar5.rar",
    ] {
        let entries = Reader::list(&corpus(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert!(!entries.is_empty(), "{name} listed nothing");

        for entry in &entries {
            assert!(
                !entry.path.as_os_str().is_empty(),
                "{name} produced a member with no name"
            );
        }
    }
}

#[test]
fn list_keeps_non_ascii_entry_names_intact() {
    let _serial = exclusive();
    // The names are whatever the archive recorded; converting them
    // through `str` on the way out is exactly what must not happen (§22).
    let entries = Reader::list(&corpus("unicode/utf8-paths.zip")).expect("the archive lists");

    assert!(!entries.is_empty());
    let any_non_ascii = entries
        .iter()
        .any(|entry| !entry.path.to_string_lossy().is_ascii());
    assert!(
        any_non_ascii,
        "expected at least one non-ASCII member, got: {:?}",
        entries.iter().map(|e| &e.path).collect::<Vec<_>>()
    );
}

#[test]
fn a_malformed_archive_is_reported_as_corrupt_rather_than_as_a_refusal() {
    let _serial = exclusive();
    // §42: "recognised but invalid" is a different statement from
    // "unsupported", and routing must be able to tell them apart.
    for name in ["corrupt/malformed.zip", "corrupt/malformed.7z"] {
        let err = Reader::list(&corpus(name)).expect_err("the sample is damaged");

        assert!(
            matches!(
                err,
                crate::backend::archive::ArchiveError::CorruptArchive(_)
            ),
            "{name} should read as corrupt, got {err:?}"
        );
    }
}

#[test]
fn a_file_that_is_not_an_archive_at_all_is_unsupported_not_corrupt() {
    let _serial = exclusive();
    let err = Reader::probe(&manifest(NOT_AN_ARCHIVE)).expect_err("Cargo.toml is not an archive");

    assert!(
        matches!(
            err,
            crate::backend::archive::ArchiveError::UnsupportedFormat
        ),
        "got {err:?}"
    );
}

// ---- §45 step 6: safe extraction ----

use crate::backend::archive::{ArchiveError, ArchiveInput, ExtractRequest, ExtractResult};

/// A scratch directory that cleans itself up, so a failing test does not
/// leave extraction output behind for the next run to trip over.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("toss-extract-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn request(archive: &str, output_root: &Path) -> ExtractRequest {
    ExtractRequest {
        input: ArchiveInput::single(corpus(archive)),
        output_root: output_root.to_path_buf(),
        limits: Default::default(),
    }
}

/// Build a stored (uncompressed) ZIP whose members are all empty.
///
/// Empty members keep the CRC at zero, which is correct rather than
/// approximate, so no checksum code is needed to make a hostile archive
/// that libarchive will accept. The point is to control the *names*:
/// §29 asks for a traversal regression, and the only honest way to test
/// one is to attack with a real archive.
fn stored_zip(names: &[&str]) -> Vec<u8> {
    let mut local = Vec::new();
    let mut central = Vec::new();

    for name in names {
        let offset = local.len() as u32;
        let bytes = name.as_bytes();

        local.extend_from_slice(&0x04034b50_u32.to_le_bytes());
        local.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        local.extend_from_slice(&0_u16.to_le_bytes()); // flags
        local.extend_from_slice(&0_u16.to_le_bytes()); // method: stored
        local.extend_from_slice(&0_u16.to_le_bytes()); // time
        local.extend_from_slice(&0_u16.to_le_bytes()); // date
        local.extend_from_slice(&0_u32.to_le_bytes()); // crc32 of empty = 0
        local.extend_from_slice(&0_u32.to_le_bytes()); // compressed
        local.extend_from_slice(&0_u32.to_le_bytes()); // uncompressed
        local.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0_u16.to_le_bytes()); // extra length
        local.extend_from_slice(bytes);

        central.extend_from_slice(&0x02014b50_u32.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0_u16.to_le_bytes()); // flags
        central.extend_from_slice(&0_u16.to_le_bytes()); // method
        central.extend_from_slice(&0_u16.to_le_bytes()); // time
        central.extend_from_slice(&0_u16.to_le_bytes()); // date
        central.extend_from_slice(&0_u32.to_le_bytes()); // crc32
        central.extend_from_slice(&0_u32.to_le_bytes()); // compressed
        central.extend_from_slice(&0_u32.to_le_bytes()); // uncompressed
        central.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes()); // extra
        central.extend_from_slice(&0_u16.to_le_bytes()); // comment
        central.extend_from_slice(&0_u16.to_le_bytes()); // disk
        central.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(bytes);
    }

    let mut zip = local;
    let central_offset = zip.len() as u32;
    zip.extend_from_slice(&central);
    let central_size = central.len() as u32;

    zip.extend_from_slice(&0x06054b50_u32.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes()); // disk number
    zip.extend_from_slice(&0_u16.to_le_bytes()); // central directory disk
    zip.extend_from_slice(&(names.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(names.len() as u16).to_le_bytes());
    zip.extend_from_slice(&central_size.to_le_bytes());
    zip.extend_from_slice(&central_offset.to_le_bytes());
    zip.extend_from_slice(&0_u16.to_le_bytes()); // comment length

    zip
}

#[test]
fn nested_members_without_directory_headers_share_the_prepared_parent() {
    let _serial = exclusive();
    let scratch = Scratch::new("cached-parent");
    let archive = scratch.path().join("fixture.zip");
    let output_root = scratch.path().join("output");
    let names = ["folder/deep/first.txt", "folder/deep/second.txt"];
    std::fs::write(&archive, stored_zip(&names)).unwrap();
    std::fs::create_dir(&output_root).unwrap();
    let result = Reader::extract(&ExtractRequest {
        input: ArchiveInput::single(archive),
        output_root: output_root.clone(),
        limits: Default::default(),
    })
    .unwrap();
    assert_eq!(result.entries, 2);
    assert!(
        names
            .into_iter()
            .all(|name| output_root.join(name).is_file())
    );
}

#[test]
fn extraction_writes_every_member_the_archive_advertised() {
    let _serial = exclusive();
    let scratch = Scratch::new("round-trip");

    let listed = Reader::list(&corpus("valid/simple.zip")).expect("lists");
    assert!(!listed.is_empty());

    let result = Reader::extract(&request("valid/simple.zip", scratch.path()))
        .expect("a valid archive extracts");

    assert_eq!(result.entries as usize, listed.len());
    assert!(result.bytes_written > 0, "nothing was written");

    for entry in &listed {
        let written = scratch.path().join(&entry.path);
        if entry.is_dir {
            assert!(written.is_dir(), "{} was not created", entry.path.display());
        } else {
            let size = std::fs::metadata(&written)
                .unwrap_or_else(|err| panic!("{}: {err}", entry.path.display()))
                .len();
            assert_eq!(
                Some(size),
                entry.size,
                "{} was written with the wrong size",
                entry.path.display()
            );
        }
    }
}

#[test]
fn extracting_again_refuses_to_overwrite_what_is_already_there() {
    let _serial = exclusive();
    let scratch = Scratch::new("conflict");

    Reader::extract(&request("valid/simple.zip", scratch.path()))
        .expect("the first extraction succeeds");

    // §22/§27: a second pass must not quietly replace files the user
    // might have edited between the two.
    let err = Reader::extract(&request("valid/simple.zip", scratch.path()))
        .expect_err("the destination is already populated");

    assert!(
        matches!(
            err,
            crate::backend::archive::ArchiveError::OutputConflict(_)
        ),
        "got {err:?}"
    );
}

#[test]
fn links_are_counted_rather_than_restored() {
    let _serial = exclusive();
    let scratch = Scratch::new("symlink");

    let result = Reader::extract(&request("security/symlink.zip", scratch.path()))
        .expect("the archive itself is well formed");

    // §17: creating a link lets a later member write through it to a
    // path the policy already rejected, so early Toss does not create
    // any. The refusal is counted so the caller can report it.
    assert!(
        result.skipped > 0,
        "expected the symbolic link member to be skipped"
    );

    let restored = Reader::list(&corpus("security/symlink.zip")).expect("lists");
    let links = restored
        .iter()
        .filter(|entry| scratch.path().join(&entry.path).symlink_metadata().is_ok())
        .count();
    assert!(
        links <= result.entries as usize,
        "more members were written than were counted"
    );
}

#[test]
fn a_member_that_climbs_out_of_the_output_root_never_reaches_the_filesystem() {
    let _serial = exclusive();
    let scratch = Scratch::new("zip-slip");

    let hostile = stored_zip(&["../../toss-zip-slip-should-not-exist"]);
    let archive_path = scratch.path().join("hostile.zip");
    std::fs::write(&archive_path, &hostile).expect("temp archive written");

    let request = ExtractRequest {
        input: ArchiveInput::single(archive_path),
        output_root: scratch.path().join("root"),
        limits: Default::default(),
    };
    std::fs::create_dir_all(&request.output_root).expect("output root");

    let err = Reader::extract(&request).expect_err("the entry must be refused");
    assert!(
        matches!(err, crate::backend::archive::ArchiveError::UnsafePath(_)),
        "got {err:?}"
    );

    // The whole point: nothing may appear outside the output root.
    let escaped = scratch.path().parent().expect("temp dir has a parent");
    assert!(
        !escaped.join("toss-zip-slip-should-not-exist").exists(),
        "a file escaped the output root"
    );
}

fn corpus_files(folder: &str) -> Vec<PathBuf> {
    let directory = corpus(folder);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|err| panic!("{}: {err}", directory.display()))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();

    files.sort();
    files
}

/// The file name a sample is reported under, so a failure names one
/// rather than a whole temporary path.
fn sample_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Extract one sample into `case/out`, creating the output root first.
///
/// The root is created up front because that is what the handler does —
/// an archive with no restorable members still has to leave the promised
/// directory behind (§5) — and because a sample whose only entry is
/// refused never reaches a `create_dir_all` of its own.
fn extract_into(case: &Path, archive: &Path) -> Result<ExtractResult, ArchiveError> {
    let output_root = case.join("out");
    std::fs::create_dir_all(&output_root).expect("output root");

    Reader::extract(&ExtractRequest {
        input: ArchiveInput::single(archive.to_path_buf()),
        output_root,
        limits: Default::default(),
    })
}

/// What landed beside `case/out` when nothing was supposed to.
fn beside_output_root(case: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(case)
        .unwrap_or_else(|err| panic!("{}: {err}", case.display()))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name() != Some(std::ffi::OsStr::new("out")))
        .collect()
}

/// §45 step 9: every committed sample must produce a defined outcome, and
/// none of them may panic.
///
/// Sweeping the directories rather than naming files is the point: a
/// sample added later is covered without anyone remembering to write a
/// test for it (§29).
#[test]
fn the_whole_corpus_yields_a_defined_outcome() {
    let _serial = exclusive();
    let mut checked = 0_usize;

    // Anything Toss claims to read must be identified as something other
    // than "unknown", and must list at least one member.
    for folder in ["valid", "unicode"] {
        for path in corpus_files(folder) {
            let name = sample_name(&path);

            let probe = Reader::probe(&path)
                .unwrap_or_else(|err| panic!("{folder}/{name} failed to probe: {err}"));
            assert_ne!(
                probe.format,
                ArchiveFormat::Unknown,
                "{folder}/{name} was not identified"
            );

            let entries = Reader::list(&path)
                .unwrap_or_else(|err| panic!("{folder}/{name} failed to list: {err}"));
            assert!(!entries.is_empty(), "{folder}/{name} listed nothing");

            checked += 1;
        }
    }

    // §29's `edge/` folder holds shapes a reader has to survive that are
    // not unusual enough to deserve a test each: an archive with nothing
    // in it, a member of zero bytes, spaces, eight levels of nesting, and
    // one name recorded twice.
    //
    // The rule is weaker than valid/'s on purpose. `empty.zip` is correct
    // while listing nothing, and insisting on a member would reject the
    // very sample it exists to cover.
    for path in corpus_files("edge") {
        let name = sample_name(&path);

        let probe =
            Reader::probe(&path).unwrap_or_else(|err| panic!("edge/{name} failed to probe: {err}"));
        assert_ne!(
            probe.format,
            ArchiveFormat::Unknown,
            "edge/{name} was not identified"
        );

        Reader::list(&path).unwrap_or_else(|err| panic!("edge/{name} failed to list: {err}"));

        checked += 1;
    }

    // Deliberately damaged samples must be refused, not accepted and not
    // crashed on: refusing is what lets routing tell "corrupt" from
    // "unsupported" (§42).
    //
    // Asserted against extraction rather than `probe` or `list`, because
    // the two damage patterns reach Toss at different depths.
    // `malformed.zip` still identifies itself as a zip and only breaks once
    // the walk reaches the damage — which is how the probe/list distinction
    // was found in the first place. `corrupt-member.zip` gets further still:
    // its structure is intact, so listing it succeeds, and the mismatch
    // only appears when the bytes are read. Full consumption is the one
    // rule both fail.
    let corrupt = Scratch::new("corrupt-sweep");
    for path in corpus_files("corrupt") {
        let name = sample_name(&path);
        let outcome = extract_into(&corrupt.path().join(&name), &path);

        assert!(
            outcome.is_err(),
            "corrupt/{name} extracted as though it were sound: {outcome:?}"
        );

        checked += 1;
    }

    // §52: a hostile sample needs two things asserted, not one. The
    // outcome has to be defined, *and* the filesystem outside the output
    // root has to be untouched — an archive that "succeeded" by writing
    // through `../` would satisfy a check on the return value alone.
    let security = Scratch::new("security-sweep");
    for path in corpus_files("security") {
        let name = sample_name(&path);
        let case = security.path().join(&name);

        match extract_into(&case, &path) {
            // Well formed and restorable — the symlink case: the link is
            // counted rather than created (§17).
            Ok(_) => {}
            // Refused before anything was written, which is the whole
            // point of Toss owning this policy (§16, §28).
            Err(ArchiveError::UnsafePath(_)) => {}
            Err(err) => panic!("security/{name} failed in an unexpected way: {err:?}"),
        }

        let escaped = beside_output_root(&case);
        assert!(
            escaped.is_empty(),
            "security/{name} wrote outside the output root: {:?}",
            escaped
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
        );

        checked += 1;
    }

    // The absolute-path sample names a location outside any root the scan
    // above could see, so it is checked where it would have landed.
    assert!(
        !Path::new("/toss-corpus-absolute-should-not-exist").exists(),
        "an absolute member escaped to the filesystem root"
    );

    // Guards the sweep itself: an empty directory would otherwise pass
    // every assertion above by asserting nothing. The floor is the number
    // of samples committed today, so a deleted fixture is noticed too.
    assert!(
        checked >= 24,
        "expected the whole corpus to run, only checked {checked}"
    );
}
