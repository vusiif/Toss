//! Read a regular file and print its cryptographic or checksum digests.

use std::path::Path;

use crate::cli::HashOptions;
use crate::core::error::TossError;

pub fn print(path: &Path) -> Result<(), TossError> {
    print_with_options(path, HashOptions::default())
}

#[cfg(feature = "hash")]
pub fn print_with_options(path: &Path, options: HashOptions) -> Result<(), TossError> {
    use sha1::{Digest as _, Sha1};
    use sha2::Sha256;
    use std::fmt::Write as _;
    use std::fs;
    use std::io::{self, Read, Write};

    let metadata = fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
    if !metadata.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "not a regular file: {}",
            path.display()
        )));
    }

    if options.is_default() {
        use crate::core::sha256::CopyError;
        let file =
            crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
        let (_, line) = crate::core::sha256::copy(file, io::sink(), &mut vec![0; 64 * 1024])
            .map_err(|err| match err {
                CopyError::Read(err) => TossError::from_io(path, err),
                CopyError::Write(err) => TossError::Io(err),
            })?;
        return writeln!(io::stdout().lock(), "{line}").map_err(TossError::Io);
    }

    let mut file =
        crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut sha256 = options.sha256.then(Sha256::new);
    let mut sha1 = options.sha1.then(Sha1::new);
    let mut crc32 = options.crc32.then(flate2::Crc::new);

    loop {
        let bytes = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(TossError::from_io(path, err)),
        };
        let chunk = &buffer[..bytes];
        if let Some(hasher) = &mut sha256 {
            hasher.update(chunk);
        }
        if let Some(hasher) = &mut sha1 {
            hasher.update(chunk);
        }
        if let Some(hasher) = &mut crc32 {
            hasher.update(chunk);
        }
    }

    let mut line = String::new();
    if let Some(hasher) = sha256 {
        line.push_str("sha256:");
        push_hex(&mut line, &hasher.finalize());
    }
    if let Some(hasher) = sha1 {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str("sha1:");
        push_hex(&mut line, &hasher.finalize());
    }
    if let Some(hasher) = crc32 {
        if !line.is_empty() {
            line.push(' ');
        }
        let _ = write!(line, "crc32:{:08x}", hasher.sum());
    }

    writeln!(io::stdout().lock(), "{line}").map_err(TossError::Io)
}

#[cfg(feature = "hash")]
fn push_hex(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
}

#[cfg(not(feature = "hash"))]
pub fn print_with_options(_path: &Path, _options: HashOptions) -> Result<(), TossError> {
    Err(TossError::not_implemented("hash"))
}
