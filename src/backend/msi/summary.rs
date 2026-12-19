//! Optional MS-OLEPS SummaryInformation. Only the template and package code
//! are reported. These MSI properties contain platform names, LCIDs and a GUID.
use super::{dword, word};
use std::fmt::Write;

const FORMAT: &[u8; 16] = b"\xe0\x85\x9f\xf2\xf9\x4f\x68\x10\xab\x91\x08\x00\x2b\x27\xb3\xd9";

pub(super) fn append(bytes: &[u8], out: &mut String) {
    let Some(section) = section(bytes) else {
        return;
    };
    for (id, label) in [(7, "Template"), (9, "Package code")] {
        if let Some(value) = property(section, id) {
            writeln!(out, "{label:<13}: {}", value.escape_debug()).expect("writing to String");
        }
    }
}

fn section(bytes: &[u8]) -> Option<&[u8]> {
    if word(bytes, 0)? != 0xfffe || dword(bytes, 24)? != 1 || bytes.get(28..44)? != FORMAT {
        return None;
    }
    let offset = dword(bytes, 44)? as usize;
    if offset < 48 || !offset.is_multiple_of(4) {
        return None;
    }
    let section = bytes.get(offset..)?;
    section.get(..dword(section, 0)? as usize)
}

fn property(section: &[u8], id: u32) -> Option<&str> {
    let count = dword(section, 4)? as usize;
    if count > 128 {
        return None;
    }
    let start = 8 + count * 8;
    let (entries, _) = section.get(8..start)?.as_chunks::<8>();
    let entry = entries.iter().find(|&e| dword(e, 0) == Some(id))?;
    let offset = dword(entry, 4)? as usize;
    if offset < start || !offset.is_multiple_of(4) {
        return None;
    }
    let typed = section.get(offset..)?;
    if dword(typed, 0)? != 30 {
        // VT_LPSTR
        return None;
    }
    let len = dword(typed, 4)? as usize;
    if !(2..=1025).contains(&len) {
        return None;
    }
    let value = typed.get(8..8 + len)?.strip_suffix(&[0])?;
    if !value.is_ascii() || value.contains(&0) {
        return None;
    }
    std::str::from_utf8(value).ok()
}
