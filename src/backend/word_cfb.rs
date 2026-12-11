//! Shared budget for legacy Word compound files before opening their streams.

use std::io::Cursor;
use std::path::Path;

use crate::core::error::TossError;

pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;

pub(crate) fn validate(path: &Path, bytes: &[u8]) -> Result<(), TossError> {
    let corrupt = |context| TossError::CorruptInput {
        path: path.to_path_buf(),
        context,
    };
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(corrupt("legacy DOC file exceeds 64 MiB input limit".into()));
    }
    let compound = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|err| corrupt(format!("invalid legacy DOC container: {err}")))?;
    let mut total = 0u64;
    for (index, entry) in compound.walk().enumerate() {
        total = total.saturating_add(entry.len());
        if index >= MAX_ENTRIES || total > MAX_FILE_BYTES {
            return Err(corrupt("legacy DOC stream budget exceeded".into()));
        }
    }
    Ok(())
}
