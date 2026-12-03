//! Owned handle for a libarchive reader.
//!
//! This is the seam §24 asks for: raw bindings below, safe wrapper here,
//! backend above. Nothing outside `backend/archive/libarchive/` can see a
//! `*mut Archive`, because [`Reader`] does not hand one out — it exposes the
//! operations that need it instead (§4, §32).
//!
//! The whole point of owning the handle in a type with a `Drop` impl is that
//! cleanup does not depend on the caller remembering. An error returned from
//! `open`, an early `return`, or a panic unwinding out of a method all release
//! the reader, because releasing is tied to the value leaving scope rather
//! than to a code path (§31).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::backend::archive::types::{ArchiveError, ArchiveFormat};

use super::raw;

/// Readers currently alive, so tests can assert that both the success and the
/// failure path really release one.
///
/// Present only in test builds: shipping a counter so the tests can count
/// would be the wrong trade for a project that records binary size (§16).
#[cfg(test)]
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// An open-for-reading libarchive archive.
///
/// Never `Copy` and never `Clone`: two owners would mean two calls to
/// `archive_read_free` on one pointer.
pub struct Reader {
    inner: NonNull<raw::Archive>,
}

impl Reader {
    pub fn summary(
        path: &Path,
        limits: super::super::budget::ExtractionLimits,
    ) -> Result<super::super::budget::ArchiveSummary, ArchiveError> {
        let mut reader = Self::new()?;
        reader.register(ArchiveFormat::Unknown);
        reader.open(path)?;
        let mut summary = super::super::budget::ArchiveSummary::default();
        let mut entry = std::ptr::null_mut();
        loop {
            // SAFETY: the reader is live; entry is an out-pointer owned by it.
            let code = unsafe { raw::archive_read_next_header(reader.inner.as_ptr(), &mut entry) };
            if code == raw::ARCHIVE_EOF {
                return Ok(summary);
            }
            if code < 0 {
                return Err(reader.read_failure(code, "preflight"));
            }
            // SAFETY: entry was returned by the successful header read.
            let regular =
                unsafe { raw::archive_entry_filetype(entry) } & raw::AE_IFMT == raw::AE_IFREG;
            let size = reader.describe_entry(entry).size;
            summary.add(regular, size, limits)?;
            reader.skip_member()?;
        }
    }
    /// Allocate a reader.
    ///
    /// Returns [`ArchiveError::BackendFailure`] rather than panicking if
    /// libarchive cannot allocate, because running out of memory is an
    /// ordinary failure here and not a broken invariant (§23).
    pub fn new() -> Result<Self, ArchiveError> {
        // Pinned before the first reader exists, so every later conversion
        // libarchive performs has a UTF-8 target (§22).
        super::pin_utf8_locale();

        // SAFETY: `archive_read_new` returns null or a reader that only
        // `archive_read_free` may take back. Null is rejected below, so from
        // here on `inner` is never null and every drop frees exactly once.
        let archive = unsafe { raw::archive_read_new() };

        let inner = NonNull::new(archive).ok_or_else(|| {
            ArchiveError::BackendFailure("archive_read_new returned null".to_owned())
        })?;

        #[cfg(test)]
        LIVE.fetch_add(1, Ordering::SeqCst);

        Ok(Self { inner })
    }

    /// Ask the reader to handle one of the formats Toss supports (§18.1).
    ///
    /// [`ArchiveFormat::Unknown`] registers every reader we have, because an
    /// input whose type is not yet known is precisely the case where being
    /// able to recognise any of them is the point.
    pub fn register(&mut self, format: ArchiveFormat) {
        // SAFETY: `self.inner` is a live reader owned by `self`, and these
        // registration calls only mutate its own state.
        unsafe {
            match format {
                ArchiveFormat::Zip => {
                    raw::archive_read_support_format_zip(self.inner.as_ptr());
                }
                ArchiveFormat::SevenZip => {
                    raw::archive_read_support_format_7zip(self.inner.as_ptr());
                }
                ArchiveFormat::Rar => {
                    // RAR4 and RAR5 are separate readers in libarchive, but
                    // one format from Toss's point of view (§6).
                    raw::archive_read_support_format_rar(self.inner.as_ptr());
                    raw::archive_read_support_format_rar5(self.inner.as_ptr());
                }
                ArchiveFormat::Unknown => {
                    raw::archive_read_support_format_zip(self.inner.as_ptr());
                    raw::archive_read_support_format_7zip(self.inner.as_ptr());
                    raw::archive_read_support_format_rar(self.inner.as_ptr());
                    raw::archive_read_support_format_rar5(self.inner.as_ptr());
                }
            }
        }
    }

