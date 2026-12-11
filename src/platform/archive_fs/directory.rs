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
        let file = self.descend(parent, false)?.read_file(name)?;
        let metadata = file.metadata()?;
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
}
