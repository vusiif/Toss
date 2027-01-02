//! What Toss does with an input it classified as an archive.
//!
//! §9's chain lands here: dispatch decides *this is an archive*, this module
//! decides *where it goes* and *what to ask for*, and the router decides
//! *which compiled backend* does it (§1, §7). Nothing below this file knows
//! how an archive is decoded — that is the backend's business (§11).

use std::path::{Path, PathBuf};

#[cfg(feature = "archive")]
use crate::backend::archive::{self, ArchiveFormat, ArchiveInput, ExtractRequest};
use crate::core::error::TossError;
#[cfg(feature = "archive")]
use crate::core::log;
use crate::core::password::PasswordSource;

/// List from the archive headers alone. Quote untrusted paths so a member
/// cannot inject a second row or send terminal control sequences.
pub fn list(path: &Path, passwords: PasswordSource) -> Result<(), TossError> {
    list_with_options(path, &crate::cli::ListOptions::default(), passwords)
}

pub fn list_with_options(
    path: &Path,
    options: &crate::cli::ListOptions,
    passwords: PasswordSource,
) -> Result<(), TossError> {
    #[cfg(not(feature = "archive"))]
    {
        let _ = (path, options, passwords);
        Err(TossError::not_implemented("archive listing"))
    }
    #[cfg(feature = "archive")]
    {
        use std::io::{BufWriter, Write};

        if !crate::core::input::metadata(path)?.is_file() {
            return Err(TossError::invalid_arguments(
                "list requires an archive file",
            ));
        }
        let router = archive::router();
        let backend = router
            .select(ArchiveFormat::Unknown, false)
            .ok_or_else(|| TossError::not_implemented("archive listing"))?;
        let entries = super::password::with_password(passwords, |password| {
            backend
                .list(&ArchiveInput::single(path), password)
                .map_err(|err| match err {
                    archive::ArchiveError::BudgetExceeded(context) => {
                        TossError::other(format!("archive listing limit exceeded: {context}"))
                    }
                    other => super::translate(other, path),
                })
        })?;
        let matches = |entry: &archive::ArchiveEntry| match &options.filter {
            Some(filter) => entry.path.to_string_lossy().contains(filter.as_str()),
            None => true,
        };
        let mut out = BufWriter::new(std::io::stdout().lock());
        if options.json {
            write!(out, "{{\"archive\":").map_err(TossError::Io)?;
            crate::core::json::write_str(&mut out, &path.to_string_lossy())
                .map_err(TossError::Io)?;
            write!(out, ",\"entries\":[").map_err(TossError::Io)?;
            let mut first = true;
            for entry in entries.into_iter().filter(matches) {
                if !first {
                    write!(out, ",").map_err(TossError::Io)?;
                }
                first = false;
                let kind = if entry.is_dir {
                    "dir"
                } else if entry.is_file {
                    "file"
                } else {
                    "other"
                };
                write!(out, "{{\"type\":\"{kind}\",\"size\":").map_err(TossError::Io)?;
                match entry.size {
                    Some(n) => write!(out, "{n}").map_err(TossError::Io)?,
                    None => write!(out, "null").map_err(TossError::Io)?,
                }
                write!(out, ",\"path\":").map_err(TossError::Io)?;
                crate::core::json::write_str(&mut out, &entry.path.to_string_lossy())
                    .map_err(TossError::Io)?;
                write!(out, "}}").map_err(TossError::Io)?;
            }
            writeln!(out, "]}}").map_err(TossError::Io)?;
        } else {
            writeln!(out, "Archive: {path:?}").map_err(TossError::Io)?;
            for entry in entries.into_iter().filter(matches) {
                let kind = if entry.is_dir {
                    "dir"
                } else if entry.is_file {
                    "file"
                } else {
                    "other"
                };
                let size = entry.size.map_or_else(|| "-".to_owned(), |n| n.to_string());
                writeln!(out, "{kind}\t{size}\t{:?}", entry.path).map_err(TossError::Io)?;
            }
        }
        out.flush().map_err(TossError::Io)
    }
}

