//! Encrypted 7z archives, which libarchive recognizes but cannot decrypt.
//!
//! Only archives that need a password come here. libarchive keeps reading all
//! others, whether or not a password was given.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sevenz_rust2::{Archive, BlockDecoder, EncoderMethod, Error};

use super::directory_walk::io_failure;
use super::output::OutputTree;
use crate::backend::archive::budget::{
    ArchiveSummary, ExtractionBudget, ExtractionLimits, ListingBudget,
};
use crate::backend::archive::types::{ArchiveEntry, ArchiveError, ExtractRequest, ExtractResult};
use crate::core::password::Password;

const SIGNATURE: &[u8] = b"7z\xbc\xaf\x27\x1c";
/// The parsed form of a hostile header can be a hundred times its size, so
/// this is far smaller than the limit for file contents.
const HEADER_MEMORY_KIB: usize = 16 * 1024;
/// For each dictionary or model. 7-Zip's highest preset needs 64 MiB, but
/// users can choose more.
const DECODER_MEMORY_KIB: usize = 1024 * 1024;
/// How much of the first encrypted member is decoded to try a password.
const TRIAL_BYTES: u64 = 1024 * 1024;

const UNSUPPORTED: &str = "this encrypted 7z archive uses an unsupported compression method";

pub(super) struct Encrypted7z {
    path: PathBuf,
    source: Source,
    archive: Archive,
    password: sevenz_rust2::Password,
    proof: Proof,
}

/// Whether a checksum has confirmed the password. The format has no other
/// check, so until then a wrong password and damaged data look the same.
#[derive(Default)]
struct Proof(Cell<bool>);

impl Proof {
    fn failure(&self, encrypted: bool, err: Error) -> ArchiveError {
        match err {
            Error::PasswordRequired => ArchiveError::WrongPassword,
            Error::UnsupportedCompressionMethod(_)
            | Error::Unsupported(_)
            | Error::ExternalUnsupported => ArchiveError::Encrypted(UNSUPPORTED),
            Error::MaxMemLimited { max_kb, .. } => ArchiveError::BudgetExceeded(format!(
                "7z decoder memory exceeds limit {} MiB",
                max_kb / 1024
            )),
            // The operating system failed, not the data.
            Error::Io(err, _) | Error::MaybeBadPassword(err) if err.raw_os_error().is_some() => {
                ArchiveError::BackendFailure(err.to_string())
            }
            _ if encrypted && !self.0.get() => ArchiveError::WrongPassword,
            err => ArchiveError::CorruptArchive(describe(&err)),
        }
    }
}

fn describe(err: &Error) -> String {
    match err {
        Error::ChecksumVerificationFailed => "checksum mismatch".to_owned(),
        Error::Io(err, _) | Error::MaybeBadPassword(err) => {
            match err.get_ref().and_then(|inner| inner.downcast_ref()) {
                Some(inner) => describe(inner),
                None => err.to_string(),
            }
        }
        Error::Other(text) => text.to_string(),
        err => err.to_string(),
    }
}

impl Encrypted7z {
    /// `None` if the file is anything but a 7z archive that needs a password.
    /// libarchive then handles or reports it.
    pub fn open(path: &Path, password: Option<&Password>) -> Result<Option<Self>, ArchiveError> {
        let failure = |err| io_failure(path, &err);
        let mut source = Source::new(crate::core::input::open_file(path).map_err(failure)?);
        let mut start = Vec::new();
        source
            .by_ref()
            .take(SIGNATURE.len() as u64)
            .read_to_end(&mut start)
            .map_err(failure)?;
        if start != SIGNATURE {
            return Ok(None);
        }

        let missing = password.is_none();
        let password = sevenz_rust2::Password::new(password.map_or("", Password::as_str));
        let proof = Proof::default();
        let none = sevenz_rust2::Password::empty();
        let archive = match Archive::read_with_memory_limit(&mut source, &none, HEADER_MEMORY_KIB) {
            Ok(archive) => archive,
            Err(Error::PasswordRequired) if missing => return Err(ArchiveError::PasswordRequired),
            Err(Error::PasswordRequired) => {
                let archive =
                    Archive::read_with_memory_limit(&mut source, &password, HEADER_MEMORY_KIB)
                        .map_err(|err| proof.failure(true, err))?;
                proof.0.set(true);
                archive
            }
            Err(_) => return Ok(None),
        };
        let encrypted = (0..archive.blocks.len()).any(|index| is_encrypted(&archive, index));
        if !proof.0.get() && !encrypted {
            return Ok(None);
        }
        Ok(Some(Self {
            path: path.to_path_buf(),
            source,
            archive,
            password,
            proof,
        }))
    }

