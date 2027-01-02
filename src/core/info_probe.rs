//! Bounded, read-only format summary probes for explicit `toss info`.
//!
//! Every probe is strictly read-only, FIFO-safe, bounded in I/O and iterations,
//! and swallows all errors so corrupt or truncated files degrade cleanly to the
//! six base metadata fields.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const PROBE_PREFIX_BYTES: usize = 64 * 1024;
const MAX_JPEG_MARKERS: usize = 128;
const MAX_JPEG_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TIFF_PAGES: usize = 1024;
const MAX_TIFF_ENTRIES: usize = 256;
const MAX_ZIP_EOCD_SCAN: u64 = 65_557;
#[cfg(feature = "pdf")]
const MAX_PDF_INFO_BYTES: u64 = 32 * 1024 * 1024;

/// Gather optional format-specific summary fields for explicit `toss info`.
pub(crate) fn probe_summary(path: &Path, detected: &str) -> Vec<(String, String)> {
    // Check resolved target before opening so FIFOs never block.
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(mut file) = crate::core::input::open_file(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    let file_len = meta.len();
    let read_len = usize::try_from(file_len.min(PROBE_PREFIX_BYTES as u64)).unwrap_or(0);
    if read_len == 0 {
        return Vec::new();
    }
    let mut buf = vec![0_u8; read_len];
    let n = read_bounded(&mut file, &mut buf);
    let buf = &buf[..n];

    if let Some(fields) = probe_image(&mut file, file_len, buf, detected) {
        return fields;
    }
    if let Some(fields) = probe_pdf(path, file_len, buf) {
        return fields;
    }
    if let Some(fields) = probe_audio(buf) {
        return fields;
    }
    if let Some(fields) = probe_archive(&mut file, file_len, buf, detected) {
        return fields;
    }

    Vec::new()
}

fn read_bounded(file: &mut File, buf: &mut [u8]) -> usize {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    filled
}

fn pair(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_owned(), v.into())
}

