//! Shared budget for legacy Word compound files before opening their streams.

use std::io::Cursor;
use std::path::Path;

use crate::core::error::TossError;

pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
/// Office stores a password-protected DOCX or XLSX as this compound-file stream.
const ENCRYPTED_PACKAGE: &str = "/EncryptedPackage";

/// Whether a file that is not a ZIP package is an encrypted Office document.
pub(crate) fn is_encrypted_package(path: &Path) -> bool {
    crate::core::input::open_file(path).is_ok_and(|file| {
        file.metadata()
            .is_ok_and(|metadata| metadata.len() <= MAX_FILE_BYTES)
            && cfb::CompoundFile::open(file)
                .is_ok_and(|compound| compound.exists(ENCRYPTED_PACKAGE))
    })
}

pub(crate) fn validate(path: &Path, bytes: &[u8]) -> Result<(), TossError> {
    let corrupt = |context| TossError::CorruptInput {
        path: path.to_path_buf(),
        context,
    };
    let too_large = |what| TossError::other(format!("{}: {what}", path.display()));
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(too_large("legacy DOC file exceeds 64 MiB input limit"));
    }
    let compound = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|err| corrupt(format!("invalid legacy DOC container: {err}")))?;
    if compound.exists(ENCRYPTED_PACKAGE) {
        return Err(TossError::Encrypted {
            path: path.to_path_buf(),
            context: "encrypted Office document; password entry is not supported".into(),
        });
    }
    let mut total = 0u64;
    for (index, entry) in compound.walk().enumerate() {
        total = total.saturating_add(entry.len());
        if index >= MAX_ENTRIES || total > MAX_FILE_BYTES {
            return Err(too_large("legacy DOC stream budget exceeded"));
        }
    }
    Ok(())
}
