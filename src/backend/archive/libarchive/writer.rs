//! Owned handle for a libarchive writer.
//!
//! The mirror of [`super::reader::Reader`]: same rule, different direction
//! (§24). Nothing outside this module sees a `*mut Archive` or a
//! `*mut ArchiveEntry`, and both are released on every path — including the
//! ones where a header write fails halfway through.
//!
//! The container is chosen here rather than by the caller, because §46 wants
//! creation and extraction under one abstraction; the caller only decides
//! *which file* to produce (§21).

use std::ffi::{CStr, c_void};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::DropGuard;
use std::os::raw::{c_long, c_uint};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::{SystemTime, UNIX_EPOCH};

use super::directory_walk::{directory_failure, io_failure, walk_tree};
use super::raw;
use crate::backend::archive::types::ArchiveError;
use crate::platform::archive_fs::{ArchiveDir, MemberKind};

/// Owned handle for a libarchive writer.
pub struct Writer {
    inner: NonNull<raw::Archive>,
    // The address passed to libarchive stays valid through archive_write_free.
    file: NonNull<File>,
    /// Kept so a failed write can name the destination it could not produce.
    output: PathBuf,
}

impl Writer {
    /// Open `output` for writing a 7z archive.
    pub fn seven_zip(output: PathBuf) -> Result<Self, ArchiveError> {
        // Before any conversion: member names travel through the C locale on
        // Linux, and a pack never builds a reader that would have pinned it
        // for us (§22).
        super::pin_utf8_locale();

        // SAFETY: `archive_write_new` returns null or a handle only
        // `archive_write_free` may take back; every early return below frees
        // it before propagating, so a failure never leaks one.
        unsafe {
            let archive = raw::archive_write_new();
            let inner = NonNull::new(archive).ok_or_else(|| {
                ArchiveError::BackendFailure("archive_write_new returned null".to_owned())
            })?;

            let format = raw::archive_write_set_format_7zip(inner.as_ptr());
            if format < 0 {
                let detail = error_string(inner.as_ptr());
                raw::archive_write_free(inner.as_ptr());
                return Err(ArchiveError::BackendFailure(format!(
                    "cannot select the 7z format: {detail}"
                )));
            }

            let file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
            {
                Ok(file) => NonNull::from(Box::leak(Box::new(file))),
                Err(err) => {
                    raw::archive_write_free(inner.as_ptr());
                    return Err(match err.kind() {
                        io::ErrorKind::AlreadyExists => ArchiveError::OutputConflict(output),
                        _ => io_failure(&output, &err),
                    });
                }
            };
            raw::archive_write_set_bytes_in_last_block(inner.as_ptr(), 1);
            let opened = raw::archive_write_open2(
                inner.as_ptr(),
                file.as_ptr().cast(),
                None,
                write_block,
                None,
                None,
            );
            if opened < 0 {
                let detail = error_string(inner.as_ptr());
                raw::archive_write_free(inner.as_ptr());
                drop(Box::from_raw(file.as_ptr()));
                return Err(ArchiveError::BackendFailure(format!(
                    "cannot create {}: {detail}",
                    output.display()
                )));
            }

            Ok(Self {
                inner,
                file,
                output,
            })
        }
    }

    /// Add a directory member. No data follows a directory header.
    pub fn add_directory(
        &self,
        relative: &Path,
        modified: Option<(i64, c_long)>,
    ) -> Result<(), ArchiveError> {
        self.add_member(relative, Some(0), true, modified)
    }

    /// Add a regular file and stream `stream` in, returning bytes written.
    ///
    /// `relative` is the name as it should appear inside the archive — Toss
    /// decides that (§16); the backend only records what it is told.
    /// `modified` is the timestamp of the file on disk, carried by the caller
    /// rather than looked up from `relative`, which is a name that exists only
    /// inside the archive and would resolve to nothing (§30).
    pub fn add_file(
        &self,
        relative: &Path,
        stream: &mut dyn Read,
        size: u64,
        modified: Option<(i64, c_long)>,
    ) -> Result<u64, ArchiveError> {
        if size > i64::MAX as u64 {
            return Err(ArchiveError::BackendFailure(format!(
                "{relative:?}: file is too large for an archive entry"
            )));
        }
        self.add_member(relative, Some(size), false, modified)?;
        stream_member(relative, stream, size, |bytes| {
            // SAFETY: `self.inner` is a live writer and `bytes` is valid
            // for the duration of the call.
            let code = unsafe {
                raw::archive_write_data(self.inner.as_ptr(), bytes.as_ptr().cast(), bytes.len())
            };
            if code < 0 {
                return Err(self.write_failure(code, "write data"));
            }
            Ok(code as usize)
        })
    }