/// Report success only after the final member and compression trailer.
pub fn verify(path: &Path, passwords: PasswordSource) -> Result<(), TossError> {
    #[cfg(not(feature = "archive"))]
    {
        let _ = (path, passwords);
        Err(TossError::not_implemented("archive verification"))
    }
    #[cfg(feature = "archive")]
    {
        use std::io::Write;

        if !crate::core::input::metadata(path)?.is_file() {
            return Err(TossError::invalid_arguments(
                "test requires an archive file",
            ));
        }
        let router = archive::router();
        let backend = router
            .select(ArchiveFormat::Unknown, false)
            .ok_or_else(|| TossError::not_implemented("archive verification"))?;
        let count = super::password::with_password(passwords, |password| {
            backend
                .verify(&ArchiveInput::single(path), password)
                .map_err(|err| match err {
                    archive::ArchiveError::BudgetExceeded(context) => {
                        TossError::other(format!("archive verification limit exceeded: {context}"))
                    }
                    archive::ArchiveError::SparseTarMember => {
                        TossError::not_implemented("verifying sparse TAR members")
                    }
                    other => super::translate(other, path),
                })
        })?;
        writeln!(std::io::stdout().lock(), "Tested {path:?}: {count} entries")
            .map_err(TossError::Io)
    }
}

/// Verify a standalone `.gz` or `.xz` file by streaming it to a sink under the
/// default output cap and checking the compression trailer.
pub fn verify_compressed(path: &Path) -> Result<(), TossError> {
    #[cfg(not(feature = "archive"))]
    {
        let _ = path;
        Err(TossError::not_implemented("file decompression"))
    }
    #[cfg(feature = "archive")]
    {
        use std::io::Write;

        if !crate::core::input::metadata(path)?.is_file() {
            return Err(TossError::invalid_arguments(
                "test requires a compressed file",
            ));
        }
        let limits = archive::budget::ExtractionLimits::default();
        let limit = limits.file_bytes.min(limits.total_bytes);
        let bytes = archive::libarchive::reader::compressed::decode_single_file(
            path,
            std::io::sink(),
            limit,
        )
        .map_err(|err| match err {
            archive::ArchiveError::BudgetExceeded(context) => TossError::other(format!(
                "decompression verification limit exceeded: {context}"
            )),
            other => super::translate(other, path),
        })?;
        writeln!(std::io::stdout().lock(), "Tested {path:?}: {bytes} bytes").map_err(TossError::Io)
    }
}

/// Decompress a standalone `.gz` or `.xz` file beside itself without
/// replacing an existing output file.
pub fn decompress(path: &Path, options: crate::cli::ExtractOptions) -> Result<(), TossError> {
    #[cfg(not(feature = "archive"))]
    {
        let _ = (path, options);
        Err(TossError::not_implemented("file decompression"))
    }
    #[cfg(feature = "archive")]
    {
        use std::fs::File;
        use std::io::BufWriter;

        if options.password_stdin {
            return Err(TossError::invalid_arguments(
                "--password-stdin is not supported for standalone .gz/.xz files",
            ));
        }
        if !crate::core::input::metadata(path)?.is_file() {
            return Err(TossError::invalid_arguments(
                "extract requires a compressed file",
            ));
        }
        let destination = compressed_output_path(path);
        let parent = super::canonical_parent(&destination)?;
        let destination = parent.join(
            destination
                .file_name()
                .ok_or_else(|| TossError::invalid_arguments("input has no output name"))?,
        );
        super::check_output_absent(&destination)?;

        let stage = tempfile::Builder::new()
            .prefix(".toss-decompress-")
            .tempdir_in(&parent)
            .map_err(|err| TossError::from_io(&parent, err))?;
        let temporary = stage.path().join("output");
        let limit = options.limits.file_bytes.min(options.limits.total_bytes);
        let outcome = File::create(&temporary)
            .map_err(|err| TossError::from_io(&temporary, err))
            .and_then(|file| {
                let mut writer = BufWriter::new(file);
                let bytes = archive::libarchive::reader::compressed::decode_single_file(
                    path,
                    &mut writer,
                    limit,
                )
                .map_err(|err| super::translate(err, path))?;
                drop(writer);
                super::publish_no_replace(&temporary, &destination)?;
                Ok(bytes)
            });

        match outcome {
            Ok(bytes) => {
                log::out(&format!(
                    "Decompressed {} bytes to {}",
                    bytes,
                    crate::core::error::shown(&destination).display()
                ));
                Ok(())
            }
            Err(err) => {
                let residual = stage.path().to_path_buf();
                if let Err(cleanup) = stage.close() {
                    return Err(TossError::other(format!(
                        "{err}; could not remove this operation's temporary output {}: {cleanup}",
                        crate::core::error::shown(&residual).display()
                    )));
                }
                Err(err)
            }
        }
    }
}

