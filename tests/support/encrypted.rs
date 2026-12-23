//! Synthetic protected Office files. The payload is never decrypted by Toss.

use std::io::{Cursor, Write};

/// The compound file Office writes for a password-protected DOCX or XLSX.
pub fn office_package() -> Vec<u8> {
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    for name in ["/EncryptionInfo", "/EncryptedPackage"] {
        file.create_stream(name)
            .unwrap()
            .write_all(&[0x5a; 64])
            .unwrap();
    }
    file.into_inner().into_inner()
}

/// Set the encryption flag on every local and central ZIP header.
pub fn mark_zip_members(zip: &mut [u8]) {
    for (signature, flags) in [(b"PK\x03\x04", 6), (b"PK\x01\x02", 8)] {
        let headers: Vec<_> = zip
            .windows(4)
            .enumerate()
            .filter_map(|(offset, bytes)| (bytes == signature).then_some(offset))
            .collect();
        assert!(!headers.is_empty());
        for offset in headers {
            zip[offset + flags] |= 1;
        }
    }
}