    /// Flush and close the archive.
    ///
    /// Errors surface here rather than being swallowed by `Drop`: the caller
    /// has to know whether the file on disk is complete.
    pub fn finish(&mut self) -> Result<(), ArchiveError> {
        // SAFETY: `self.inner` is live for the duration of the call.
        let code = unsafe { raw::archive_write_close(self.inner.as_ptr()) };
        if code < 0 {
            return Err(self.write_failure(code, "close"));
        }
        Ok(())
    }

    /// Add everything under `source`, naming members relative to it.
    ///
    /// Returns `(entries written, entries skipped)`.
    ///
    /// Symbolic links and anything that is neither a file nor a directory are
    /// skipped rather than followed: following a link could read outside the
    /// tree the user pointed at, and storing one would produce an archive
    /// that Toss's own extraction refuses to restore (§17). Both sides leave
    /// them out and both report the count, so the omission is visible.
    ///
    /// Children are sorted, so the same directory produces the same archive
    /// byte for byte — otherwise every run would differ by directory order
    /// alone and no diff of two outputs could be trusted.
    pub fn add_tree(&self, source: &Path) -> Result<(u64, u64), ArchiveError> {
        let root = ArchiveDir::open(source).map_err(|err| directory_failure(source, &err))?;
        walk_tree(&root, source, |relative, metadata| {
            let modified = metadata.modified.and_then(modified_from);
            if metadata.kind == MemberKind::Directory {
                self.add_directory(relative, modified)
            } else {
                let mut stream = root
                    .open_file(relative, metadata.len)
                    .map_err(|err| io_failure(&source.join(relative), &err))?;
                self.add_file(relative, &mut stream, metadata.len, modified)
                    .map(|_| ())
            }
        })
    }

    fn add_member(
        &self,
        relative: &Path,
        size: Option<u64>,
        is_dir: bool,
        modified: Option<(i64, c_long)>,
    ) -> Result<(), ArchiveError> {
        // SAFETY: libarchive returns null or a newly owned entry handle.
        let entry = unsafe { raw::archive_entry_new() };
        let entry = NonNull::new(entry).ok_or_else(|| {
            ArchiveError::BackendFailure("archive_entry_new returned null".into())
        })?;
        let entry = DropGuard::new(entry, |entry| {
            // SAFETY: this guard owns the handle returned by archive_entry_new.
            unsafe { raw::archive_entry_free(entry.as_ptr()) };
        });
        let entry_ptr = entry.as_ptr();
        let filetype = if is_dir { raw::AE_IFDIR } else { raw::AE_IFREG };

        // SAFETY: the writer and entry are live. Libarchive borrows the
        // entry for these calls, and the guard frees it on every exit.
        unsafe {
            set_entry_name(entry_ptr, relative)?;
            raw::archive_entry_set_size(entry_ptr, size.unwrap_or(0) as i64);
            raw::archive_entry_set_filetype(entry_ptr, filetype as c_uint);
            if let Some((seconds, nanos)) = modified {
                raw::archive_entry_set_mtime(entry_ptr, seconds, nanos);
            }

            let code = raw::archive_write_header(self.inner.as_ptr(), entry_ptr);
            if code < 0 {
                return Err(self.write_failure(code, "write header"));
            }
        }

        Ok(())
    }

