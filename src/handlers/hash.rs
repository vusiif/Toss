//! Read a regular file and print its SHA-256 digest.

use std::path::Path;

use crate::core::error::TossError;

#[cfg(feature = "hash")]
pub fn print(path: &Path) -> Result<(), TossError> {
    use crate::core::sha256::CopyError;
    use std::fs;
    use std::io::{self, Write};

    let metadata = fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
    if !metadata.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "not a regular file: {}",
            path.display()
        )));
    }

    let file = crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
    let (_, line) =
        crate::core::sha256::copy(file, io::sink(), &mut vec![0; 64 * 1024]).map_err(|err| {
            match err {
                CopyError::Read(err) => TossError::from_io(path, err),
                CopyError::Write(err) => TossError::Io(err),
            }
        })?;

    writeln!(io::stdout().lock(), "{line}").map_err(TossError::Io)
}

#[cfg(not(feature = "hash"))]
pub fn print(_path: &Path) -> Result<(), TossError> {
    Err(TossError::not_implemented("hash"))
}