fn probe_image(
    file: &mut File,
    file_len: u64,
    buf: &[u8],
    detected: &str,
) -> Option<Vec<(String, String)>> {
    // PNG
    if buf.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        if buf.len() >= 24 && &buf[12..16] == b"IHDR" {
            let w = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
            let h = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
            if w > 0 && h > 0 {
                return Some(vec![
                    pair("Format", "PNG"),
                    pair("Dimensions", format!("{w}x{h}")),
                ]);
            }
        }
        return None;
    }

    // JPEG
    if buf.starts_with(&[0xFF, 0xD8]) {
        if let Some((w, h)) = probe_jpeg_dimensions(file, file_len) {
            return Some(vec![
                pair("Format", "JPEG"),
                pair("Dimensions", format!("{w}x{h}")),
            ]);
        }
        return None;
    }

    // GIF
    if (buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a")) && buf.len() >= 10 {
        let w = u16::from_le_bytes([buf[6], buf[7]]);
        let h = u16::from_le_bytes([buf[8], buf[9]]);
        if w > 0 && h > 0 {
            return Some(vec![
                pair("Format", "GIF"),
                pair("Dimensions", format!("{w}x{h}")),
            ]);
        }
        return None;
    }

    // BMP
    if buf.starts_with(b"BM") && buf.len() >= 26 {
        let dib_size = u32::from_le_bytes([buf[14], buf[15], buf[16], buf[17]]);
        let dims = if dib_size == 12 {
            let w = u32::from(u16::from_le_bytes([buf[18], buf[19]]));
            let h = u32::from(u16::from_le_bytes([buf[20], buf[21]]));
            (w > 0 && h > 0).then_some((w, h))
        } else if dib_size >= 40 {
            let w = i32::from_le_bytes([buf[18], buf[19], buf[20], buf[21]]);
            let h = i32::from_le_bytes([buf[22], buf[23], buf[24], buf[25]]);
            (w > 0 && h != 0 && h != i32::MIN).then_some((w as u32, h.unsigned_abs()))
        } else {
            None
        };
        if let Some((w, h)) = dims {
            return Some(vec![
                pair("Format", "BMP"),
                pair("Dimensions", format!("{w}x{h}")),
            ]);
        }
        return None;
    }

    // WebP
    if buf.starts_with(b"RIFF") && buf.get(8..12) == Some(&b"WEBP"[..]) && buf.len() >= 30 {
        let chunk = &buf[12..16];
        let mut animated = false;
        let dims = match chunk {
            b"VP8X" => {
                animated = (buf[20] & 0x02) != 0;
                let w = 1
                    + (u32::from(buf[24]) | (u32::from(buf[25]) << 8) | (u32::from(buf[26]) << 16));
                let h = 1
                    + (u32::from(buf[27]) | (u32::from(buf[28]) << 8) | (u32::from(buf[29]) << 16));
                Some((w, h))
            }
            b"VP8 " if buf.get(23..26) == Some(&[0x9D, 0x01, 0x2A][..]) => {
                let w = u32::from(u16::from_le_bytes([buf[26], buf[27]]) & 0x3FFF);
                let h = u32::from(u16::from_le_bytes([buf[28], buf[29]]) & 0x3FFF);
                (w > 0 && h > 0).then_some((w, h))
            }
            b"VP8L" if buf.get(20) == Some(&0x2F) => {
                let bits = u32::from_le_bytes([buf[21], buf[22], buf[23], buf[24]]);
                let w = (bits & 0x3FFF) + 1;
                let h = ((bits >> 14) & 0x3FFF) + 1;
                Some((w, h))
            }
            _ => None,
        };
        if let Some((w, h)) = dims {
            let mut out = vec![
                pair("Format", "WebP"),
                pair("Dimensions", format!("{w}x{h}")),
            ];
            if animated {
                out.push(pair("Animated", "yes"));
            }
            return Some(out);
        }
        return None;
    }

    // ICO (only when classified as an image to avoid zero-heavy non-images)
    if detected == "image" && buf.starts_with(&[0, 0, 1, 0]) && buf.len() >= 22 {
        let count = u16::from_le_bytes([buf[4], buf[5]]);
        if count > 0 {
            let mut max_w = 0_u32;
            let mut max_h = 0_u32;
            let scan = usize::from(count).min(256);
            for i in 0..scan {
                let offset = 6 + i * 16;
                let Some(entry) = buf.get(offset..offset + 16) else {
                    break;
                };
                let w = if entry[0] == 0 {
                    256
                } else {
                    u32::from(entry[0])
                };
                let h = if entry[1] == 0 {
                    256
                } else {
                    u32::from(entry[1])
                };
                if w * h > max_w * max_h {
                    max_w = w;
                    max_h = h;
                }
            }
            let mut out = vec![pair("Format", "ICO"), pair("Images", count.to_string())];
            if max_w > 0 && max_h > 0 {
                out.push(pair("Dimensions", format!("{max_w}x{max_h}")));
            }
            return Some(out);
        }
        return None;
    }

    // Classic TIFF (only when classified as an image so camera RAWs stay untouched)
    if detected == "image"
        && (buf.starts_with(b"II\x2a\0") || buf.starts_with(b"MM\0\x2a"))
        && buf.len() >= 8
    {
        let le = buf[0] == b'I';
        if let Some((dims, pages)) = probe_tiff(file, file_len, le, &buf[4..8]) {
            let mut out = vec![pair("Format", "TIFF")];
            if let Some((w, h)) = dims {
                out.push(pair("Dimensions", format!("{w}x{h}")));
            }
            if pages > 0 {
                out.push(pair("Pages", pages.to_string()));
            }
            return Some(out);
        }
    }

    None
}