/// Extract `archive` beside itself: `foo.7z` becomes `foo/` (§21).
pub fn extract(archive: &Path, passwords: PasswordSource) -> Result<(), TossError> {
    extract_with_options(archive, crate::cli::ExtractOptions::default(), passwords)
}

pub fn extract_with_options(
    archive: &Path,
    options: crate::cli::ExtractOptions,
    passwords: PasswordSource,
) -> Result<(), TossError> {
    #[cfg(not(feature = "archive"))]
    {
        let _ = (archive, options, passwords);
        Err(TossError::not_implemented("archive extraction"))
    }
    #[cfg(feature = "archive")]
    super::password::with_password(passwords, |password| {
        extract_once(archive, options, password)
    })
}

#[cfg(feature = "archive")]
fn extract_once(
    archive: &Path,
    options: crate::cli::ExtractOptions,
    password: Option<&crate::core::password::Password>,
) -> Result<(), TossError> {
    if !crate::core::input::metadata(archive)?.is_file() {
        return Err(TossError::invalid_arguments(
            "extract requires an archive file",
        ));
    }
    let destination = output_root(archive);
    let parent = super::canonical_parent(&destination)?;
    let destination = parent.join(
        destination
            .file_name()
            .ok_or_else(|| TossError::invalid_arguments("archive has no output name"))?,
    );
    super::check_output_absent(&destination)?;
    let router = crate::backend::archive::router();
    let backend = router
        .select(ArchiveFormat::Unknown, false)
        .ok_or_else(|| TossError::not_implemented("archive extraction"))?;
    let input = ArchiveInput::single(archive.to_path_buf());
    let limits_fit = || {
        crate::platform::archive_fs::disk_space(&parent).is_ok_and(|disk| {
            options
                .limits
                .fits_space(disk.available, disk.allocation_unit, options.reserve_bytes)
        })
    };
    if let Some(summary) = backend
        .preflight(&input, password, options.limits, &limits_fit)
        .map_err(|err| super::translate(err, archive))?
    {
        check_space(&parent, summary, options)?;
    }
    // Same-volume staging: no second full copy at commit. TempDir owns only
    // this newly created unique directory; never clean the final target.
    let stage = tempfile::Builder::new()
        .prefix(".toss-extract-")
        .tempdir_in(&parent)
        .map_err(|err| TossError::from_io(&parent, err))?;
    let request = ExtractRequest {
        input,
        output_root: stage.path().to_path_buf(),
        limits: options.limits,
        password: password.cloned(),
    };
    let result = backend
        .extract(&request)
        .map_err(|err| super::translate(err, archive))
        .and_then(|result| {
            super::publish_no_replace(stage.path(), &destination)?;
            Ok(result)
        });
    match result {
        Ok(result) => {
            let _ = stage.keep();
            log::out(&format!(
                "Extracted {} entries to {}",
                result.entries,
                crate::core::error::shown(&destination).display()
            ));
            if result.skipped > 0 {
                log::out(&format!(
                    "Skipped {} entries: links, devices and special files are not restored",
                    result.skipped
                ));
            }
            Ok(())
        }
        Err(err) => {
            let residual = stage.path().to_path_buf();
            if let Err(cleanup) = stage.close() {
                return Err(TossError::other(format!(
                    "{err}; could not remove this operation's temporary output {}: {cleanup}",
                    crate::core::error::shown(&residual).display()
                )));
            }
            Err(err)
        }
    }
}