    pub fn list(&self) -> Result<Vec<ArchiveEntry>, ArchiveError> {
        let mut listing = ListingBudget::default();
        let mut entries = Vec::with_capacity(self.archive.files.len().min(4096));
        for file in &self.archive.files {
            let entry = member(file);
            listing.member(entry.path.as_os_str().len())?;
            entries.push(entry);
        }
        Ok(entries)
    }

    pub fn preflight(mut self, limits: ExtractionLimits) -> Result<ArchiveSummary, ArchiveError> {
        let mut summary = ArchiveSummary::default();
        for file in &self.archive.files {
            let entry = member(file);
            summary.add(entry.is_file, entry.size, limits)?;
        }
        self.try_password()?;
        Ok(summary)
    }

    /// Notice most wrong passwords before anything is written or the user is
    /// asked about disk space.
    fn try_password(&mut self) -> Result<(), ArchiveError> {
        if self.proof.0.get() {
            return Ok(());
        }
        let mut left = TRIAL_BYTES;
        let mut buffer = vec![0; 64 * 1024];
        for index in 0..self.archive.blocks.len() {
            if !is_encrypted(&self.archive, index) {
                continue;
            }
            self.block(index, |_, contents, proof| {
                while left > 0 {
                    let count = contents.read(&mut buffer)?;
                    if count == 0 {
                        return Ok(!proof.0.get());
                    }
                    left = left.saturating_sub(count as u64);
                }
                Ok(false)
            })?;
            if left == 0 || self.proof.0.get() {
                break;
            }
        }
        Ok(())
    }

    pub fn verify(mut self, limits: ExtractionLimits) -> Result<u64, ArchiveError> {
        let mut summary = ArchiveSummary::default();
        let mut budget = ExtractionBudget::new(limits);
        self.members(|file, contents| {
            let entry = member(file);
            summary.add(entry.is_file, entry.size, limits)?;
            budget.member()?;
            contents.copy(&mut budget, |_| Ok(()))?;
            Ok(())
        })?;
        Ok(summary.entries)
    }

    pub fn extract(mut self, request: &ExtractRequest) -> Result<ExtractResult, ArchiveError> {
        let mut output = OutputTree::open(&request.output_root)?;
        let mut declared = ArchiveSummary::default();
        let mut budget = ExtractionBudget::new(request.limits);
        let mut result = ExtractResult {
            entries: 0,
            bytes_written: 0,
            skipped: 0,
        };
        self.members(|file, contents| {
            let entry = member(file);
            budget.member()?;
            declared.add(entry.is_file, entry.size, request.limits)?;
            if entry.is_file {
                let (mut file, destination) = output.create_file(&entry.path)?;
                result.bytes_written += contents.copy(&mut budget, |data| {
                    file.write_all(data)
                        .map_err(|err| io_failure(&destination, &err))
                })?;
                result.entries += 1;
                return Ok(());
            }
            if entry.is_dir {
                output.create_dir(&entry.path)?;
                result.entries += 1;
            } else {
                output.resolve(&entry.path)?;
                result.skipped += 1;
            }
            contents.copy(&mut budget, |_| Ok(()))?;
            Ok(())
        })?;
        Ok(result)
    }

