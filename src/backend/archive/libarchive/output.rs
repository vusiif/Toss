//! Where extracted members are written.
//!
//! Every decoder goes through this type, so the path policy and the handling
//! of links inside the output directory exist once.

use std::fs::File;
use std::path::{Path, PathBuf};

use super::super::policy;
use super::super::types::ArchiveError;
use super::directory_walk::{directory_failure, io_failure};
use crate::platform::archive_fs::ArchiveDir;

pub(super) struct OutputTree<'a> {
    root: &'a Path,
    directory: ArchiveDir,
    /// The directory of the previous file, since neighbours usually share it.
    parent_path: PathBuf,
    parent: ArchiveDir,
}

impl<'a> OutputTree<'a> {
    /// `root` must be an existing, empty directory.
    pub fn open(root: &'a Path) -> Result<Self, ArchiveError> {
        let directory = ArchiveDir::open(root).map_err(|err| directory_failure(root, &err))?;
        if let Some(name) = directory
            .names()
            .and_then(|mut names| names.next().transpose())
            .map_err(|err| io_failure(root, &err))?
        {
            return Err(ArchiveError::OutputConflict(root.join(name)));
        }
        Ok(Self {
            root,
            parent: directory.clone(),
            directory,
            parent_path: PathBuf::new(),
        })
    }

    /// Check a member's path, returning it in full and relative to the root.
    /// Links and other skipped members have to pass as well.
    pub fn resolve(&self, member: &Path) -> Result<(PathBuf, PathBuf), ArchiveError> {
        let destination = policy::destination(self.root, member)?;
        let relative = destination
            .strip_prefix(self.root)
            .map_err(|_| ArchiveError::UnsafePath(member.to_path_buf()))?
            .to_path_buf();
        Ok((destination, relative))
    }

    pub fn create_dir(&self, member: &Path) -> Result<(), ArchiveError> {
        let (destination, relative) = self.resolve(member)?;
        self.directory
            .descend(&relative, true)
            .map_err(|err| directory_failure(&destination, &err))?;
        Ok(())
    }

    /// Create a new file and return it with its full path.
    pub fn create_file(&mut self, member: &Path) -> Result<(File, PathBuf), ArchiveError> {
        let (destination, relative) = self.resolve(member)?;
        let (Some(name), Some(parent)) = (relative.file_name(), relative.parent()) else {
            return Err(ArchiveError::UnsafePath(member.to_path_buf()));
        };
        if parent != self.parent_path {
            self.parent = self
                .directory
                .descend(parent, true)
                .map_err(|err| directory_failure(&destination, &err))?;
            self.parent_path.clear();
            self.parent_path.push(parent);
        }
        let file = self.parent.create_file(name).map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                ArchiveError::OutputConflict(destination.clone())
            } else {
                io_failure(&destination, &err)
            }
        })?;
        Ok((file, destination))
    }
}