#[cfg(feature = "archive")]
fn check_space(
    parent: &Path,
    summary: archive::budget::ArchiveSummary,
    options: crate::cli::ExtractOptions,
) -> Result<(), TossError> {
    use archive::budget::space_required;
    // A full scan can take a while. Refresh the estimate before staging.
    let disk = crate::platform::archive_fs::disk_space(parent);
    let required = disk
        .as_ref()
        .ok()
        .and_then(|disk| space_required(summary, disk.allocation_unit, options.reserve_bytes));
    let risk = match (required, disk.as_ref().ok()) {
        _ if summary.incomplete => Some(format!(
            "Archive preflight time limit reached after {} entries. The disk estimate is incomplete.",
            summary.entries
        )),
        (Some(required), Some(disk)) if required <= disk.available => None,
        (Some(required), Some(disk)) => Some(format!(
            "Estimated output plus reserve: {required} bytes; target volume available: {} bytes.",
            disk.available
        )),
        _ => Some(format!(
            "Cannot reliably estimate disk requirements: {} declared bytes, {} regular files with unknown sizes. {}",
            summary.declared_bytes,
            summary.unknown_sizes,
            disk.as_ref()
                .err()
                .map(|err| format!("Space query failed: {err}."))
                .unwrap_or_default()
        )),
    };
    if let Some(risk) = risk {
        eprintln!(
            "Warning: {risk} Extraction may exhaust disk space. Hard output limits remain active."
        );
        if !options.accept_space_risk {
            confirm_space_risk()?;
        }
    }
    Ok(())
}

#[cfg(feature = "archive")]
fn confirm_space_risk() -> Result<(), TossError> {
    use std::io::{BufRead, IsTerminal, Read, Write};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Err(TossError::other(
            "space risk requires an interactive confirmation; use extract --accept-space-risk to explicitly accept it (hard limits still apply)",
        ));
    }
    eprint!("Continue? [y/N] ");
    std::io::stderr().flush().map_err(TossError::Io)?;
    let mut answer = Vec::new();
    stdin
        .lock()
        .take(16)
        .read_until(b'\n', &mut answer)
        .map_err(TossError::Io)?;
    if answer.ends_with(b"\n") && answer.trim_ascii().eq_ignore_ascii_case(b"y") {
        Ok(())
    } else {
        Err(TossError::other(
            "extraction cancelled before output was created",
        ))
    }
}

/// `foo.7z` to `foo`, next to the archive (§21).
///
/// Strip the whole compound extension for `foo.tar.gz` and `foo.tar.xz`.
///
/// A file with no extension at all — recognised by its contents rather than
/// by a suffix — would otherwise strip down to its own name and collide with
/// the input, so it gets a deterministic suffix instead of a failure.
#[cfg_attr(not(feature = "archive"), allow(dead_code))]
fn output_root(archive: &Path) -> PathBuf {
    let Some(file_name) = archive.file_name() else {
        return archive.to_path_buf();
    };

    if let Some(stem) = crate::detection::compressed_tar_stem(archive)
        .or_else(|| archive.file_stem())
        .filter(|stem| *stem != "." && *stem != "..")
        && stem != file_name
    {
        return archive.with_file_name(stem);
    }

    let mut fallback = file_name.to_os_string();
    fallback.push("-extracted");
    archive.with_file_name(fallback)
}