    /// `code` is whatever the failed call returned: `int` for the header and
    /// close family, `la_ssize_t` for the data write (§31).
    fn write_failure(&self, code: impl std::fmt::Display, what: &str) -> ArchiveError {
        // SAFETY: `self.inner` is a live writer; `error_string` copies the
        // text out before anything can be freed (§31).
        let detail = unsafe { error_string(self.inner.as_ptr()) };

        // A refused open and a read-only destination both arrive as a
        // libarchive message; §24 gives permission problems their own exit
        // code because that is the one a user can act on.
        let lower = detail.to_ascii_lowercase();
        if lower.contains("permission denied") || lower.contains("read-only") {
            return ArchiveError::PermissionDenied(self.output.clone());
        }

        ArchiveError::BackendFailure(if detail.is_empty() {
            format!("{what} failed with status {code}")
        } else {
            format!("{what}: {detail}")
        })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: `inner` came from `archive_write_new`, this type is neither
        // `Copy` nor `Clone`, so the free runs exactly once. The header says
        // freeing implies a close, so a writer dropped without `finish()` —
        // an error path — still flushes.
        unsafe {
            raw::archive_write_free(self.inner.as_ptr());
            drop(Box::from_raw(self.file.as_ptr()));
        }
    }
}

/// Give libarchive the member name, in the form it will not re-interpret on
/// the way into the archive.
///
/// On Unix the bytes pass through untouched: they already *are* the native
/// character set libarchive converts from, so a name the filesystem accepted
/// survives (§22).
///
/// On Windows they must not. The 7z container stores UTF-16, and libarchive
/// reaches it by converting the multibyte pathname **from the current ANSI
/// code page** — which is never UTF-8. Feeding it UTF-8 bytes mangled every
/// non-ASCII name in the archive, which is precisely what §22 exists to
/// prevent; passing wide characters takes that conversion out of the locale's
/// hands. A name holding an interior NUL has no C-string form at all, so it
/// is refused rather than written back truncated (§16, §23).
///
/// # Safety
///
/// `entry` must be live and writable for the duration of this call.
unsafe fn set_entry_name(entry: *mut raw::ArchiveEntry, path: &Path) -> Result<(), ArchiveError> {
    #[cfg(not(windows))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let name = CString::new(path.as_os_str().as_bytes())
            .map_err(|err| ArchiveError::BackendFailure(format!("{}: {err}", path.display())))?;

        // SAFETY: `entry` is a live handle only `archive_entry_free` may take,
        // and `name` is NUL-terminated and outlives the call.
        unsafe { raw::archive_entry_set_pathname(entry, name.as_ptr()) };
        Ok(())
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(ArchiveError::BackendFailure(format!(
                "path cannot be represented in an archive: {}",
                path.display()
            )));
        }
        wide.push(0);

        // SAFETY: `entry` is a live handle only `archive_entry_free` may take,
        // and `wide` is NUL-terminated and outlives the call.
        unsafe { raw::archive_entry_copy_pathname_w(entry, wide.as_ptr()) };
        Ok(())
    }
}

unsafe extern "C" fn write_block(
    _: *mut raw::Archive,
    context: *mut c_void,
    buffer: *const c_void,
    len: usize,
) -> isize {
    if len == 0 {
        return 0;
    }
    let Ok(written) = isize::try_from(len) else {
        return -1;
    };
    // SAFETY: The writer owns the file until libarchive closes and frees it.
    // Libarchive owns the readable buffer for the duration of this call.
    let (file, bytes) = unsafe {
        (
            &mut *context.cast::<File>(),
            std::slice::from_raw_parts(buffer.cast(), len),
        )
    };
    match file.write_all(bytes) {
        Ok(()) => written,
        Err(_) => -1,
    }
}

