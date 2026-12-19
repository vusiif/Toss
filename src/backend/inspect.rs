//! One read-only probe shared by explicit info formats.

use super::{msi, pe};
use crate::core::info::Facts;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

pub(crate) fn report(path: &Path, facts: &Facts<'_>, verify_signature: bool) -> Option<String> {
    // Avoid opening special files (a pipe could block), then check the handle.
    if !path.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    if verify_signature {
        use std::os::windows::fs::OpenOptionsExt;
        // Deny concurrent writes and replacement throughout inspection and verification.
        options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    }
    let mut file = options.read(true).open(path).ok()?;
    let initial = file.metadata().ok()?;
    if !initial.is_file() {
        return None;
    }
    let mut magic = [0; 8];
    file.read_exact(&mut magic).ok()?;
    let report = if magic.starts_with(b"MZ") {
        let details = pe::inspect(path, file, initial.len(), verify_signature)?;
        let mut out = facts.render("Windows PE");
        details.append_to(&mut out);
        out
    } else if magic == *b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1" {
        let details = msi::inspect(file, initial.len())?;
        let mut out = facts.render("Windows Installer (MSI)");
        out.push_str(&details);
        if verify_signature {
            out.push_str("Signature    : not checked (verification supports PE images only)\n");
        }
        out
    } else {
        return None;
    };
    let end = path.metadata().ok()?;
    (initial.len() == end.len() && initial.modified().ok() == end.modified().ok()).then_some(report)
}