/// `server.log.gz` -> `server.log`, `dump.sql.xz` -> `dump.sql` beside the
/// input file. Falls back to `<name>-decompressed` if stripping would yield
/// `.`, `..`, or the input name itself.
#[cfg_attr(not(feature = "archive"), allow(dead_code))]
fn compressed_output_path(path: &Path) -> PathBuf {
    let Some(file_name) = path.file_name() else {
        return path.to_path_buf();
    };

    if let Some(stem) = path
        .file_stem()
        .filter(|stem| *stem != "." && *stem != "..")
        && stem != file_name
    {
        return path.with_file_name(stem);
    }

    let mut fallback = file_name.to_os_string();
    fallback.push("-decompressed");
    path.with_file_name(fallback)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{compressed_output_path, output_root};

    #[test]
    fn the_output_directory_sits_beside_the_archive_with_its_name() {
        // §21's rule, stated as a test because §21 asks for exactly that.
        //
        // Forward slashes only: a backslash is a separator on Windows and an
        // ordinary character on Unix, so a Windows-shaped path here would
        // assert one platform's rules on the other (§22) — which is exactly
        // how this test failed on Linux the first time.
        let cases = [
            ("/home/x/archive.zip", "archive"),
            ("./relative/movie.rar", "movie"),
            ("./relative/backup.TAR.GZ", "backup"),
            ("./relative/backup.TAR.XZ", "backup"),
            ("./relative/backup.v2.tgz", "backup.v2"),
            ("./relative/..tar.gz", "..tar.gz-extracted"),
            ("./relative/..zip", "..zip-extracted"),
            ("./relative/...zip", "...zip-extracted"),
        ];

        for (input, expected) in cases {
            let destination = output_root(Path::new(input));
            assert_eq!(
                destination.file_name().and_then(|name| name.to_str()),
                Some(expected),
                "wrong destination for {input}"
            );
        }
    }

    /// Split out because the path only means a directory on Windows.
    #[cfg(windows)]
    #[test]
    fn a_windows_path_keeps_its_directory_and_strips_the_suffix() {
        let destination = output_root(Path::new(r"D:\Downloads\foo.7z"));

        assert_eq!(
            destination.file_name().and_then(|name| name.to_str()),
            Some("foo")
        );
        assert_eq!(
            destination.parent().and_then(|parent| parent.to_str()),
            Some(r"D:\Downloads")
        );
    }

    #[test]
    fn a_file_with_no_extension_does_not_collide_with_itself() {
        // Recognised by content rather than suffix, so stripping yields the
        // input's own name — which would make the destination the input.
        let destination = output_root(Path::new("/tmp/magic-archive"));

        assert_ne!(
            destination,
            PathBuf::from("/tmp/magic-archive"),
            "the destination must differ from the input"
        );
        assert_eq!(
            destination.file_name().and_then(|name| name.to_str()),
            Some("magic-archive-extracted")
        );
    }

    #[test]
    fn a_hidden_file_keeps_a_usable_name() {
        // `.7z` is a dotfile to Rust, not an extension, so the strip is a no-op
        // and the suffix branch has to catch it.
        let destination = output_root(Path::new("/tmp/.7z"));

        assert_ne!(destination, PathBuf::from("/tmp/.7z"));
    }

    #[test]
    fn standalone_compressed_output_strips_outer_suffix_safely() {
        let cases = [
            ("/tmp/server.log.gz", "server.log"),
            ("/tmp/dump.sql.XZ", "dump.sql"),
            ("/tmp/README.gz", "README"),
            ("/tmp/..gz", "..gz-decompressed"),
            ("/tmp/...xz", "...xz-decompressed"),
            ("/tmp/.gz", ".gz-decompressed"),
        ];
        for (input, expected) in cases {
            let destination = compressed_output_path(Path::new(input));
            assert_eq!(
                destination.file_name().and_then(|name| name.to_str()),
                Some(expected),
                "wrong destination for {input}"
            );
        }
    }
}
