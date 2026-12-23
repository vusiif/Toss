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

mod compressed;

use std::cell::RefCell;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;

use crate::backend::archive::budget::ExtractionLimits;
use crate::backend::archive::types::{ArchiveError, ArchiveFormat};
use crate::core::password::Password;

use super::raw;

#[cfg(test)]
thread_local! {
    // Reader owns a non-Send pointer, so construction and drop happen on
    // the same thread. Parallel tests only observe their own readers.
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An open-for-reading libarchive archive.
///
/// Never `Copy` and never `Clone`: two owners would mean two calls to
/// `archive_read_free` on one pointer.
pub struct Reader {
    inner: NonNull<raw::Archive>,
    compressed: Option<Rc<RefCell<compressed::Stream>>>,
    has_password: bool,
    /// Whether the member at the current position is encrypted.
    member_encrypted: bool,
}

impl Reader {
    pub fn preflight(
        path: &Path,
        password: Option<&Password>,
        limits: super::super::budget::ExtractionLimits,
        limits_fit: &dyn Fn() -> bool,
    ) -> Result<Option<super::super::budget::ArchiveSummary>, ArchiveError> {
        Self::summary_with_timeout(
            path,
            password,
            limits,
            std::time::Duration::from_secs(60),
            limits_fit,
        )
    }

    // Bound the optional estimation pass at member boundaries. A native
    // header read or skip can itself take longer than this interval.
    fn summary_with_timeout(
        path: &Path,
        password: Option<&Password>,
        limits: super::super::budget::ExtractionLimits,
        timeout: std::time::Duration,
        limits_fit: &dyn Fn() -> bool,
    ) -> Result<Option<super::super::budget::ArchiveSummary>, ArchiveError> {
        let started = std::time::Instant::now();
        let mut reader = Self::new()?;
        let stream = reader.detect_stream(path, limits.total_bytes)?;
        // Skipping a compressed TAR body still decodes it. If even the
        // maximum estimate fits, leave the only decode to staged extraction.
        if stream.is_some() && limits_fit() {
            return Ok(None);
        }
        reader.use_password(password)?;
        reader.open_source(path, stream)?;
        let mut password_checked = false;
        let mut summary = super::super::budget::ArchiveSummary::default();
        while let Some(entry) = reader.next_header("preflight")? {
            let (_, regular) = entry_kind(entry);
            // Only regular members contribute to the byte budget.
            let size = if regular { entry_size(entry) } else { None };
            summary.add(regular, size, limits)?;
            reader.check_extractable(entry)?;
            // Decoding the start of one member exposes a wrong password
            // before anything is staged or the user is asked about space.
            if regular && reader.member_encrypted && !password_checked {
                password_checked = true;
                reader.read_chunk("preflight", &mut [0])?;
            }
            if started.elapsed() >= timeout {
                summary.incomplete = true;
                return Ok(Some(summary));
            }
            reader.skip_member("preflight")?;
        }
        Ok(Some(summary))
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
        LIVE.set(LIVE.get() + 1);

        Ok(Self {
            inner,
            compressed: None,
            has_password: false,
            member_encrypted: false,
        })
    }

    fn from_path(
        path: &Path,
        password: Option<&Password>,
        total_bytes: u64,
    ) -> Result<Self, ArchiveError> {
        let mut reader = Self::new()?;
        reader.use_password(password)?;
        let stream = reader.detect_stream(path, total_bytes)?;
        reader.open_source(path, stream)?;
        Ok(reader)
    }

    /// Offer libarchive a password for encrypted members.
    fn use_password(&mut self, password: Option<&Password>) -> Result<(), ArchiveError> {
        let Some(password) = password else {
            return Ok(());
        };
        // Neither an empty password nor one with a NUL can be expressed in the
        // C interface, and no ordinary ZIP writer produces either.
        let mut text = password.as_str().as_bytes().to_vec();
        if text.is_empty() || text.contains(&0) {
            crate::core::password::wipe(&mut text);
            return Err(ArchiveError::WrongPassword);
        }
        text.push(0);
        // SAFETY: the reader is live and `text` is NUL-terminated for the
        // duration of the call, which copies it.
        let code =
            unsafe { raw::archive_read_add_passphrase(self.inner.as_ptr(), text.as_ptr().cast()) };
        crate::core::password::wipe(&mut text);
        if code != raw::ARCHIVE_OK {
            return Err(ArchiveError::BackendFailure(
                "cannot register the password".into(),
            ));
        }
        self.has_password = true;
        Ok(())
    }

    fn detect_stream(
        &self,
        path: &Path,
        total_bytes: u64,
    ) -> Result<Option<compressed::Stream>, ArchiveError> {
        let file = crate::core::input::open_file(path).map_err(|err| self.io_failure(path, err))?;
        compressed::Stream::detect(BufReader::new(file), total_bytes)
    }

    fn open_source(
        &mut self,
        path: &Path,
        stream: Option<compressed::Stream>,
    ) -> Result<(), ArchiveError> {
        if let Some(stream) = stream {
            // Only TAR is admitted inside a compressed stream.
            self.register(ArchiveFormat::Tar)?;
            let stream = self.compressed.insert(Rc::new(RefCell::new(stream)));
            let code = compressed::open(self.inner.as_ptr(), stream);
            if code < 0 {
                return Err(self
                    .compressed_error()
                    .unwrap_or_else(|| self.open_failure(code)));
            }
        } else {
            self.register(ArchiveFormat::Unknown)?;
            self.open(path)?;
        }
        Ok(())
    }

    fn compressed_error(&self) -> Option<ArchiveError> {
        self.compressed.as_ref()?.borrow().error.clone()
    }

    /// Ask the reader to handle one of the formats Toss supports (§18.1).
    ///
    /// [`ArchiveFormat::Unknown`] registers every reader we have, because an
    /// input whose type is not yet known is precisely the case where being
    /// able to recognise any of them is the point.
    pub fn register(&mut self, format: ArchiveFormat) -> Result<(), ArchiveError> {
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
                ArchiveFormat::Tar => {
                    // No compression filters or external program fallback.
                    if raw::archive_read_support_format_tar(self.inner.as_ptr()) != raw::ARCHIVE_OK
                    {
                        return Err(ArchiveError::BackendFailure(
                            "cannot register TAR reader".into(),
                        ));
                    }
                    // Windows defaults to a local code page for untagged ustar
                    // and GNU headers. Match UTF-8 producers before converting
                    // to wide names. Unix preserves native pathname bytes.
                    #[cfg(windows)]
                    if raw::archive_read_set_format_option(
                        self.inner.as_ptr(),
                        c"tar".as_ptr(),
                        c"hdrcharset".as_ptr(),
                        c"UTF-8".as_ptr(),
                    ) != raw::ARCHIVE_OK
                    {
                        return Err(ArchiveError::BackendFailure(
                            "cannot configure UTF-8 TAR names".into(),
                        ));
                    }
                }
                ArchiveFormat::Rar => {
                    // RAR4 and RAR5 are separate readers in libarchive, but
                    // one format from Toss's point of view (§6).
                    raw::archive_read_support_format_rar(self.inner.as_ptr());
                    raw::archive_read_support_format_rar5(self.inner.as_ptr());
                }
                ArchiveFormat::Unknown => {
                    self.register(ArchiveFormat::Zip)?;
                    self.register(ArchiveFormat::SevenZip)?;
                    self.register(ArchiveFormat::Rar)?;
                    self.register(ArchiveFormat::Tar)?;
                }
            }
        }
        Ok(())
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

    /// All read paths must make the same admission decision, including
    /// when the very first header is an end marker.
    fn next_header(
        &mut self,
        operation: &str,
    ) -> Result<Option<*mut raw::ArchiveEntry>, ArchiveError> {
        let mut entry = std::ptr::null_mut();
        self.member_encrypted = false;
        // SAFETY: the reader owns the header until the next read or drop.
        let code = unsafe { raw::archive_read_next_header(self.inner.as_ptr(), &mut entry) };
        // TAR may treat failed read-ahead for a second zero block as EOF.
        if let Some(err) = self.compressed_error() {
            return Err(err);
        }
        if code < 0 {
            // An encrypted header can fail before check_extractable runs.
            // Inspect only this header, since earlier members may be encrypted
            // even when the current failure is genuine corruption.
            // SAFETY: the vendored archive_read_next_header returns the reader's
            // live entry even on failure. It is cleared before each header read.
            if !entry.is_null() && unsafe { raw::archive_entry_is_metadata_encrypted(entry) } != 0 {
                return Err(self.unsupported_encryption());
            }
            return Err(self.read_failure(code, operation));
        }
        // libarchive also bids on a single zero block and legacy headers
        // without magic. Require a recognized TAR dialect (ustar/PAX/GNU).
        // SAFETY: format belongs to the live reader after a header read.
        if unsafe { raw::archive_format(self.inner.as_ptr()) } == raw::ARCHIVE_FORMAT_TAR {
            return Err(ArchiveError::UnsupportedFormat);
        }
        if code == raw::ARCHIVE_EOF {
            if let Some(input) = &self.compressed {
                // SAFETY: filter zero counts bytes consumed by the live TAR parser.
                let consumed = unsafe { raw::archive_filter_bytes(self.inner.as_ptr(), 0) };
                input.borrow_mut().finish(consumed)?;
            }
            return Ok(None);
        }
        if entry.is_null() {
            return Err(self.read_failure(code, operation));
        }
        // SAFETY: the entry was just checked and belongs to the live reader.
        self.member_encrypted = unsafe { raw::archive_entry_is_encrypted(entry) } != 0;
        Ok(Some(entry))
    }

    /// Preflight, verification and extraction share these restrictions.
    /// Listing can still report headers without decoding encrypted data or
    /// materializing sparse TAR holes.
    fn check_extractable(&self, entry: *mut raw::ArchiveEntry) -> Result<(), ArchiveError> {
        // SAFETY: the caller holds the header at the current reader position.
        if unsafe { raw::archive_entry_sparse_count(entry) } != 0
            && self.describe().format == ArchiveFormat::Tar
        {
            return Err(ArchiveError::SparseTarMember);
        }
        if self.member_encrypted {
            if self.describe().format != ArchiveFormat::Zip {
                return Err(self.unsupported_encryption());
            }
            if !self.has_password {
                return Err(ArchiveError::PasswordRequired);
            }
        }
        Ok(())
    }

    /// libarchive decrypts ZIP members only.
    fn unsupported_encryption(&self) -> ArchiveError {
        ArchiveError::Encrypted(match self.describe().format {
            ArchiveFormat::SevenZip => "encrypted 7z archives are not supported",
            ArchiveFormat::Rar => "encrypted RAR archives are not supported",
            _ => "this archive uses an unsupported kind of encryption",
        })
    }

    /// Identify `path`: which container it is, and what sits on top of it (§41).
    ///
    /// Reads one header, because libarchive settles on a format while bidding
    /// for it and `archive_format` reports only what has been settled. An
    /// empty archive can still be identified if the container has a
    /// distinctive header. Empty TAR has only zero blocks.
    pub fn probe(
        path: &std::path::Path,
    ) -> Result<crate::backend::archive::types::ArchiveProbe, ArchiveError> {
        let mut reader = Self::from_path(path, None, ExtractionLimits::default().total_bytes)?;

        reader.next_header("probe")?;

        Ok(reader.describe())
    }

    /// Enumerate the members of `path` without reading their contents (§45).
    ///
    /// Read-only on purpose: listing is the safer surface to discover a
    /// damaged archive on, before anything is written to disk.
    pub fn list(
        path: &std::path::Path,
    ) -> Result<Vec<crate::backend::archive::types::ArchiveEntry>, ArchiveError> {
        let mut reader = Self::from_path(path, None, ExtractionLimits::default().total_bytes)?;

        let mut entries = Vec::new();
        let mut listing = super::super::budget::ListingBudget::default();
        while let Some(entry) = reader.next_header("list")? {
            let member = reader.describe_entry(entry);
            listing.member(member.path.as_os_str().len())?;
            entries.push(member);
            reader.skip_member("list")?;
        }

        Ok(entries)
    }

    /// Walk the same decoder as extraction without resolving any member path.
    /// Drain even non-regular entries, since a PAX hard link can carry data.
    pub fn verify(
        path: &Path,
        password: Option<&Password>,
        limits: ExtractionLimits,
    ) -> Result<u64, ArchiveError> {
        use super::super::budget::{ArchiveSummary, ExtractionBudget};

        let mut reader = Self::from_path(path, password, limits.total_bytes)?;
        let mut summary = ArchiveSummary::default();
        let mut budget = ExtractionBudget::new(limits);
        let mut buffer = vec![0_u8; 64 * 1024];
        while let Some(entry) = reader.next_header("test")? {
            reader.check_extractable(entry)?;
            let (_, regular) = entry_kind(entry);
            let size = entry_size(entry);
            summary.add(regular, size, limits)?;
            budget.member()?;
            let read = reader.stream_member("test", &mut budget, &mut buffer, |_| Ok(()))?;
            if regular && size.is_some_and(|expected| expected != read) {
                return Err(ArchiveError::CorruptArchive("member size mismatch".into()));
            }
        }
        Ok(summary.entries)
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
                f if f & raw::ARCHIVE_FORMAT_BASE_MASK == raw::ARCHIVE_FORMAT_TAR => {
                    ArchiveFormat::Tar
                }
                // RAR4 and RAR5 carry distinct codes but are one format here
                // (§6), so both land on the same domain value.
                raw::ARCHIVE_FORMAT_RAR | raw::ARCHIVE_FORMAT_RAR_V5 => ArchiveFormat::Rar,
                _ => ArchiveFormat::Unknown,
            },
            compression: if let Some(stream) = &self.compressed {
                stream.borrow().method()
            } else {
                compression_of(self.inner.as_ptr(), filter)
            },
        }
    }

    fn describe_entry(
        &self,
        entry: *mut raw::ArchiveEntry,
    ) -> crate::backend::archive::types::ArchiveEntry {
        let (is_dir, is_file) = entry_kind(entry);
        crate::backend::archive::types::ArchiveEntry {
            path: entry_path(entry),
            is_dir,
            is_file,
            size: entry_size(entry),
        }
    }

    /// Classify a failure that happened *after* the container was accepted.
    ///
    /// Once specific cases such as encrypted headers have been handled,
    /// remaining read failures are treated as corrupt input (§24, exit 6).
    fn read_failure(&self, code: std::os::raw::c_int, what: &str) -> ArchiveError {
        if let Some(err) = self.compressed_error() {
            return err;
        }
        let detail = self.error_string().unwrap_or_default();
        // Fixed English text, as in `open_failure`.
        if self.member_encrypted {
            if detail == "Incorrect passphrase" {
                return ArchiveError::WrongPassword;
            }
            if detail == "Encrypted file is unsupported"
                || detail.starts_with("Unsupported encryption format")
                || detail.starts_with("Unknown encryption")
            {
                return self.unsupported_encryption();
            }
        }
        let mut context = if detail.is_empty() {
            format!("{what} failed with status {code}")
        } else {
            format!("{what}: {detail}")
        };
        // The older ZIP encryption checks a password against a single byte,
        // so a wrong one can get this far and look like damage.
        if self.member_encrypted {
            context.push_str("; the password may be wrong");
        }
        ArchiveError::CorruptArchive(context)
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
        let mut reader = Self::from_path(
            request.input.primary(),
            request.password.as_ref(),
            request.limits.total_bytes,
        )?;
        let root = &request.output_root;
        let directory = crate::platform::archive_fs::ArchiveDir::open(root)
            .map_err(|err| super::directory_walk::directory_failure(root, &err))?;
        if let Some(name) = directory
            .names()
            .and_then(|mut names| names.next().transpose())
            .map_err(|err| reader.io_failure(root, err))?
        {
            return Err(ArchiveError::OutputConflict(root.join(name)));
        }

        let mut result = crate::backend::archive::types::ExtractResult {
            entries: 0,
            bytes_written: 0,
            skipped: 0,
        };
        let mut budget = super::super::budget::ExtractionBudget::new(request.limits);
        // Preflight can stop at a time limit. Check every declaration again
        // on the stream we actually extract, before creating that member.
        let mut declared = super::super::budget::ArchiveSummary::default();
        let mut previous_parent = PathBuf::new();
        let mut parent_dir = directory.clone();
        let mut buffer = vec![0_u8; 64 * 1024];

        while let Some(entry) = reader.next_header("extract")? {
            budget.member()?;
            let info = reader.describe_entry(entry);
            declared.add(info.is_file, info.size, request.limits)?;
            reader.check_extractable(entry)?;
            let destination = crate::backend::archive::policy::destination(root, &info.path)?;
            let relative = destination
                .strip_prefix(root)
                .map_err(|_| ArchiveError::UnsafePath(info.path.clone()))?;

            if info.is_dir {
                directory
                    .descend(relative, true)
                    .map_err(|err| super::directory_walk::directory_failure(&destination, &err))?;
                reader.skip_member("extract")?;
            } else if info.is_file {
                let (Some(name), Some(parent)) = (relative.file_name(), relative.parent()) else {
                    return Err(ArchiveError::UnsafePath(info.path));
                };
                if parent != previous_parent {
                    parent_dir = directory.descend(parent, true).map_err(|err| {
                        super::directory_walk::directory_failure(&destination, &err)
                    })?;
                    previous_parent.clear();
                    previous_parent.push(parent);
                }
                let mut file = parent_dir.create_file(name).map_err(|err| {
                    if err.kind() == std::io::ErrorKind::AlreadyExists {
                        ArchiveError::OutputConflict(destination.clone())
                    } else {
                        reader.io_failure(&destination, err)
                    }
                })?;
                let written =
                    reader.stream_member("extract", &mut budget, &mut buffer, |data| {
                        file.write_all(data)
                            .map_err(|err| reader.io_failure(&destination, err))
                    })?;
                if info.size.is_some_and(|expected| expected != written) {
                    return Err(ArchiveError::CorruptArchive("member size mismatch".into()));
                }
                result.bytes_written += written;
            } else {
                reader.skip_member("extract")?;
                result.skipped += 1;
                continue;
            }

            result.entries += 1;
        }

        Ok(result)
    }

    /// Advance past the current member without reading it.
    fn skip_member(&self, operation: &str) -> Result<(), ArchiveError> {
        // SAFETY: `self.inner` is live for the duration of the call.
        let code = unsafe { raw::archive_read_data_skip(self.inner.as_ptr()) };
        if code < 0 {
            return Err(self.read_failure(code, operation));
        }
        Ok(())
    }

    /// Charge each decoded chunk before passing it to the consumer.
    fn stream_member(
        &self,
        operation: &str,
        budget: &mut super::super::budget::ExtractionBudget,
        buffer: &mut [u8],
        mut consume: impl FnMut(&[u8]) -> Result<(), ArchiveError>,
    ) -> Result<u64, ArchiveError> {
        let mut written = 0_u64;

        loop {
            let count = self.read_chunk(operation, buffer)?;
            if count == 0 {
                break;
            }

            budget.output(count as u64)?;
            consume(&buffer[..count])?;
            written += count as u64;
        }

        Ok(written)
    }

    /// Decode the next part of the current member. Zero means its end.
    fn read_chunk(&self, operation: &str, buffer: &mut [u8]) -> Result<usize, ArchiveError> {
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
            return Err(self.read_failure(read as std::os::raw::c_int, operation));
        }
        Ok(read as usize)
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

fn entry_kind(entry: *mut raw::ArchiveEntry) -> (bool, bool) {
    // SAFETY: the caller holds a live header. PAX can put a body on a hard
    // link, in which case libarchive also sets the regular-file type bit.
    unsafe {
        if raw::archive_entry_hardlink_is_set(entry) != 0 {
            return (false, false);
        }
        let kind = raw::archive_entry_filetype(entry) & raw::AE_IFMT;
        (kind == raw::AE_IFDIR, kind == raw::AE_IFREG)
    }
}

fn entry_size(entry: *mut raw::ArchiveEntry) -> Option<u64> {
    // SAFETY: The entry belongs to a live reader at its current header.
    unsafe {
        if raw::archive_entry_size_is_set(entry) == 0 {
            None
        } else {
            u64::try_from(raw::archive_entry_size(entry)).ok()
        }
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
        LIVE.set(LIVE.get() - 1);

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
        if wide.contains(&0) {
            return raw::ARCHIVE_FATAL;
        }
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

/// How many readers are alive on the current test thread.
#[cfg(test)]
fn live() -> usize {
    LIVE.get()
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod tests;
