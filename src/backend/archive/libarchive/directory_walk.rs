use std::fs::{self, Metadata};
use std::path::Path;

use super::super::types::ArchiveError;

pub(super) fn walk_tree(
    source: &Path,
    mut member: impl FnMut(&Path, &Path, &Metadata) -> Result<(), ArchiveError>,
) -> Result<(u64, u64), ArchiveError> {
    let mut counts = (0, 0);
    visit(source, source, &mut counts, &mut member)?;
    Ok(counts)
}

fn visit(
    root: &Path,
    directory: &Path,
    counts: &mut (u64, u64),
    member: &mut impl FnMut(&Path, &Path, &Metadata) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let read = fs::read_dir(directory).map_err(|err| io_failure(directory, &err))?;
    let mut children = collect_entries(directory, read)?;
    children.sort_by_key(|entry| entry.file_name());

    for child in children {
        let path = child.path();
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let metadata = path
            .symlink_metadata()
            .map_err(|err| io_failure(&path, &err))?;
        if metadata.is_symlink() || !metadata.is_dir() && !metadata.is_file() {
            counts.1 += 1;
            continue;
        }
        member(&path, relative, &metadata)?;
        if metadata.is_dir() {
            visit(root, &path, counts, member)?;
        }
        counts.0 += 1;
    }
    Ok(())
}

/// Read every directory entry, preserving mid-iteration errors and context.
pub(super) fn collect_entries<T>(
    directory: &Path,
    entries: impl IntoIterator<Item = std::io::Result<T>>,
) -> Result<Vec<T>, ArchiveError> {
    entries
        .into_iter()
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|err| io_failure(directory, &err))
}

/// An IO failure during the walk, phrased as the archive error §23 asks for.
///
/// Permission problems get their own variant because §24 gives them their own
/// exit code, and "you may not read that folder" is the one a user can act on.
pub(super) fn io_failure(path: &Path, err: &std::io::Error) -> ArchiveError {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return ArchiveError::PermissionDenied(path.to_path_buf());
    }

    ArchiveError::BackendFailure(format!("{}: {err}", path.display()))
}
