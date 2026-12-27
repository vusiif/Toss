//! Which picture of a Windows icon to show, chosen once for every platform.
//!
//! An icon file holds the same drawing at several sizes. Neither platform's
//! decoder picks the one a viewer wants: WIC hands over the first and the
//! portable codec prefers colour depth to size. So the largest is cut out
//! here and the platform decodes only that.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use super::{MAX_PIXEL_BYTES, corrupt};
use crate::core::error::TossError;

const HEADER: usize = 6;
const ENTRY: usize = 16;

/// The largest picture in the icon at `path`, the deepest one among equals:
/// either a PNG file or an icon holding nothing else. `None` leaves a file
/// that is not an icon, and any error opening it, to the platform's decoder.
pub(crate) fn largest(path: &Path) -> Result<Option<Vec<u8>>, TossError> {
    let Ok(file) = File::open(path) else {
        return Ok(None);
    };
    let mut file = BufReader::new(file);
    let mut header = [0; HEADER];
    if file.read_exact(&mut header).is_err() || header[..4] != [0, 0, 1, 0] {
        return Ok(None);
    }
    let damaged = |_| corrupt(path, "the icon is cut short");

    let mut best: Option<((u32, u16), [u8; ENTRY])> = None;
    for _ in 0..u16::from_le_bytes([header[4], header[5]]) {
        let mut entry = [0; ENTRY];
        file.read_exact(&mut entry).map_err(damaged)?;
        // A side of 256 pixels or more does not fit the byte and is stored as 0.
        let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
        let score = (
            side(entry[0]) * side(entry[1]),
            u16::from_le_bytes([entry[6], entry[7]]),
        );
        if best.is_none_or(|(highest, _)| score > highest) {
            best = Some((score, entry));
        }
    }
    let Some((_, mut entry)) = best else {
        return Err(corrupt(path, "the icon holds no pictures"));
    };

    let word =
        |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
    let (length, offset) = (word(8), word(12));
    if u64::from(length) > MAX_PIXEL_BYTES {
        return Err(corrupt(path, "the icon states an impossible size"));
    }
    file.seek(SeekFrom::Start(offset.into())).map_err(damaged)?;
    let mut picture = Vec::new();
    file.take(length.into())
        .read_to_end(&mut picture)
        .map_err(damaged)?;
    if picture.len() < length as usize {
        return Err(corrupt(path, "the icon is cut short"));
    }
    if picture.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(Some(picture));
    }

    settle_opacity(&mut picture);
    entry[12..].copy_from_slice(&((HEADER + ENTRY) as u32).to_le_bytes());
    let mut icon = vec![0, 0, 1, 0, 1, 0];
    icon.extend_from_slice(&entry);
    icon.append(&mut picture);
    Ok(Some(icon))
}

/// Older icons can carry 32-bit pixels whose opacity bytes are all zero and
/// mean nothing: only the mask behind the pixels hides anything. Read as they
/// stand, such a picture is invisible, so the mask is written into them.
fn settle_opacity(bitmap: &mut [u8]) {
    let word = |at: usize| Some(u32::from_le_bytes(*bitmap.get(at..)?.first_chunk()?) as usize);
    let (Some(header), Some(width), Some(height), Some(planes_and_depth), Some(0)) =
        (word(0), word(4), word(8), word(12), word(16))
    else {
        return;
    };
    if planes_and_depth >> 16 != 32 || header > bitmap.len() {
        return;
    }
    // The stated height covers the picture and its mask.
    let Some(length) = width
        .checked_mul(height / 2)
        .and_then(|count| count.checked_mul(4))
    else {
        return;
    };
    let Some((pixels, mask)) = bitmap[header..].split_at_mut_checked(length) else {
        return;
    };
    let pixels = pixels.as_chunks_mut::<4>().0;
    if pixels.iter().any(|pixel| pixel[3] != 0) {
        // Windows ignores the mask of such a picture; not every codec does.
        mask.fill(0);
        return;
    }
    let mask_row = width.div_ceil(32) * 4;
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        let hidden = mask
            .get(y * mask_row + x / 8)
            .is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0);
        pixel[3] = if hidden { 0 } else { 255 };
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::largest;
    use crate::core::error::TossError;

    fn sample(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/image")
            .join(name)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Option<Vec<u8>>, TossError> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        largest(file.path())
    }

    /// An icon whose pictures are the given `(side, depth, bytes)`.
    fn icon(pictures: &[(u8, u16, &[u8])]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 1, 0, pictures.len() as u8, 0];
        let mut offset = 6 + 16 * pictures.len();
        for &(side, depth, data) in pictures {
            bytes.extend([side, side, 0, 0, 1, 0]);
            bytes.extend(depth.to_le_bytes());
            bytes.extend((data.len() as u32).to_le_bytes());
            bytes.extend((offset as u32).to_le_bytes());
            offset += data.len();
        }
        for (_, _, data) in pictures {
            bytes.extend(*data);
        }
        bytes
    }

    #[test]
    fn size_comes_before_depth_and_zero_means_256() {
        let data = |bytes: &[u8]| from_bytes(bytes).unwrap().unwrap()[22..].to_vec();
        assert_eq!(
            data(&icon(&[(16, 32, b"small"), (48, 8, b"large")])),
            b"large"
        );
        assert_eq!(
            data(&icon(&[(0, 8, b"large"), (48, 32, b"small")])),
            b"large"
        );
        assert_eq!(data(&icon(&[(32, 32, b"deep"), (32, 4, b"flat")])), b"deep");
        assert_eq!(data(&icon(&[(32, 4, b"flat"), (32, 32, b"deep")])), b"deep");
    }

    #[test]
    fn other_files_are_left_to_the_platform_decoder() {
        for name in ["odd.png", "odd.bmp", "missing.ico"] {
            assert!(largest(&sample(name)).unwrap().is_none(), "{name}");
        }
        // A cursor, and a file too short to say.
        assert!(from_bytes(&[0, 0, 2, 0, 1, 0]).unwrap().is_none());
        assert!(from_bytes(&[0, 0, 1]).unwrap().is_none());
    }

    #[test]
    fn a_damaged_directory_is_a_corrupt_input() {
        let whole = icon(&[(16, 32, b"picture")]);
        let mut endless = whole.clone();
        endless[14..18].fill(0xff);
        for bytes in [
            &whole[..12],
            &whole[..whole.len() - 1],
            &whole[..6],
            &endless,
            &icon(&[]),
        ] {
            let err = from_bytes(bytes).unwrap_err();
            assert!(matches!(err, TossError::CorruptInput { .. }), "{err}");
        }
    }
}
