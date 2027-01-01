use std::path::Path;

use super::super::types::ArchiveError;
use crate::platform::archive_fs::{ArchiveDir, MemberKind, MemberMetadata};

/// Far beyond any real tree. The walk recurses, so without a limit a tree
/// nested thousands deep would overflow the stack.
const MAX_DEPTH: usize = 256;

pub(super) fn walk_tree(
    root: &ArchiveDir,
    source: &Path,
    mut member: impl FnMut(&Path, &MemberMetadata) -> Result<(), ArchiveError>,
) -> Result<(u64, u64), ArchiveError> {
    let mut counts = (0, 0);
    visit(root, source, Path::new(""), 0, &mut counts, &mut member)?;
    Ok(counts)
}

fn visit(
    directory: &ArchiveDir,
    source: &Path,
    prefix: &Path,
    depth: usize,
    counts: &mut (u64, u64),
    member: &mut impl FnMut(&Path, &MemberMetadata) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let current = source.join(prefix);
    let read = directory
        .names()
        .map_err(|err| io_failure(&current, &err))?;
    let mut children = collect_entries(&current, read)?;
    children.sort_unstable();

    for name in children {
        let relative = prefix.join(&name);
        let path = source.join(&relative);
        let metadata = directory
            .member_metadata(&name)
            .map_err(|err| io_failure(&path, &err))?;
        match metadata.kind {
            MemberKind::Directory => {
                if depth == MAX_DEPTH {
                    return Err(ArchiveError::BackendFailure(format!(
                        "folders are nested more than {MAX_DEPTH} levels deep in {}",
                        source.display()
                    )));
                }
                let child = directory
                    .child(&name, false)
                    .map_err(|err| directory_failure(&path, &err))?;
                member(&relative, &metadata)?;
                visit(&child, source, &relative, depth + 1, counts, member)?;
            }
            MemberKind::File => member(&relative, &metadata)?,
            MemberKind::Other => {
                counts.1 += 1;
                continue;
            }
        }
        counts.0 += 1;
    }
    Ok(())
}

pub(super) fn directory_failure(path: &Path, err: &std::io::Error) -> ArchiveError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        ArchiveError::UnsafePath(path.to_path_buf())
    } else {
        io_failure(path, err)
    }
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

#[cfg(test)]
#[test]
fn a_tree_nested_too_deeply_is_refused_before_the_stack_runs_out() {
    let scratch = tempfile::tempdir().unwrap();
    let root = ArchiveDir::open(scratch.path()).unwrap();
    let mut directory = root.clone();
    for _ in 0..MAX_DEPTH {
        directory = directory.child("d".as_ref(), true).unwrap();
    }
    assert_eq!(
        walk_tree(&root, scratch.path(), |_, _| Ok(())).unwrap(),
        (MAX_DEPTH as u64, 0)
    );
    // One level more.
    drop(directory.child("d".as_ref(), true).unwrap());
    drop(directory);
    let error = walk_tree(&root, scratch.path(), |_, _| Ok(())).unwrap_err();
    assert!(error.to_string().contains("nested"), "{error}");
}

/// Windows updates the size in a directory entry late for a file that is open,
/// and not at all for one that was changed through another hard link.
#[cfg(test)]
#[test]
fn sizes_come_from_the_files_and_not_from_the_directory() {
    use std::io::Write;

    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let other_name = scratch.path().join("other-name");
    std::fs::write(&other_name, b"short").unwrap();
    std::fs::hard_link(&other_name, source.join("linked")).unwrap();
    std::fs::write(&other_name, [b'x'; 110]).unwrap();
    let mut log = std::fs::File::create(source.join("open.log")).unwrap();
    log.write_all(&[b'y'; 5000]).unwrap();

    let root = ArchiveDir::open(&source).unwrap();
    let mut sizes = Vec::new();
    walk_tree(&root, &source, |relative, metadata| {
        root.open_file(relative, metadata.len)
            .map_err(|err| io_failure(relative, &err))?;
        sizes.push(metadata.len);
        Ok(())
    })
    .unwrap();
    assert_eq!(sizes, [110, 5000]);
}
