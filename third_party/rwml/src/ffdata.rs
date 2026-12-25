//! Binary form field operands stored in the legacy DOC Data stream.

use crate::util::{u16le, u32le};

/// Read one bounded NilPICFAndBinData and its checkbox FFData ([MS-DOC]
/// 2.9.158, 2.9.78–79). iRes is the current state. wDef only describes reset.
pub(crate) fn checkbox_state(data: &[u8], offset: u32) -> Option<bool> {
    // Both sprmCPicLocation and lcb are signed on disk.
    let record = data.get(usize::try_from(offset as i32).ok()?..)?;
    let length = usize::try_from(u32le(record, 0)? as i32).ok()?;
    let record = record.get(..length)?;
    if u16le(record, 4)? != 0x44 {
        return None;
    }
    let ff = record.get(0x44..)?;
    let bits = u16le(ff, 4)?;
    if u32le(ff, 0)? != u32::MAX || bits & 3 != 1 {
        return None;
    }
    // Require the checkbox record's name, wDef and five remaining Xstz
    // strings to fit. Producers can leave the independent size hint at zero.
    let after_name = skip_xstz(ff.get(10..)?)?;
    let mut tail = after_name.get(2..)?;
    for _ in 0..5 {
        tail = skip_xstz(tail)?;
    }
    match (bits >> 2) & 0x1f {
        0 | 25 => Some(false), // 25 is explicitly displayed unchecked
        1 => Some(true),
        _ => None,
    }
}

fn skip_xstz(bytes: &[u8]) -> Option<&[u8]> {
    let units = usize::from(u16le(bytes, 0)?);
    bytes.get(2 + units * 2..)?.strip_prefix(&[0, 0])
}