    /// Open `path` for reading.
    ///
    /// The path is passed through without requiring UTF-8: Windows goes via
    /// the wide entry point and everything else via raw bytes, so a path the
    /// operating system accepted is a path Toss can open (§22).
    pub fn open(&mut self, path: &std::path::Path) -> Result<(), ArchiveError> {
        let code = open_path(self.inner.as_ptr(), path);
        if code < 0 {
            return Err(self.open_failure(code));
        }
        Ok(())
    }

    /// libarchive's own description of the most recent failure, if any.
    ///
    /// Copied into an owned `String` so it can outlive the reader; libarchive
    /// keeps the text and hands it back dangling the moment the reader is
    /// freed (§31).
    pub fn error_string(&self) -> Option<String> {
        // SAFETY: `self.inner` is live for the duration of this call.
        unsafe {
            let text = raw::archive_error_string(self.inner.as_ptr());
            if text.is_null() {
                return None;
            }
            Some(
                std::ffi::CStr::from_ptr(text)
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    /// Identify `path`: which container it is, and what sits on top of it (§41).
    ///
    /// Reads one header, because libarchive settles on a format while bidding
    /// for it and `archive_format` reports only what has been settled. An
    /// empty but valid archive reaches `ARCHIVE_EOF` and is still identified
    /// — no members is not the same as no format.
    pub fn probe(
        path: &std::path::Path,
    ) -> Result<crate::backend::archive::types::ArchiveProbe, ArchiveError> {
        let mut reader = Self::new()?;
        reader.register(ArchiveFormat::Unknown);
        reader.open(path)?;

        let mut entry = std::ptr::null_mut();
        // SAFETY: `reader.inner` is live; `entry` is an out-parameter that
        // libarchive fills with a pointer it owns and that stays valid until
        // the next header call or the reader is freed.
        let code = unsafe { raw::archive_read_next_header(reader.inner.as_ptr(), &mut entry) };
        if code < 0 {
            return Err(reader.read_failure(code, "probe"));
        }

        Ok(reader.describe())
    }

    /// Enumerate the members of `path` without reading their contents (§45).
    ///
    /// Read-only on purpose: listing is the safer surface to discover a
    /// damaged archive on, before anything is written to disk.
    pub fn list(
        path: &std::path::Path,
    ) -> Result<Vec<crate::backend::archive::types::ArchiveEntry>, ArchiveError> {
        let mut reader = Self::new()?;
        reader.register(ArchiveFormat::Unknown);
        reader.open(path)?;

        let mut entries = Vec::new();
        let mut entry = std::ptr::null_mut();

        loop {
            // SAFETY: as in `probe`; `entry` is an out-parameter owned by the
            // reader and only borrowed for the calls that follow.
            let code = unsafe { raw::archive_read_next_header(reader.inner.as_ptr(), &mut entry) };
            if code == raw::ARCHIVE_EOF {
                break;
            }
            if code < 0 {
                return Err(reader.read_failure(code, "list"));
            }

            entries.push(reader.describe_entry(entry));

            // SAFETY: same live reader; skipping only advances its position.
            let skipped = unsafe { raw::archive_read_data_skip(reader.inner.as_ptr()) };
            if skipped < 0 {
                return Err(reader.read_failure(skipped, "list"));
            }
        }

        Ok(entries)
    }

    /// What the reader has settled on so far.
    fn describe(&self) -> crate::backend::archive::types::ArchiveProbe {
        // SAFETY: `self.inner` is live for the duration of these calls.
        let (format, filter) = unsafe {
            (
                raw::archive_format(self.inner.as_ptr()),
                raw::archive_filter_count(self.inner.as_ptr()),
            )
        };

        crate::backend::archive::types::ArchiveProbe {
            format: match format {
                raw::ARCHIVE_FORMAT_ZIP => ArchiveFormat::Zip,
                raw::ARCHIVE_FORMAT_7ZIP => ArchiveFormat::SevenZip,
                // RAR4 and RAR5 carry distinct codes but are one format here
                // (§6), so both land on the same domain value.
                raw::ARCHIVE_FORMAT_RAR | raw::ARCHIVE_FORMAT_RAR_V5 => ArchiveFormat::Rar,
                _ => ArchiveFormat::Unknown,
            },
            compression: compression_of(self.inner.as_ptr(), filter),
        }
    }

    fn describe_entry(
        &self,
        entry: *mut raw::ArchiveEntry,
    ) -> crate::backend::archive::types::ArchiveEntry {
        crate::backend::archive::types::ArchiveEntry {
            path: entry_path(entry),
            // SAFETY: `entry` came from the reader and has not been advanced
            // past, so it is valid for these calls.
            is_dir: unsafe { raw::archive_entry_filetype(entry) & raw::AE_IFDIR } != 0,
            // SAFETY: same borrowed entry; `-1` is libarchive's way of
            // saying "size not recorded", which is why it is checked first.
            size: unsafe {
                if raw::archive_entry_size_is_set(entry) == 0 {
                    None
                } else {
                    let size = raw::archive_entry_size(entry);
                    (size >= 0).then_some(size as u64)
                }
            },
        }
    }

    /// Classify a failure that happened *after* the container was accepted.
    ///
    /// At that point the format has already been recognised, so anything
    /// going wrong is about the contents — which is §24's corrupt-input case
    /// (exit code 6), not "unsupported".
    fn read_failure(&self, code: std::os::raw::c_int, what: &str) -> ArchiveError {
        let detail = self.error_string().unwrap_or_default();
        ArchiveError::CorruptArchive(if detail.is_empty() {
            format!("{what} failed with status {code}")
        } else {
            format!("{what}: {detail}")
        })
    }

    /// Classify a failure from opening, where the two interesting answers —
    /// "I do not know this format" and "something else went wrong" — have to
    /// stay apart (§42).
    fn open_failure(&self, code: std::os::raw::c_int) -> ArchiveError {
        let detail = self.error_string().unwrap_or_default();

        // libarchive reports an input it cannot bid on with this exact
        // sentence. It does not localise its messages, so matching on the
        // English text is stable rather than a guess.
        if detail.contains("Unrecognized archive format") {
            return ArchiveError::UnsupportedFormat;
        }

        ArchiveError::BackendFailure(if detail.is_empty() {
            format!("open failed with status {code}")
        } else {
            detail
        })
    }

    /// Extract `request` into its output root (§45 step 6).
    ///
    /// Every destination passes through [`crate::backend::archive::policy`]
    /// before a single syscall touches the filesystem, so a hostile member is
    /// refused while it is still just a string (§16, §28).
    ///
    /// Members that are neither files nor directories — symbolic links,
    /// hard links, devices, FIFOs — are counted as skipped rather than
    /// restored (§17). Creating a link lets a later member write through it
    /// to somewhere the policy already rejected, so the conservative answer
    /// for an early version is not to create any.
    pub fn extract(
        request: &crate::backend::archive::types::ExtractRequest,
    ) -> Result<crate::backend::archive::types::ExtractResult, ArchiveError> {
        let mut reader = Self::new()?;
        reader.register(ArchiveFormat::Unknown);
        reader.open(request.input.primary())?;

        let mut result = crate::backend::archive::types::ExtractResult {
            entries: 0,
            bytes_written: 0,
            skipped: 0,
        };
        let mut budget = super::super::budget::ExtractionBudget::new(request.limits);
        let mut entry = std::ptr::null_mut();
        let mut previous_parent = PathBuf::new();
        let mut buffer = vec![0_u8; 64 * 1024];

        loop {
            // SAFETY: `reader.inner` is live; `entry` is an out-parameter
            // owned by the reader and only borrowed until the next call.
            let code = unsafe { raw::archive_read_next_header(reader.inner.as_ptr(), &mut entry) };
            if code == raw::ARCHIVE_EOF {
                break;
            }
            if code < 0 {
                return Err(reader.read_failure(code, "extract"));
            }

            budget.member()?;
            let info = reader.describe_entry(entry);
            let destination =
                crate::backend::archive::policy::destination(&request.output_root, &info.path)?;

            // SAFETY: `entry` is still the one handed out a moment ago.
            let kind = unsafe { raw::archive_entry_filetype(entry) } & raw::AE_IFMT;

            if kind == raw::AE_IFDIR {
                reader.make_dir(&destination)?;
                reader.skip_member()?;
            } else if kind == raw::AE_IFREG {
                result.bytes_written += reader.write_member(
                    &destination,
                    &mut budget,
                    &mut previous_parent,
                    &mut buffer,
                )?;
            } else {
                reader.skip_member()?;
                result.skipped += 1;
                continue;
            }

            result.entries += 1;
        }

        Ok(result)
    }

    /// Advance past the current member without reading it.
    fn skip_member(&self) -> Result<(), ArchiveError> {
        // SAFETY: `self.inner` is live for the duration of the call.
        let code = unsafe { raw::archive_read_data_skip(self.inner.as_ptr()) };
        if code < 0 {
            return Err(self.read_failure(code, "extract"));
        }
        Ok(())
    }

    fn make_dir(&self, path: &Path) -> Result<(), ArchiveError> {
        std::fs::create_dir_all(path).map_err(|err| self.io_failure(path, err))
    }

    /// Write one regular member, returning the bytes it produced.
    fn write_member(
        &self,
        destination: &Path,
        budget: &mut super::super::budget::ExtractionBudget,
        previous_parent: &mut PathBuf,
        buffer: &mut [u8],
    ) -> Result<u64, ArchiveError> {
        let parent = destination.parent();
        let cached_parent = parent.filter(|path| *path == previous_parent.as_path());
        if let Some(parent) = parent
            && cached_parent.is_none()
        {
            self.make_dir(parent)?;
            previous_parent.clear();
            previous_parent.push(parent);
        }

        // `create_new` rather than an `exists()` check: an existing file is a
        // conflict (§22), and checking first would leave a gap between the
        // check and the write.
        let open = || {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
        };
        let mut file = match (open(), cached_parent) {
            // A previously prepared parent can disappear between members.
            (Err(err), Some(parent)) if err.kind() == std::io::ErrorKind::NotFound => {
                self.make_dir(parent)?;
                open()
            }
            (result, _) => result,
        }
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                ArchiveError::OutputConflict(destination.to_path_buf())
            } else {
                self.io_failure(destination, err)
            }
        })?;

        let mut written = 0_u64;

        loop {
            // SAFETY: `self.inner` is live, and `buffer` is valid for
            // `buffer.len()` bytes and outlives the call.
            let read = unsafe {
                raw::archive_read_data(
                    self.inner.as_ptr(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            };

            if read < 0 {
                // On failure libarchive returns one of its small ARCHIVE_*
                // codes here rather than a byte count, so narrowing to c_int
                // cannot lose anything.
                return Err(self.read_failure(read as std::os::raw::c_int, "extract"));
            }
            if read == 0 {
                break;
            }

            let count = read as usize;
            budget.output(count as u64)?;
            file.write_all(&buffer[..count])
                .map_err(|err| self.io_failure(destination, err))?;
            written += read as u64;
        }

        Ok(written)
    }

    /// Turn an `std::io::Error` into something Toss can report (§23).
    ///
    /// Permission problems get their own exit code because that is the one a
    /// user can actually act on (§24).
    fn io_failure(&self, path: &Path, err: std::io::Error) -> ArchiveError {
        match err.kind() {
            std::io::ErrorKind::PermissionDenied => {
                ArchiveError::PermissionDenied(path.to_path_buf())
            }
            _ => ArchiveError::BackendFailure(format!("{}: {err}", path.display())),
        }
    }
}

/// The container-level filter, which is the only compression fact libarchive
/// exposes through its public API (§6).
///
/// Per-entry methods — the Deflate inside a ZIP member, the LZMA inside a 7z
/// member — live in libarchive's private structures and have no accessor, so
/// reporting `Store` here would claim something Toss cannot see. The honest
/// answer for an unfiltered container is `Unknown`, and the honest answer for
/// a filter we have no variant for is `Unknown` too; adding variants is done
/// when a format needs them (§6: do not add every variant before it is needed).
fn compression_of(
    archive: *mut raw::Archive,
    filter_count: std::os::raw::c_int,
) -> crate::backend::archive::types::CompressionMethod {
    use crate::backend::archive::types::CompressionMethod;

    if filter_count <= 0 {
        return CompressionMethod::Unknown;
    }

    // SAFETY: `archive` is live and `filter_count - 1` is in range, since it
    // was read from this same reader a moment ago.
    let name = unsafe { raw::archive_filter_name(archive, filter_count - 1) };
    if name.is_null() {
        return CompressionMethod::Unknown;
    }

    // SAFETY: a string returned by libarchive, valid while the reader lives —
    // and copied out immediately by `to_string_lossy`.
    match unsafe { std::ffi::CStr::from_ptr(name) }
        .to_string_lossy()
        .as_ref()
    {
        "lzma" => CompressionMethod::Lzma,
        "lzma2" => CompressionMethod::Lzma2,
        _ => CompressionMethod::Unknown,
    }
}

/// The member's name, kept as an `OsString` so no encoding decision is made
/// here (§22): Windows reads wide, everything else reads raw bytes.
fn entry_path(entry: *mut raw::ArchiveEntry) -> std::path::PathBuf {
    if entry.is_null() {
        return std::path::PathBuf::new();
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;

        // SAFETY: `entry` is borrowed from a live reader and the returned
        // pointer is valid until the reader advances or is freed.
        let wide = unsafe { raw::archive_entry_pathname_w(entry) };
        if wide.is_null() {
            return std::path::PathBuf::new();
        }

        // SAFETY: `wide` is NUL-terminated by libarchive's contract.
        let length = unsafe {
            let mut length = 0;
            while *wide.add(length) != 0 {
                length += 1;
            }
            length
        };

        // SAFETY: `wide` points at at least `length + 1` readable u16s.
        std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(wide, length) }).into()
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStringExt;

        // SAFETY: `entry` is borrowed from a live reader; the C string is
        // valid until the reader advances or is freed.
        let bytes = unsafe { raw::archive_entry_pathname(entry) };
        if bytes.is_null() {
            return std::path::PathBuf::new();
        }

        // SAFETY: NUL-terminated by libarchive's contract.
        std::ffi::OsString::from_vec(
            unsafe { std::ffi::CStr::from_ptr(bytes) }
                .to_bytes()
                .to_vec(),
        )
        .into()
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        #[cfg(test)]
        LIVE.fetch_sub(1, Ordering::SeqCst);

        // SAFETY: `inner` was created once by `archive_read_new` and is only
        // ever dropped through this type, which is not `Copy` and not `Clone`,
        // so the free runs exactly once whatever path led here.
        unsafe {
            raw::archive_read_free(self.inner.as_ptr());
        }
    }
}

