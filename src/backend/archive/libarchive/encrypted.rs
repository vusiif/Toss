//! Archives that libarchive recognizes but cannot decrypt.
//!
//! Only archives that need a password come here. libarchive keeps reading all
//! others, whether or not a password was given.

use std::path::Path;

use super::encrypted_7z::Encrypted7z;
use super::encrypted_rar::EncryptedRar;
use crate::backend::archive::budget::{ArchiveSummary, ExtractionLimits};
use crate::backend::archive::types::{ArchiveEntry, ArchiveError, ExtractRequest, ExtractResult};
use crate::core::password::Password;

pub(super) enum Encrypted {
    SevenZip(Box<Encrypted7z>),
    Rar(EncryptedRar),
}

impl Encrypted {
    /// `None` if the file is anything but a 7z or RAR archive that needs a
    /// password. libarchive then handles or reports it.
    pub fn open(path: &Path, password: Option<&Password>) -> Result<Option<Self>, ArchiveError> {
        if let Some(archive) = Encrypted7z::open(path, password)? {
            return Ok(Some(Self::SevenZip(Box::new(archive))));
        }
        Ok(EncryptedRar::open(path, password)?.map(Self::Rar))
    }

    pub fn list(&self) -> Result<Vec<ArchiveEntry>, ArchiveError> {
        match self {
            Self::SevenZip(archive) => archive.list(),
            Self::Rar(archive) => archive.list(),
        }
    }

    pub fn preflight(self, limits: ExtractionLimits) -> Result<ArchiveSummary, ArchiveError> {
        match self {
            Self::SevenZip(archive) => archive.preflight(limits),
            Self::Rar(archive) => archive.preflight(limits),
        }
    }

    pub fn verify(self, limits: ExtractionLimits) -> Result<u64, ArchiveError> {
        match self {
            Self::SevenZip(archive) => archive.verify(limits),
            Self::Rar(archive) => archive.verify(limits),
        }
    }

    pub fn extract(self, request: &ExtractRequest) -> Result<ExtractResult, ArchiveError> {
        match self {
            Self::SevenZip(archive) => archive.extract(request),
            Self::Rar(archive) => archive.extract(request),
        }
    }
}
