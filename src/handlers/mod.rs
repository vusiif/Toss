//! Handlers.
//!
//! A handler states *what* Toss wants to do — extract, compress, view, play —
//! and never calls a platform API itself; it asks a backend for that (§11).
//! Handlers must not import WIC, Direct2D, Cocoa, X11 or any other
//! platform-specific facility directly.
//!
//! Default actions stay on the safe side of the line (§5): read-only, then
//! create new output, then modify original, then delete. Nothing here may
//! become an automatic destructive default.
//!
//! Dispatching lives in `dispatch/`; this module is where handlers themselves
//! are declared. Each is a plain function rather than a registry: there is
//! nothing yet that would justify machinery to look one up (§42).
//!
//! Phases 4 through 7 fill this module.

use std::path::Path;

use crate::backend::archive::ArchiveError;
use crate::core::error::TossError;

pub mod archive;
pub mod directory;
pub mod epub;
pub mod file_parts;
pub mod hash;
pub mod image;
pub mod media;
#[cfg(any(feature = "archive", feature = "pdf"))]
mod password;
pub mod pdf;
pub mod spreadsheet;
#[cfg(feature = "text-reader")]
pub mod text;
pub mod word;

#[cfg(test)]
#[test]
fn handlers_preserve_missing_input_errors_before_opening_a_viewer() {
    let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("missing-toss-handler-input");
    for result in [
        image::view(&missing),
        media::play(&missing),
        directory::compress(&missing),
        word::view(&missing, false),
    ] {
        assert!(matches!(result, Err(TossError::InputNotFound(path)) if path == missing));
    }
    #[cfg(feature = "spreadsheet")]
    for (extension, xlsx) in [("csv", false), ("xlsx", true)] {
        let input = missing.with_extension(extension);
        let result = spreadsheet::view(&input, xlsx);
        assert!(matches!(result, Err(TossError::InputNotFound(path)) if path == input));
    }
}

#[cfg(any(feature = "archive", feature = "file-parts"))]
fn canonical_parent(path: &Path) -> Result<std::path::PathBuf, TossError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::canonicalize(parent).map_err(|err| TossError::from_io(parent, err))
}

fn check_output_absent(target: &Path) -> Result<(), TossError> {
    match std::fs::symlink_metadata(target) {
        Ok(_) => Err(TossError::OutputConflict(target.to_path_buf())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(TossError::from_io(target, err)),
    }
}

/// A preflight check cannot exclude a concurrent writer. Publish atomically.
#[cfg(any(feature = "archive", feature = "file-parts"))]
fn publish_no_replace(staged: &Path, target: &Path) -> Result<(), TossError> {
    crate::platform::archive_fs::rename_no_replace(staged, target).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AlreadyExists
            || std::fs::symlink_metadata(target).is_ok()
        {
            TossError::OutputConflict(target.to_path_buf())
        } else {
            TossError::from_io(target, err)
        }
    })
}

/// Turn a backend failure into something Toss can report (§23).
///
/// Lives here rather than in either handler because both ask the archive
/// backend for something, and the wording a user sees must not depend on
/// which of the two asked. The path is added at this layer because it is the
/// one that knows which input was being worked on; a backend deep inside
/// extraction only knows what went wrong.
pub(crate) fn translate(err: ArchiveError, path: &Path) -> TossError {
    match err {
        ArchiveError::BudgetExceeded(context) => {
            TossError::other(format!("archive extraction limit exceeded: {context}"))
        }
        ArchiveError::UnsupportedFormat => TossError::UnsupportedFormat(path.to_path_buf()),
        ArchiveError::Encrypted(context) => TossError::Encrypted {
            path: path.to_path_buf(),
            context: context.to_owned(),
        },
        ArchiveError::PasswordRequired => TossError::PasswordRequired(path.to_path_buf()),
        ArchiveError::WrongPassword => TossError::WrongPassword(path.to_path_buf()),
        ArchiveError::SparseTarMember => TossError::not_implemented(format!(
            "extracting sparse TAR members in {}",
            path.display()
        )),
        ArchiveError::CorruptArchive(context) => TossError::CorruptInput {
            path: path.to_path_buf(),
            context,
        },
        ArchiveError::OutputConflict(target) => TossError::OutputConflict(target),
        ArchiveError::PermissionDenied(target) => TossError::PermissionDenied(target),
        ArchiveError::UnsafePath(entry) => TossError::other(format!(
            "archive entry would escape the output directory: {}",
            entry.display()
        )),
        ArchiveError::BackendFailure(context) => {
            TossError::other(format!("archive backend failed: {context}"))
        }
    }
}
