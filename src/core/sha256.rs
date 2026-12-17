use std::io::{self, Read, Write};

use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum CopyError {
    Read(io::Error),
    Write(io::Error),
}

/// Stream a reader into a writer and return the bytes copied and their digest.
pub fn copy(
    mut reader: impl Read,
    mut writer: impl Write,
    buffer: &mut [u8],
) -> Result<(u64, String), CopyError> {
    let mut digest = Sha256::new();
    let mut total = 0;
    loop {
        let bytes = match reader.read(buffer) {
            Ok(0) => break,
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(CopyError::Read(err)),
        };
        let data = &buffer[..bytes];
        writer.write_all(data).map_err(CopyError::Write)?;
        digest.update(data);
        total += bytes as u64;
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut line = String::with_capacity(64);
    for byte in digest.finalize() {
        line.push(HEX[usize::from(byte >> 4)] as char);
        line.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    Ok((total, line))
}
