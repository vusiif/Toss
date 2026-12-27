//! TIFF and icon samples every platform's decoder must read alike.

use std::path::{Path, PathBuf};

use super::Decoded;
use crate::core::error::TossError;

type Decode = fn(&Path) -> Result<Decoded, TossError>;

const FIRST: [u8; 4] = [10, 60, 200, 255];
const SECOND: [u8; 4] = [200, 90, 30, 255];

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/image")
        .join(name)
}

fn decode_bytes(decode: Decode, bytes: &[u8]) -> Result<Decoded, TossError> {
    // WIC refuses a file somebody still holds open for writing.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample");
    std::fs::write(&path, bytes).unwrap();
    decode(&path)
}

fn pixels(image: &Decoded) -> &[[u8; 4]] {
    image.pixels.as_chunks::<4>().0
}

pub(crate) fn check_tiff(decode: Decode) {
    let read = |name: &str| decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));

    let expected = read("odd.png");
    assert_eq!(read("odd.tif"), expected);
    // WIC scales the 16-bit palette by 257, which can cost one step.
    let palette = read("palette.tif");
    assert_eq!((palette.width, palette.height), (7, 5));
    for (actual, expected) in palette.pixels.iter().zip(&expected.pixels) {
        assert!(actual.abs_diff(*expected) <= 1, "{actual} for {expected}");
    }

    // The generator turns the first colour white and the second black.
    let fax = read("fax.tif");
    assert_eq!((fax.width, fax.height), (17, 5));
    for (i, pixel) in pixels(&fax).iter().enumerate() {
        let black = i != 0 && (i % 17 + i / 17) % 3 == 0;
        let grey = if black { 0 } else { 255 };
        assert_eq!(*pixel, [grey, grey, grey, 255], "pixel {i}");
    }

    let photo = read("photo.tif");
    assert_eq!((photo.width, photo.height), (64, 48));
    let mut total = 0;
    for (i, pixel) in pixels(&photo).iter().enumerate() {
        let (x, y) = (i % 64, i / 64);
        let expected = [128, (y * 255 / 47) as u8, (x * 255 / 63) as u8];
        for (actual, expected) in pixel.iter().zip(expected) {
            total += u64::from(actual.abs_diff(expected));
        }
    }
    let average = total as f64 / (64.0 * 48.0 * 3.0);
    assert!(average < 3.0, "average error {average}");

    // Red at half alpha, fully transparent, opaque green.
    assert_eq!(
        read("alpha.tif").pixels,
        [0, 0, 128, 128, 0, 0, 0, 0, 0, 255, 0, 255]
    );

    // Stored 3x2 with orientation 6: the left column becomes the top row.
    let rotated = read("rotated.tif");
    assert_eq!((rotated.width, rotated.height), (2, 3));
    let reds: Vec<u8> = pixels(&rotated).iter().map(|pixel| pixel[2]).collect();
    assert_eq!(reds, [40, 10, 50, 20, 60, 30]);

    // A fourth channel the file does not call opacity hides nothing.
    let mut bytes = std::fs::read(sample("alpha.tif")).unwrap();
    let entry = tiff_entry(&bytes, 338);
    bytes[entry + 8] = 0;
    assert_eq!(
        decode_bytes(decode, &bytes).unwrap().pixels,
        [0, 0, 255, 255, 0, 0, 0, 255, 0, 255, 0, 255]
    );

    check_damage(decode, "odd.tif");

    // LZMA, which no decoder here reads, is not mistaken for damage.
    let whole = std::fs::read(sample("odd.tif")).unwrap();
    let mut bytes = whole.clone();
    let entry = tiff_entry(&bytes, 259);
    bytes[entry + 8..][..2].copy_from_slice(&34_925_u16.to_le_bytes());
    let err = decode_bytes(decode, &bytes).unwrap_err();
    assert!(matches!(err, TossError::NotImplemented(_)), "{err}");

    let mut bytes = whole;
    let entry = tiff_entry(&bytes, 256);
    bytes[entry + 2..][..6].copy_from_slice(&[4, 0, 1, 0, 0, 0]);
    bytes[entry + 8..][..4].copy_from_slice(&40_000_u32.to_le_bytes());
    let err = decode_bytes(decode, &bytes).unwrap_err();
    assert!(err.to_string().contains("native viewer limit"), "{err}");
}

pub(crate) fn check_icons(decode: Decode) {
    for (name, side) in [("sizes.ico", 48), ("png.ico", 256)] {
        let icon = decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!((icon.width, icon.height), (side, side), "{name}");
        assert_eq!(pixels(&icon)[..4], [FIRST, FIRST, FIRST, SECOND], "{name}");
        if name == "sizes.ico" {
            assert_eq!(pixels(&icon).last(), Some(&[0; 4]));
        }
        check_damage(decode, name);
    }

    // Without any opacity the pixels show, and the mask still hides its one.
    let mut bytes = std::fs::read(sample("sizes.ico")).unwrap();
    let start = u32::from_le_bytes(*bytes[6 + 16 + 12..].first_chunk().unwrap()) as usize + 40;
    for pixel in bytes[start..start + 48 * 48 * 4].as_chunks_mut::<4>().0 {
        pixel[3] = 0;
    }
    // Pillow writes no mask. Add one, bottom row first, eight bytes a row.
    let mut mask = [0; 48 * 8];
    mask[47 / 8] = 0x80 >> (47 % 8);
    bytes.extend(mask);
    let length = u32::from_le_bytes(*bytes[6 + 16 + 8..].first_chunk().unwrap());
    bytes[6 + 16 + 8..][..4].copy_from_slice(&(length + mask.len() as u32).to_le_bytes());
    let icon = decode_bytes(decode, &bytes).unwrap();
    assert_eq!(pixels(&icon)[..4], [FIRST, FIRST, FIRST, SECOND]);
    assert_eq!(pixels(&icon).last(), Some(&[0; 4]));
}

/// Offset of the entry for `tag` in the only directory of a little-endian TIFF.
fn tiff_entry(bytes: &[u8], tag: u16) -> usize {
    let directory = u32::from_le_bytes(*bytes[4..].first_chunk().unwrap()) as usize;
    (directory + 2..bytes.len())
        .step_by(12)
        .find(|&at| bytes[at..at + 2] == tag.to_le_bytes())
        .unwrap()
}

fn check_damage(decode: Decode, name: &str) {
    let whole = std::fs::read(sample(name)).unwrap();
    let err = decode_bytes(decode, &whole[..10]).unwrap_err();
    assert!(
        matches!(err, TossError::CorruptInput { .. }),
        "{name}: {err}"
    );
    // Flip each early byte in turn; any answer but a panic will do.
    for at in 0..whole.len().min(200) {
        let mut bytes = whole.clone();
        bytes[at] ^= 0xff;
        let _ = decode_bytes(decode, &bytes);
    }
}
