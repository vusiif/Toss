use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};

use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, SourceReader};

use super::super::types::{ArchiveError, CreateRequest, CreateResult};
use super::directory_walk::{directory_failure, io_failure, walk_tree};
use crate::platform::archive_fs::{ArchiveDir, MemberKind};

pub(super) fn create(request: &CreateRequest) -> Result<CreateResult, ArchiveError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request.output)
        .map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => ArchiveError::OutputConflict(request.output.clone()),
            _ => io_failure(&request.output, &err),
        })?;
    let (file, entries, skipped) = write_tree(BufWriter::with_capacity(64 * 1024, file), request)?;
    let bytes_written = file
        .get_ref()
        .metadata()
        .map_err(|err| io_failure(&request.output, &err))?
        .len();
    Ok(CreateResult {
        entries,
        bytes_written,
        skipped,
    })
}

fn write_tree<W: Write + Seek>(
    output: W,
    request: &CreateRequest,
) -> Result<(W, u64, u64), ArchiveError> {
    let mut writer = ArchiveWriter::new(output).map_err(|err| write_failure(request, err))?;
    // The LZMA1 preset is level 6 in the pinned encoder.
    writer.set_content_methods(vec![EncoderMethod::LZMA.into()]);
    let mut entries = Vec::new();
    let mut readers = Vec::new();
    let root = ArchiveDir::open(&request.source)
        .map_err(|err| directory_failure(&request.source, &err))?;
    let source = MemberSource::new(&root);
    let (written, skipped) = walk_tree(&root, &request.source, |relative, metadata| {
        let name = member_name(relative)?;
        let mut entry = if metadata.kind == MemberKind::Directory {
            ArchiveEntry::new_directory(&name)
        } else {
            ArchiveEntry::new_file(&name)
        };
        if let Some(modified) = metadata.modified
            && let Ok(time) = modified.try_into()
        {
            entry.last_modified_date = time;
            entry.has_last_modified_date = true;
        }
        if metadata.kind == MemberKind::File && metadata.len != 0 {
            entries.push(entry);
            readers.push(SourceReader::new(MemberReader {
                source: &source,
                relative: relative.to_owned(),
                file: None,
                remaining: metadata.len,
            }));
        } else {
            if metadata.kind == MemberKind::File {
                source
                    .open(relative, 0)
                    .map_err(|err| io_failure(&request.source.join(relative), &err))?;
            }
            writer
                .push_archive_entry::<io::Empty>(entry, None)
                .map_err(|err| write_failure(request, err))?;
        }
        Ok(())
    })?;
    if !entries.is_empty() {
        writer
            .push_archive_entries(entries, readers)
            .map_err(|err| write_failure(request, err))?;
    }
    let output = writer
        .finish()
        .map_err(|err| io_failure(&request.output, &err))?;
    Ok((output, written, skipped))
}

fn member_name(relative: &Path) -> Result<String, ArchiveError> {
    let name = relative.to_str().ok_or_else(|| {
        ArchiveError::BackendFailure(format!(
            "archive name cannot be encoded as Unicode: {relative:?}"
        ))
    })?;
    #[cfg(windows)]
    return Ok(name.replace('\\', "/"));
    #[cfg(not(windows))]
    Ok(name.to_owned())
}

fn write_failure(request: &CreateRequest, error: sevenz_rust2::Error) -> ArchiveError {
    if let sevenz_rust2::Error::Io(ref inner, _) = error
        && inner.kind() == io::ErrorKind::PermissionDenied
    {
        return ArchiveError::PermissionDenied(request.output.clone());
    }
    ArchiveError::BackendFailure(format!("{}: {error}", request.output.display()))
}

// Solid blocks are read sequentially, long after enumeration. Share just
// one open parent across readers, regardless of the number of directories.
struct MemberSource<'a> {
    root: &'a ArchiveDir,
    parent: RefCell<(PathBuf, ArchiveDir)>,
}

impl<'a> MemberSource<'a> {
    fn new(root: &'a ArchiveDir) -> Self {
        Self {
            root,
            parent: RefCell::new((PathBuf::new(), root.clone())),
        }
    }

    fn open(&self, relative: &Path, expected_len: u64) -> io::Result<File> {
        let (Some(parent), Some(name)) = (relative.parent(), relative.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut cached = self.parent.borrow_mut();
        if parent != cached.0 {
            let directory = self.root.descend(parent, false)?;
            *cached = (parent.to_owned(), directory);
        }
        cached.1.open_file(Path::new(name), expected_len)
    }
}

// A solid block can contain thousands of files. Open at first read and close at EOF.
struct MemberReader<'a> {
    source: &'a MemberSource<'a>,
    relative: PathBuf,
    file: Option<File>,
    remaining: u64,
}

impl Read for MemberReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.file.is_none() {
            self.file = Some(self.source.open(&self.relative, self.remaining)?);
        }
        let file = self.file.as_mut().expect("member is open");
        let count = loop {
            match file.read(buffer) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        if count as u64 > self.remaining || count == 0 && self.remaining != 0 {
            return Err(self.changed());
        }
        self.remaining -= count as u64;
        if count == 0 {
            self.file = None;
        }
        Ok(count)
    }
}

impl MemberReader<'_> {
    fn changed(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: source changed", self.relative.display()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, SeekFrom};

    #[test]
    fn report_failed_header_backpatch() {
        #[derive(Debug, Default)]
        struct FullOnBackpatch(Cursor<Vec<u8>>);

        impl Write for FullOnBackpatch {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.0.position() == 0 {
                    return Err(io::Error::new(io::ErrorKind::StorageFull, "test disk full"));
                }
                self.0.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl Seek for FullOnBackpatch {
            fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
                self.0.seek(position)
            }
        }

        let source = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let request = CreateRequest {
            source: source.path().to_owned(),
            output: PathBuf::from("staged.7z"),
        };
        let err = write_tree(FullOnBackpatch::default(), &request).unwrap_err();
        assert!(format!("{err:?}").contains("test disk full"));
    }

    #[test]
    fn adjacent_members_use_the_original_parent_and_recheck_each_file() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("nested");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("a"), b"a").unwrap();
        std::fs::write(parent.join("b"), b"old").unwrap();
        std::fs::write(dir.path().join("b"), b"top").unwrap();
        let root = ArchiveDir::open(dir.path()).unwrap();
        let source = MemberSource::new(&root);
        source.open(Path::new("nested/a"), 1).unwrap();
        std::fs::rename(&parent, dir.path().join("moved")).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("b"), b"new").unwrap();
        let read = |name: &str| {
            let mut bytes = [0; 3];
            source
                .open(Path::new(name), 3)
                .unwrap()
                .read_exact(&mut bytes)
                .unwrap();
            bytes
        };
        assert_eq!(&read("nested/b"), b"old");
        assert!(source.open(Path::new("nested/b"), 4).is_err());
        assert_eq!(&read("b"), b"top");
        assert_eq!(&read("nested/b"), b"new");
    }

    #[test]
    fn reject_source_length_changes_during_read() {
        for later_size in [1, 4] {
            let directory = tempfile::tempdir().unwrap();
            let mut source = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
            source.write_all(b"abc").unwrap();
            let root = ArchiveDir::open(directory.path()).unwrap();
            let members = MemberSource::new(&root);
            let mut reader = MemberReader {
                source: &members,
                relative: source.path().file_name().unwrap().into(),
                file: None,
                remaining: 3,
            };
            assert_eq!(reader.read(&mut [0]).unwrap(), 1);
            source.as_file().set_len(later_size).unwrap();
            assert_eq!(
                reader.read(&mut [0; 8]).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
            );
        }
    }
}