/// Platform-specific open, so neither branch has to convert the path to UTF-8.
///
/// The `cfg` lives here rather than in `core/` or `handlers/` because §12
/// allows platform conditionals in `backend/`.
fn open_path(archive: *mut raw::Archive, path: &std::path::Path) -> std::os::raw::c_int {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);

        // SAFETY: `archive` is a live reader owned by the caller, and `wide`
        // holds a NUL-terminated buffer that outlives this call.
        unsafe { raw::archive_read_open_filename_w(archive, wide.as_ptr(), 0) }
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;

        let mut bytes = path.as_os_str().as_bytes().to_vec();
        // A path reaching here came from the OS or from argv, neither of
        // which can contain an interior NUL; refuse rather than truncate.
        if bytes.contains(&0) {
            return -30; // ARCHIVE_FATAL — checked below, never unwrapped.
        }
        bytes.push(0);

        // SAFETY: `archive` is a live reader owned by the caller, and `bytes`
        // holds a NUL-terminated buffer that outlives this call.
        unsafe { raw::archive_read_open_filename(archive, bytes.as_ptr().cast(), 0) }
    }
}

/// How many readers are alive right now. Test builds only.
#[cfg(test)]
fn live() -> usize {
    LIVE.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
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
        let err =
            Reader::probe(&manifest(NOT_AN_ARCHIVE)).expect_err("Cargo.toml is not an archive");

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
            let path =
                std::env::temp_dir().join(format!("toss-extract-{}-{name}", std::process::id()));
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
    fn a_missing_cached_parent_is_prepared_again() {
        let _serial = exclusive();
        let scratch = Scratch::new("cached-parent");
        let archive = scratch.path().join("fixture.zip");
        std::fs::write(&archive, stored_zip(&["folder/deep/file.txt"])).unwrap();
        let mut reader = Reader::new().unwrap();
        reader.register(ArchiveFormat::Unknown);
        reader.open(&archive).unwrap();
        let mut entry = std::ptr::null_mut();
        // SAFETY: The reader is live and libarchive owns the returned entry.
        let status =
            unsafe { super::raw::archive_read_next_header(reader.inner.as_ptr(), &mut entry) };
        assert_eq!(status, super::raw::ARCHIVE_OK);

        let mut previous_parent = scratch.path().join("folder/deep");
        let destination = previous_parent.join("file.txt");
        let mut budget = crate::backend::archive::budget::ExtractionBudget::new(Default::default());
        budget.member().unwrap();
        let mut buffer = [0; 16];
        assert_eq!(
            reader
                .write_member(&destination, &mut budget, &mut previous_parent, &mut buffer)
                .unwrap(),
            0
        );
        assert!(destination.is_file());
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

            let probe = Reader::probe(&path)
                .unwrap_or_else(|err| panic!("edge/{name} failed to probe: {err}"));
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
}
#[cfg(test)]
mod budget_tests {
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
}