#[cfg(test)]
#[test]
fn fallback_writer_creates_and_preserves_an_existing_archive() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("归档.7z");
    let mut writer = Writer::seven_zip(path.clone()).unwrap();
    writer
        .add_file(Path::new("entry.txt"), &mut &b"hello"[..], 5, None)
        .unwrap();
    writer.finish().unwrap();
    drop(writer);
    let original = std::fs::read(&path).unwrap();
    let entries = super::reader::Reader::list(&path).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, Path::new("entry.txt"));
    assert!(matches!(
        Writer::seven_zip(path.clone()),
        Err(ArchiveError::OutputConflict(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

/// When this entry was last modified, as `(seconds, nanos)` since the epoch.
///
/// Absent rather than defaulted to "now": a timestamp Toss does not know is
/// better left unset than invented (§30). A time before the epoch has no
/// `duration_since` answer and is left unset too, rather than wrapping.
fn modified_from(modified: SystemTime) -> Option<(i64, c_long)> {
    let since_epoch = modified.duration_since(UNIX_EPOCH).ok()?;

    Some((
        since_epoch.as_secs() as i64,
        since_epoch.subsec_nanos() as c_long,
    ))
}

/// The header declares an exact length. Never let the backend silently truncate
/// growing input or pad shrinking input; neither is a successful backup.
fn stream_member(
    relative: &Path,
    stream: &mut dyn Read,
    size: u64,
    mut write: impl FnMut(&[u8]) -> Result<usize, ArchiveError>,
) -> Result<u64, ArchiveError> {
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let count = match stream.read(&mut buffer) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result.map_err(|err| io_failure(relative, &err))?,
        };
        if count == 0 {
            if total != size {
                return Err(ArchiveError::BackendFailure(format!(
                    "{relative:?}: source length changed (expected {size} bytes, read {total})"
                )));
            }
            return Ok(total);
        }
        if count as u64 > size - total {
            return Err(ArchiveError::BackendFailure(format!(
                "{relative:?}: source grew beyond its declared length of {size} bytes"
            )));
        }
        let mut pending = &buffer[..count];
        while !pending.is_empty() {
            let written = write(pending)?;
            if written == 0 || written > pending.len() {
                return Err(ArchiveError::BackendFailure(format!(
                    "{relative:?}: archive writer returned invalid progress ({written} of {} bytes)",
                    pending.len()
                )));
            }
            pending = &pending[written..];
        }
        total += count as u64; // Bounded by size before writing.
    }
}

/// Borrow libarchive's own words while the writer is still alive (§31).
///
/// # Safety
///
/// `archive` must be a live, non-freed writer.
unsafe fn error_string(archive: *mut raw::Archive) -> String {
    // SAFETY: the caller guarantees the writer is alive, and this copies the
    // text out before anything is freed.
    unsafe {
        let text = raw::archive_error_string(archive);
        if text.is_null() {
            return String::new();
        }
        CStr::from_ptr(text).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod reliability_tests {
    use super::super::directory_walk::collect_entries;
    use super::*;
    use std::io::{Cursor, Error, ErrorKind};

    #[test]
    fn iteration_error_is_not_a_skipped_entry() {
        let entries = [
            Ok("first"),
            Err(Error::other("injected directory failure")),
            Ok("last"),
        ];
        let err = collect_entries(Path::new("source-directory"), entries).unwrap_err();
        assert!(format!("{err:?}").contains("source-directory"));
        assert!(format!("{err:?}").contains("injected directory failure"));
        assert!(matches!(
            collect_entries::<()>(
                Path::new("denied"),
                [Err(Error::from(ErrorKind::PermissionDenied))]
            ),
            Err(ArchiveError::PermissionDenied(_))
        ));
    }

    #[test]
    fn partial_writes_preserve_every_byte_and_zero_progress_fails() {
        let bytes = vec![42; 70_001];
        let mut output = Vec::new();
        let count = stream_member(
            Path::new("member"),
            &mut Cursor::new(&bytes),
            bytes.len() as u64,
            |chunk| {
                let count = chunk.len().min(2048);
                output.extend_from_slice(&chunk[..count]);
                Ok(count)
            },
        )
        .unwrap();
        assert_eq!(count, bytes.len() as u64);
        assert_eq!(output, bytes);
        for progress in [0, 2] {
            assert!(
                stream_member(Path::new("member"), &mut Cursor::new(b"x"), 1, |_| Ok(
                    progress
                ))
                .is_err()
            );
        }
    }

    #[test]
    fn shrinking_and_growing_sources_are_refused() {
        assert!(
            stream_member(Path::new("member"), &mut Cursor::new(b"short"), 6, |b| Ok(
                b.len()
            ))
            .is_err()
        );
        let mut written = 0;
        assert!(
            stream_member(Path::new("member"), &mut Cursor::new(b"longer"), 5, |b| {
                written += b.len();
                Ok(b.len())
            })
            .is_err()
        );
        assert_eq!(
            written, 0,
            "do not submit bytes exceeding the declared length"
        );
        assert_eq!(
            stream_member(Path::new("empty"), &mut Cursor::new(b""), 0, |_| panic!(
                "empty write"
            ))
            .unwrap(),
            0
        );
    }
}
