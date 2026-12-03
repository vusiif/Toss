use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};

use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, SourceReader};

use super::super::types::{ArchiveError, CreateRequest, CreateResult};
use super::directory_walk::{io_failure, walk_tree};

pub(super) fn create(request: &CreateRequest) -> Result<CreateResult, ArchiveError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request.output)
        .map_err(|err| io_failure(&request.output, &err))?;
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
    let (written, skipped) = walk_tree(&request.source, |path, relative, metadata| {
        let name = member_name(relative)?;
        let mut entry = if metadata.is_dir() {
            ArchiveEntry::new_directory(&name)
        } else {
            ArchiveEntry::new_file(&name)
        };
        if let Ok(modified) = metadata.modified()
            && let Ok(time) = modified.try_into()
        {
            entry.last_modified_date = time;
            entry.has_last_modified_date = true;
        }
        if metadata.is_file() && metadata.len() != 0 {
            entries.push(entry);
            readers.push(SourceReader::new(MemberReader {
                path: path.to_owned(),
                file: None,
                remaining: metadata.len(),
            }));
        } else {
            if metadata.is_file() {
                MemberReader {
                    path: path.to_owned(),
                    file: None,
                    remaining: 0,
                }
                .read(&mut [0])
                .map_err(|err| io_failure(path, &err))?;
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

// A solid block can contain thousands of files. Open at first read and close at EOF.
struct MemberReader {
    path: PathBuf,
    file: Option<File>,
    remaining: u64,
}

impl Read for MemberReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.file.is_none() {
            let metadata = self.path.symlink_metadata()?;
            if !metadata.is_file() || metadata.len() != self.remaining {
                return Err(self.changed());
            }
            self.file = Some(File::open(&self.path)?);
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

impl MemberReader {
    fn changed(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: source changed", self.path.display()),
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
    fn reject_source_length_changes_during_read() {
        for later_size in [1, 4] {
            let mut source = tempfile::NamedTempFile::new_in(env!("CARGO_MANIFEST_DIR")).unwrap();
            source.write_all(b"abc").unwrap();
            let mut reader = MemberReader {
                path: source.path().to_owned(),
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
