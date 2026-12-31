//! TIFF and icon samples every platform's decoder must read alike.

use std::path::{Path, PathBuf};

use super::Decoded;
use crate::core::error::TossError;

type Decode = fn(&Path) -> Result<Decoded, TossError>;
type Open = fn(&Path) -> Result<(Decoded, Option<usize>), TossError>;
type DecodePage = fn(&Path, usize) -> Result<Decoded, TossError>;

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

    // Compression stored as LONG still enforces the allowlist while accepting 1.
    let mut bytes = synthetic_grey_tiff(8, 1, None);
    let entry = tiff_entry(&bytes, 259);
    bytes[entry + 2..][..6].copy_from_slice(&[4, 0, 1, 0, 0, 0]);
    bytes[entry + 8..][..4].copy_from_slice(&1_u32.to_le_bytes());
    let decoded = decode_bytes(decode, &bytes).unwrap();
    assert_eq!(pixels(&decoded), [[0x80, 0x80, 0x80, 255]; 4]);

    bytes[entry + 8..][..4].copy_from_slice(&34_925_u32.to_le_bytes());
    let err = decode_bytes(decode, &bytes).unwrap_err();
    assert!(matches!(err, TossError::NotImplemented(_)), "{err}");

    // Single-channel grayscale with a stray ExtraSamples tag stays opaque
    // instead of reading past its sole channel.
    for bits in [1_u16, 8, 16] {
        for photometric in [0_u16, 1] {
            for extra in [1_u16, 2] {
                let bytes = synthetic_grey_tiff(bits, photometric, Some(extra));
                let decoded = decode_bytes(decode, &bytes).unwrap_or_else(|err| {
                    panic!("bits={bits} photo={photometric} extra={extra}: {err}")
                });
                assert_eq!((decoded.width, decoded.height), (2, 2));
                assert!(
                    pixels(&decoded).iter().all(|px| px[3] == 255),
                    "bits={bits} photo={photometric} extra={extra}: expected opaque pixels"
                );
            }
        }
    }

    let mut bytes = whole;
    let entry = tiff_entry(&bytes, 256);
    bytes[entry + 2..][..6].copy_from_slice(&[4, 0, 1, 0, 0, 0]);
    bytes[entry + 8..][..4].copy_from_slice(&40_000_u32.to_le_bytes());
    let err = decode_bytes(decode, &bytes).unwrap_err();
    assert!(err.to_string().contains("native viewer limit"), "{err}");
}

/// Minimal 2x2 uncompressed single-channel grayscale TIFF with an optional ExtraSamples tag.
pub(crate) fn synthetic_grey_tiff(bits: u16, photometric: u16, extra: Option<u16>) -> Vec<u8> {
    let row_bytes = (2 * usize::from(bits)).div_ceil(8);
    let data = vec![0x80_u8; row_bytes * 2];
    let ifd_offset = 8_u32;
    let count = if extra.is_some() { 10_u32 } else { 9_u32 };
    let data_offset = ifd_offset + 2 + count * 12 + 4;
    let mut entries = vec![
        (256_u16, 3_u16, 1_u32, 2_u32),
        (257, 3, 1, 2),
        (258, 3, 1, u32::from(bits)),
        (259, 3, 1, 1),
        (262, 3, 1, u32::from(photometric)),
        (273, 4, 1, data_offset),
        (277, 3, 1, 1),
        (278, 3, 1, 2),
        (279, 4, 1, data.len() as u32),
    ];
    if let Some(kind) = extra {
        entries.push((338, 3, 1, u32::from(kind)));
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"II\x2a\x00");
    out.extend_from_slice(&ifd_offset.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&data);
    out
}

/// Minimal two-page uncompressed 8-bit grayscale TIFF with distinct pixel shades.
pub(crate) fn synthetic_two_page_tiff(page0_shade: u8, page1_shade: u8) -> Vec<u8> {
    const IFD_SIZE: u32 = 2 + 9 * 12 + 4;
    let ifd0_offset = 8_u32;
    let data0_offset = ifd0_offset + IFD_SIZE;
    let ifd1_offset = data0_offset + 4;
    let data1_offset = ifd1_offset + IFD_SIZE;

    let write_ifd = |out: &mut Vec<u8>, data_offset: u32, next_ifd: u32| {
        let entries = [
            (256_u16, 3_u16, 1_u32, 2_u32),
            (257, 3, 1, 2),
            (258, 3, 1, 8),
            (259, 3, 1, 1),
            (262, 3, 1, 1),
            (273, 4, 1, data_offset),
            (277, 3, 1, 1),
            (278, 3, 1, 2),
            (279, 4, 1, 4),
        ];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&next_ifd.to_le_bytes());
    };

    let mut out = Vec::new();
    out.extend_from_slice(b"II\x2a\x00");
    out.extend_from_slice(&ifd0_offset.to_le_bytes());
    write_ifd(&mut out, data0_offset, ifd1_offset);
    out.extend_from_slice(&[page0_shade; 4]);
    write_ifd(&mut out, data1_offset, 0);
    out.extend_from_slice(&[page1_shade; 4]);
    out
}

pub(crate) fn check_multipage_tiff(open: Open, decode_page: DecodePage) {
    let root = tempfile::tempdir().unwrap();
    let multi = root.path().join("pages.tif");
    std::fs::write(&multi, synthetic_two_page_tiff(0x40, 0xC0)).unwrap();

    let (page0, pages) = open(&multi).unwrap();
    assert_eq!(pages, Some(2));
    assert_eq!((page0.width, page0.height), (2, 2));
    assert_eq!(pixels(&page0), [[0x40, 0x40, 0x40, 255]; 4]);

    let page1 = decode_page(&multi, 1).unwrap();
    assert_eq!((page1.width, page1.height), (2, 2));
    assert_eq!(pixels(&page1), [[0xC0, 0xC0, 0xC0, 255]; 4]);

    // Single-page TIFF reports None so directory sibling browsing stays active.
    let single = root.path().join("single.tif");
    std::fs::write(&single, synthetic_grey_tiff(8, 1, None)).unwrap();
    let (_, single_pages) = open(&single).unwrap();
    assert_eq!(single_pages, None);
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