    /// Visit every member once, those without contents last.
    fn members(
        &mut self,
        mut visit: impl FnMut(&sevenz_rust2::ArchiveEntry, &mut Contents) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let mut buffer = vec![0; 64 * 1024];
        for index in 0..self.archive.blocks.len() {
            self.block(index, |file, contents, _| {
                contents.buffer = std::mem::take(&mut buffer);
                let outcome = visit(file, contents);
                buffer = std::mem::take(&mut contents.buffer);
                outcome.map(|()| true)
            })?;
        }
        for (file, block) in self
            .archive
            .files
            .iter()
            .zip(&self.archive.stream_map.file_block_index)
        {
            if block.is_none() {
                visit(
                    file,
                    &mut Contents {
                        reader: &mut io::empty(),
                        proof: &self.proof,
                        encrypted: false,
                        checked: false,
                        // Large enough to see that there is nothing to read.
                        buffer: vec![0; 1],
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Decode one block. The visitor returns whether to go on with it.
    fn block(
        &mut self,
        index: usize,
        mut visit: impl FnMut(
            &sevenz_rust2::ArchiveEntry,
            &mut Contents,
            &Proof,
        ) -> Result<bool, ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let encrypted = is_encrypted(&self.archive, index);
        let proof = &self.proof;
        let mut failed = None;
        // One thread, because every further one needs its own dictionary.
        let outcome = BlockDecoder::new_with_memory_limit(
            1,
            DECODER_MEMORY_KIB,
            index,
            &self.archive,
            &self.password,
            &mut self.source,
        )
        .for_each_entries(&mut |file, reader| {
            let mut contents = Contents {
                reader,
                proof,
                encrypted,
                checked: file.has_crc && file.size > 0,
                buffer: Vec::new(),
            };
            Ok(visit(file, &mut contents, proof).unwrap_or_else(|err| {
                failed = Some(err);
                false
            }))
        });
        let failed = failed.or_else(|| outcome.err().map(|err| proof.failure(encrypted, err)));
        match failed {
            Some(ArchiveError::BackendFailure(text)) => Err(ArchiveError::BackendFailure(format!(
                "{}: {text}",
                self.path.display()
            ))),
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

/// The decoded data of one member. Its end is reported only after the size
/// and any checksum were found correct.
struct Contents<'a> {
    reader: &'a mut dyn Read,
    proof: &'a Proof,
    encrypted: bool,
    checked: bool,
    buffer: Vec<u8>,
}

impl Contents<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, ArchiveError> {
        loop {
            match self.reader.read(buffer) {
                Ok(0) => {
                    if self.encrypted && self.checked {
                        self.proof.0.set(true);
                    }
                    return Ok(0);
                }
                Ok(count) => return Ok(count),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(self.proof.failure(self.encrypted, err.into())),
            }
        }
    }

    /// Charge each decoded chunk before passing it to the consumer.
    fn copy(
        &mut self,
        budget: &mut ExtractionBudget,
        mut consume: impl FnMut(&[u8]) -> Result<(), ArchiveError>,
    ) -> Result<u64, ArchiveError> {
        let mut buffer = std::mem::take(&mut self.buffer);
        let mut total = 0;
        let outcome = loop {
            let step = self.read(&mut buffer).and_then(|count| {
                budget.output(count as u64)?;
                consume(&buffer[..count])?;
                Ok(count as u64)
            });
            match step {
                Ok(0) => break Ok(total),
                Ok(count) => total += count,
                Err(err) => break Err(err),
            }
        };
        self.buffer = buffer;
        outcome
    }
}

fn is_encrypted(archive: &Archive, block: usize) -> bool {
    archive.blocks[block]
        .coders
        .iter()
        .any(|coder| coder.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
}

/// Classify members like libarchive, so that encryption does not change what
/// is extracted.
fn member(file: &sevenz_rust2::ArchiveEntry) -> ArchiveEntry {
    const DIRECTORY: u32 = 0x10;
    const UNIX_MODE: u32 = 0x8000;
    let attributes = file.windows_attributes;
    let (is_dir, is_file) = if !file.has_stream && file.is_directory {
        (true, false)
    } else if attributes & UNIX_MODE == 0 {
        let directory = attributes & DIRECTORY != 0;
        (directory, !directory)
    } else {
        match (attributes >> 16) & 0o170_000 {
            0o040_000 => (true, false),
            0o100_000 => (false, true),
            // Links and special files.
            _ => (false, false),
        }
    };
    let mut path = file.name.clone();
    if is_dir && !path.is_empty() && !path.ends_with('/') {
        path.push('/');
    }
    ArchiveEntry {
        path: path.into(),
        is_dir,
        is_file,
        size: Some(file.size),
    }
}

/// A buffered file that keeps its buffer across short seeks. The decoders
/// read in small pieces and may seek before each one.
struct Source {
    file: BufReader<File>,
    position: u64,
}

impl Source {
    fn new(file: File) -> Self {
        Self {
            file: BufReader::with_capacity(64 * 1024, file),
            position: 0,
        }
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Start(target) = to
            && let Ok(offset) = i64::try_from(i128::from(target) - i128::from(self.position))
        {
            self.file.seek_relative(offset)?;
            self.position = target;
        } else {
            self.position = self.file.seek(to)?;
        }
        Ok(self.position)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeking_the_source_matches_the_file() {
        let bytes: Vec<u8> = (0..300_000u32).map(|n| (n / 7) as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        file.rewind().unwrap();
        let mut source = Source::new(file);
        for start in [0, 100, 70_000, 69_000, 299_990, 5, 65_536, 65_535] {
            assert_eq!(source.seek(SeekFrom::Start(start)).unwrap(), start);
            let mut piece = [0; 10];
            source.read_exact(&mut piece).unwrap();
            assert_eq!(piece, bytes[start as usize..][..10]);
            assert_eq!(source.stream_position().unwrap(), start + 10);
        }
        assert_eq!(source.seek(SeekFrom::End(0)).unwrap(), 300_000);
        assert_eq!(source.seek(SeekFrom::Current(-3)).unwrap(), 299_997);
        assert_eq!(source.read(&mut [0; 10]).unwrap(), 3);
    }

    #[test]
    fn links_and_special_files_are_neither_files_nor_folders() {
        let kind = |attributes, stream, directory| {
            let entry = member(&sevenz_rust2::ArchiveEntry {
                name: "a".to_owned(),
                has_stream: stream,
                is_directory: directory,
                windows_attributes: attributes,
                ..Default::default()
            });
            (entry.is_dir, entry.is_file)
        };
        let unix = |mode: u32| mode << 16 | 0x8000;
        assert_eq!(kind(0, true, false), (false, true));
        assert_eq!(kind(0x20, true, false), (false, true));
        assert_eq!(kind(0x10, false, true), (true, false));
        assert_eq!(kind(unix(0o100_644), true, false), (false, true));
        assert_eq!(kind(unix(0o100_644), false, false), (false, true));
        assert_eq!(kind(unix(0o040_755) | 0x10, false, true), (true, false));
        for special in [0o120_777, 0o010_644, 0o020_644, 0o060_644, 0o140_644] {
            assert_eq!(kind(unix(special), true, false), (false, false));
        }
    }

    /// Write an encrypted archive with one member of a given name.
    fn pack(name: &str, contents: &[u8]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut writer = sevenz_rust2::ArchiveWriter::new(file.reopen().unwrap()).unwrap();
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new("pw".into()).into(),
            EncoderMethod::COPY.into(),
        ]);
        let entry = sevenz_rust2::ArchiveEntry::new_file(name);
        writer.push_archive_entry(entry, Some(contents)).unwrap();
        writer.finish().unwrap();
        file
    }

    #[test]
    fn names_that_leave_the_output_directory_are_refused() {
        for name in ["../escape.txt", "a/../../escape.txt", "/escape.txt", ""] {
            let file = pack(name, b"data");
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path().join("out");
            std::fs::create_dir(&root).unwrap();
            let password = Password::from_utf8(b"pw".to_vec()).unwrap();
            let request = ExtractRequest {
                input: crate::backend::archive::ArchiveInput::single(file.path()),
                output_root: root.clone(),
                limits: ExtractionLimits::default(),
                password: Some(password.clone()),
            };
            let archive = Encrypted7z::open(file.path(), Some(&password)).unwrap();
            let error = archive.unwrap().extract(&request).unwrap_err();
            assert!(
                matches!(error, ArchiveError::UnsafePath(_)),
                "{name}: {error}"
            );
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn changed_headers_never_panic() {
        let password = Password::from_utf8(b"pw".to_vec()).unwrap();
        let good = std::fs::read(pack("a.txt", b"some data").path()).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("a.7z");
        for at in 6..good.len() {
            for change in [0x01, 0x80, 0xff] {
                let mut bytes = good.clone();
                bytes[at] ^= change;
                // Keep the checksums right, so that the change is parsed.
                let header = 32 + u64::from_le_bytes(bytes[12..20].try_into().unwrap()) as usize;
                if at >= header {
                    let sum = crc32(&bytes[header..]);
                    bytes[28..32].copy_from_slice(&sum.to_le_bytes());
                    let sum = crc32(&bytes[12..32]);
                    bytes[8..12].copy_from_slice(&sum.to_le_bytes());
                }
                std::fs::write(&path, bytes).unwrap();
                if let Ok(Some(archive)) = Encrypted7z::open(&path, Some(&password)) {
                    let _ = archive.verify(ExtractionLimits::default());
                }
            }
        }
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut sum = flate2::Crc::new();
        sum.update(bytes);
        sum.sum()
    }
}
