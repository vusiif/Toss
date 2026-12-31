//! Open descendants of an archive root without following links inside it.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Component, Path};
use std::time::SystemTime;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::ArchiveDir;
#[cfg(windows)]
pub use windows::ArchiveDir;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    File,
    Directory,
    Other,
}

pub struct MemberMetadata {
    pub kind: MemberKind,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

impl ArchiveDir {
    pub fn descend(&self, path: &Path, create: bool) -> io::Result<Self> {
        let mut directory = self.clone();
        for part in path.components() {
            let Component::Normal(name) = part else {
                return Err(invalid_member());
            };
            directory = directory.child(name, create)?;
        }
        Ok(directory)
    }

    pub fn open_file(&self, relative: &Path, expected_len: u64) -> io::Result<File> {
        let (Some(name), Some(parent)) = (relative.file_name(), relative.parent()) else {
            return Err(invalid_member());
        };
        let file = self.descend(parent, false)?.open_read_handle(name)?;
        let metadata = file.metadata()?;
        #[cfg(windows)]
        if windows::is_reparse(&metadata) {
            return Err(invalid_member());
        }
        if !metadata.is_file() || metadata.len() != expected_len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source changed"));
        }
        Ok(file)
    }
}

fn validate_name(name: &OsStr) -> io::Result<()> {
    let mut parts = Path::new(name).components();
    if let Some(Component::Normal(part)) = parts.next()
        && part == name
        && parts.next().is_none()
    {
        return Ok(());
    }
    Err(invalid_member())
}

fn invalid_member() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected a relative archive member name",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};

    #[test]
    fn reading_an_archive_member_checks_its_type_and_length() {
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("member"), b"data").unwrap();
        fs::create_dir(source.path().join("directory")).unwrap();
        let root = ArchiveDir::open(source.path()).unwrap();

        assert_eq!(
            root.open_file(Path::new("member"), 3).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(root.open_file(Path::new("directory"), 0).is_err());
        let mut bytes = Vec::new();
        root.open_file(Path::new("member"), 4)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"data");
    }

    #[test]
    fn a_cached_child_keeps_its_directory_when_an_ancestor_moves() {
        let scratch_base = Path::new(env!("CARGO_MANIFEST_DIR")).join(".sandbox-test");
        fs::create_dir_all(&scratch_base).unwrap();
        let scratch = tempfile::tempdir_in(scratch_base).unwrap();
        let source = scratch.path().join("tree");
        let parent = source.join("parent");
        let moved = scratch.path().join("moved");
        fs::create_dir_all(parent.join("child")).unwrap();
        fs::write(parent.join("child/source"), b"old").unwrap();
        let root = ArchiveDir::open(&source).unwrap();
        let cached = root.descend(Path::new("parent/child"), false).unwrap();

        #[cfg(unix)]
        let (old, pinned) = (parent.clone(), moved.join("child"));
        #[cfg(windows)]
        let (old, pinned) = (parent.join("child"), moved.clone());
        fs::rename(old, &moved).unwrap();
        fs::create_dir_all(parent.join("child")).unwrap();
        fs::write(parent.join("child/source"), b"new").unwrap();
        fs::write(parent.join("child/replacement-only"), b"new").unwrap();

        let names = cached
            .names()
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(names, [OsStr::new("source")]);
        let mut contents = Vec::new();
        cached
            .open_file(Path::new("source"), 3)
            .unwrap()
            .read_to_end(&mut contents)
            .unwrap();
        assert_eq!(contents, b"old");
        cached
            .create_file(OsStr::new("output"))
            .unwrap()
            .write_all(b"created")
            .unwrap();
        assert_eq!(fs::read(pinned.join("output")).unwrap(), b"created");
        assert!(!parent.join("child/output").exists());
    }

    #[cfg(unix)]
    #[test]
    fn reading_an_archive_member_rejects_a_symlink_to_a_matching_file() {
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("member"), b"data").unwrap();
        std::os::unix::fs::symlink("member", source.path().join("link")).unwrap();
        let root = ArchiveDir::open(source.path()).unwrap();

        assert!(root.open_file(Path::new("link"), 4).is_err());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires permission to create Windows file symlinks"]
    fn opening_a_windows_archive_member_rejects_a_file_symlink() {
        let source = tempfile::tempdir().unwrap();
        let file = source.path().join("member");
        fs::write(&file, b"data").unwrap();
        std::os::windows::fs::symlink_file(&file, source.path().join("link")).unwrap();
        let root = ArchiveDir::open(source.path()).unwrap();

        assert_eq!(
            root.open_file(Path::new("link"), 4).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(unix)]
    #[test]
    fn directory_traversal_rejects_a_link_when_creating_children() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("tree");
        let other = scratch.path().join("other");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&other, source.join("link")).unwrap();
        let root = ArchiveDir::open(&source).unwrap();

        assert!(root.descend(Path::new("link/nested"), true).is_err());
        assert!(!other.join("nested").exists());
    }

    #[test]
    fn entries_match_member_metadata_for_files_and_subdirectories() {
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("alpha.txt"), b"hello world").unwrap();
        fs::create_dir(source.path().join("subdir")).unwrap();
        let root = ArchiveDir::open(source.path()).unwrap();

        let mut entries = root
            .entries()
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, OsStr::new("alpha.txt"));
        assert!(entries[0].1.kind == MemberKind::File);
        assert_eq!(entries[0].1.len, 11);
        assert_eq!(entries[1].0, OsStr::new("subdir"));
        assert!(entries[1].1.kind == MemberKind::Directory);

        for (name, meta) in &entries {
            let direct = root.member_metadata(name).unwrap();
            assert!(meta.kind == direct.kind);
            if meta.kind == MemberKind::File {
                assert_eq!(meta.len, direct.len);
            }
            assert_eq!(meta.modified, direct.modified);
        }
    }
}
