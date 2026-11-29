//! Read a regular file and print its SHA-256 digest.

use std::path::Path;

use crate::core::error::TossError;

#[cfg(feature = "hash")]
pub fn print(path: &Path) -> Result<(), TossError> {
    use std::fs;
    use std::io::{self, Read, Write};

    use sha2::{Digest, Sha256};

    let metadata = fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
    if !metadata.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "not a regular file: {}",
            path.display()
        )));
    }

    let mut file = fs::File::open(path).map_err(|err| TossError::from_io(path, err))?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(bytes) => digest.update(&buffer[..bytes]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(TossError::from_io(path, err)),
        }
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut line = String::with_capacity(64);
    for byte in digest.finalize() {
        line.push(HEX[usize::from(byte >> 4)] as char);
        line.push(HEX[usize::from(byte & 0x0f)] as char);
    }

    writeln!(io::stdout().lock(), "{line}").map_err(TossError::Io)
}

#[cfg(not(feature = "hash"))]
pub fn print(_path: &Path) -> Result<(), TossError> {
    Err(TossError::not_implemented("hash"))
}