fn probe_jpeg_dimensions(file: &mut File, file_len: u64) -> Option<(u32, u32)> {
    let limit = file_len.min(MAX_JPEG_SCAN_BYTES);
    let mut pos = 2_u64;
    for _ in 0..MAX_JPEG_MARKERS {
        if pos + 2 > limit {
            return None;
        }
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut head = [0_u8; 2];
        file.read_exact(&mut head).ok()?;
        pos += 2;
        if head[0] != 0xFF {
            return None;
        }
        let mut marker = head[1];
        // Skip padding 0xFF bytes.
        while marker == 0xFF {
            if pos >= limit {
                return None;
            }
            let mut b = [0_u8; 1];
            file.read_exact(&mut b).ok()?;
            pos += 1;
            marker = b[0];
        }
        if marker == 0x00 {
            return None;
        }
        // Start of Scan or End of Image: no SOF found before entropy data.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        // Standalone markers without length field.
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > limit {
            return None;
        }
        let mut len_bytes = [0_u8; 2];
        file.read_exact(&mut len_bytes).ok()?;
        let seg_len = u64::from(u16::from_be_bytes(len_bytes));
        if seg_len < 2 || pos + seg_len > file_len {
            return None;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            if seg_len < 7 {
                return None;
            }
            let mut sof = [0_u8; 5];
            file.read_exact(&mut sof).ok()?;
            let h = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let w = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        pos += seg_len;
    }
    None
}

fn probe_tiff(
    file: &mut File,
    file_len: u64,
    le: bool,
    first_ifd: &[u8],
) -> Option<(Option<(u32, u32)>, usize)> {
    let read_u16 = |b: &[u8]| {
        if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let read_u32 = |b: &[u8]| {
        if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };

    let mut offset = u64::from(read_u32(first_ifd));
    let mut visited = HashSet::new();
    let mut pages = 0_usize;
    let mut first_dims = None;

    while offset >= 8 && offset + 2 <= file_len && pages < MAX_TIFF_PAGES {
        if !visited.insert(offset) {
            break;
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut count_bytes = [0_u8; 2];
        file.read_exact(&mut count_bytes).ok()?;
        let count = usize::from(read_u16(&count_bytes));
        if count == 0 || count > MAX_TIFF_ENTRIES {
            break;
        }
        let table_bytes = count * 12;
        if offset + 2 + table_bytes as u64 + 4 > file_len {
            break;
        }
        let mut table = vec![0_u8; table_bytes + 4];
        file.read_exact(&mut table).ok()?;

        if pages == 0 {
            let mut width = None;
            let mut height = None;
            for entry in table[..table_bytes].as_chunks::<12>().0 {
                let tag = read_u16(&entry[0..2]);
                let field_type = read_u16(&entry[2..4]);
                let value_count = read_u32(&entry[4..8]);
                if value_count != 1 {
                    continue;
                }
                let value = match field_type {
                    3 => Some(u32::from(read_u16(&entry[8..10]))),
                    4 => Some(read_u32(&entry[8..12])),
                    _ => None,
                };
                match tag {
                    256 => width = value,
                    257 => height = value,
                    _ => {}
                }
            }
            if let (Some(w), Some(h)) = (width, height)
                && w > 0
                && h > 0
            {
                first_dims = Some((w, h));
            }
        }

        pages += 1;
        offset = u64::from(read_u32(&table[table_bytes..table_bytes + 4]));
    }

    (pages > 0).then_some((first_dims, pages))
}

fn probe_pdf(path: &Path, file_len: u64, buf: &[u8]) -> Option<Vec<(String, String)>> {
    if !buf.starts_with(b"%PDF-") {
        return None;
    }
    let version: String = buf[5..]
        .iter()
        .take(8)
        .take_while(|&&b| b.is_ascii_digit() || b == b'.')
        .map(|&b| char::from(b))
        .collect();
    let format = if version.is_empty() {
        "PDF".to_owned()
    } else {
        format!("PDF {version}")
    };
    #[cfg_attr(not(feature = "pdf"), allow(unused_mut))]
    let mut out = vec![pair("Format", format)];

    #[cfg(feature = "pdf")]
    if file_len <= MAX_PDF_INFO_BYTES {
        match crate::backend::pdf::Document::open(path, None) {
            Ok(doc) => out.push(pair("Pages", doc.len().to_string())),
            Err(
                crate::core::error::TossError::PasswordRequired(_)
                | crate::core::error::TossError::Encrypted { .. },
            ) => out.push(pair("Encryption", "password-protected")),
            Err(_) => {}
        }
    }
    #[cfg(not(feature = "pdf"))]
    let _ = (path, file_len);

    Some(out)
}

fn probe_audio(buf: &[u8]) -> Option<Vec<(String, String)>> {
    // WAV
    if buf.starts_with(b"RIFF") && buf.get(8..12) == Some(&b"WAVE"[..]) {
        let mut pos = 12_usize;
        for _ in 0..32 {
            let Some(header) = buf.get(pos..pos + 8) else {
                break;
            };
            let chunk_size =
                u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
            let data_start = pos + 8;
            if &header[0..4] == b"fmt " && chunk_size >= 16 {
                let Some(fmt) = buf.get(data_start..data_start + 16) else {
                    break;
                };
                let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                if channels > 0 && sample_rate > 0 {
                    return Some(vec![
                        pair("Format", "WAV"),
                        pair("Sample rate", format!("{sample_rate} Hz")),
                        pair("Channels", channels.to_string()),
                    ]);
                }
                break;
            }
            let padded = chunk_size.saturating_add(chunk_size & 1);
            let Some(next) = data_start.checked_add(padded) else {
                break;
            };
            pos = next;
        }
        return None;
    }

    // FLAC
    if buf.starts_with(b"fLaC") && buf.len() >= 42 && (buf[4] & 0x7F) == 0 {
        let sample_rate =
            (u32::from(buf[18]) << 12) | (u32::from(buf[19]) << 4) | (u32::from(buf[20]) >> 4);
        let channels = ((buf[20] >> 1) & 0x07) + 1;
        let bit_depth = (((buf[20] & 0x01) << 4) | (buf[21] >> 4)) + 1;
        if sample_rate > 0 {
            return Some(vec![
                pair("Format", "FLAC"),
                pair("Sample rate", format!("{sample_rate} Hz")),
                pair("Channels", channels.to_string()),
                pair("Bit depth", format!("{bit_depth}-bit")),
            ]);
        }
    }

    None
}

fn probe_archive(
    file: &mut File,
    file_len: u64,
    buf: &[u8],
    detected: &str,
) -> Option<Vec<(String, String)>> {
    if !matches!(detected, "archive" | "compressed file") {
        return None;
    }

    if detected == "archive"
        && (buf.starts_with(b"PK\x03\x04")
            || buf.starts_with(b"PK\x05\x06")
            || buf.starts_with(b"PK\x07\x08"))
    {
        let mut out = vec![pair("Format", "ZIP")];
        if let Some(entries) = zip_eocd_entry_count(file, file_len) {
            out.push(pair("Entries", entries.to_string()));
        }
        return Some(out);
    }
    if buf.starts_with(b"7z\xBC\xAF\x27\x1C") {
        return Some(vec![pair("Format", "7z")]);
    }
    if buf.starts_with(b"Rar!\x1A\x07\x01\x00") {
        return Some(vec![pair("Format", "RAR5")]);
    }
    if buf.starts_with(b"Rar!\x1A\x07\x00") {
        return Some(vec![pair("Format", "RAR4")]);
    }
    if buf.starts_with(&[0x1F, 0x8B]) {
        let label = if detected == "archive" {
            "TAR (gzip)"
        } else {
            "gzip"
        };
        return Some(vec![pair("Format", label)]);
    }
    if buf.starts_with(b"\xFD7zXZ\0") {
        let label = if detected == "archive" {
            "TAR (XZ)"
        } else {
            "XZ"
        };
        return Some(vec![pair("Format", label)]);
    }
    if buf.len() >= 265 && &buf[257..262] == b"ustar" {
        return Some(vec![pair("Format", "TAR")]);
    }

    None
}

fn zip_eocd_entry_count(file: &mut File, file_len: u64) -> Option<u16> {
    if file_len < 22 {
        return None;
    }
    let tail_len = usize::try_from(file_len.min(MAX_ZIP_EOCD_SCAN)).ok()?;
    file.seek(SeekFrom::Start(file_len - tail_len as u64))
        .ok()?;
    let mut tail = vec![0_u8; tail_len];
    file.read_exact(&mut tail).ok()?;

    let mut pos = tail.len() - 22;
    loop {
        if &tail[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = usize::from(u16::from_le_bytes([tail[pos + 20], tail[pos + 21]]));
            if pos + 22 + comment_len == tail.len() {
                let disk = u16::from_le_bytes([tail[pos + 4], tail[pos + 5]]);
                let cd_disk = u16::from_le_bytes([tail[pos + 6], tail[pos + 7]]);
                let total_entries = u16::from_le_bytes([tail[pos + 10], tail[pos + 11]]);
                if disk == 0 && cd_disk == 0 && total_entries != 0xFFFF {
                    return Some(total_entries);
                }
                return None;
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }
    None
}
