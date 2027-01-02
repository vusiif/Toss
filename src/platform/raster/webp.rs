//! WebP, decoded the same way on every platform.
//!
//! WIC reads WebP only where a Microsoft Store extension happens to be
//! installed, and Toss has to work on a machine that has nothing. Both
//! backends therefore come here first and keep every other format.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use image_webp::{DecodingError, WebPDecoder};

use super::{Decoded, convert, corrupt, pixel_buffer, pixel_layout, premultiplied_bgra};
use crate::core::error::TossError;

/// EXIF holding nothing but a photo's usual tags is far below this. A larger
/// block, thumbnail and all, only costs the picture its rotation.
const MAX_EXIF: usize = 1024 * 1024;

/// Decode `path` when its header says WebP. `None` leaves the file, and any
/// error opening or reading it, to the platform's own decoder.
///
/// An animation shows its first frame, like a GIF. The shared budget covers
/// the canvas; the codec's working buffers come on top of it and are bounded
/// by the format's 16384 pixels per side.
pub(crate) fn decode(path: &Path) -> Result<Option<Decoded>, TossError> {
    let Some(file) = open(path) else {
        return Ok(None);
    };
    let refused = |err: DecodingError| corrupt(path, &err.to_string());
    let mut decoder = WebPDecoder::new(BufReader::new(file)).map_err(refused)?;
    let (width, height) = decoder.dimensions();
    let (_, length) = pixel_layout(path, width, height)?;

    decoder.set_memory_limit(MAX_EXIF);
    let orientation = match decoder.exif_metadata() {
        Ok(Some(exif)) => exif_orientation(&exif).unwrap_or(1),
        _ => 1,
    };

    // RGB or RGBA from the codec, then expanded in place to BGRA.
    let alpha = decoder.has_alpha();
    let native_length = if alpha { length } else { length / 4 * 3 };
    let mut pixels = pixel_buffer(length)?;
    decoder
        .read_image(&mut pixels[..native_length])
        .map_err(refused)?;
    if alpha {
        convert::<4>(&mut pixels, |&[r, g, b, a]| premultiplied_bgra(r, g, b, a));
    } else {
        convert::<3>(&mut pixels, |&[r, g, b]| [b, g, r, 255]);
    }

    Decoded {
        width,
        height,
        pixels,
    }
    .oriented(orientation)
    .map(Some)
}

/// The file rewound to its start, if it begins like a WebP.
fn open(path: &Path) -> Option<File> {
    let mut file = crate::core::input::open_file(path).ok()?;
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    file.rewind().ok()?;
    (header.starts_with(b"RIFF") && header.ends_with(b"WEBP")).then_some(file)
}

/// The orientation tag (274) in the first directory of a TIFF-shaped EXIF
/// block. Some writers keep the prefix JPEG puts in front of it.
fn exif_orientation(exif: &[u8]) -> Option<u8> {
    let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let little = match tiff.get(..4)? {
        b"II\x2a\0" => true,
        b"MM\0\x2a" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let directory = usize::try_from(long(4)?).ok()?;
    let entries = directory.checked_add(2)?;
    for index in 0..usize::from(short(directory)?) {
        let entry = entries.checked_add(index * 12)?;
        if short(entry)? == 274 {
            // One SHORT, stored in the entry itself.
            let valid = short(entry + 2)? == 3 && long(entry + 4)? == 1;
            return u8::try_from(short(entry + 8)?).ok().filter(|_| valid);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{decode, exif_orientation};
    use crate::core::error::TossError;
    use crate::platform::raster::Decoded;

    fn sample(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/image")
            .join(name)
    }

    fn webp(name: &str) -> Decoded {
        decode(&sample(name)).unwrap().expect("a WebP header")
    }

    fn decode_bytes(bytes: &[u8]) -> Result<Option<Decoded>, TossError> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        decode(file.path())
    }

    #[test]
    fn lossless_pixels_and_alpha_are_exact() {
        let image = webp("odd.webp");
        assert_eq!((image.width, image.height), (7, 5));
        // The generator paints every third diagonal in the second colour.
        for (i, pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
            let second = i != 0 && (i % 7 + i / 7) % 3 == 0;
            let expected = if second {
                [200, 90, 30, 255]
            } else {
                [10, 60, 200, 255]
            };
            assert_eq!(*pixel, expected, "pixel {i}");
        }
        // Red at half alpha, fully transparent, opaque green.
        assert_eq!(
            webp("alpha.webp").pixels,
            [0, 0, 128, 128, 0, 0, 0, 0, 0, 255, 0, 255]
        );
    }

    #[test]
    fn lossy_pixels_stay_close_to_the_png_they_came_from() {
        let image = webp("panel.webp");
        assert_eq!((image.width, image.height), (320, 200));
        let mut total = 0;
        for (i, pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % 320, i / 320);
            let expected = [128, (y * 255 / 199) as u8, (x * 255 / 319) as u8];
            for (actual, expected) in pixel.iter().zip(expected) {
                total += u64::from(actual.abs_diff(expected));
            }
            assert_eq!(pixel[3], 255);
        }
        let average = total as f64 / (320.0 * 200.0 * 3.0);
        assert!(average < 3.0, "average error {average}");
    }

    #[test]
    fn an_animation_shows_its_first_frame() {
        let image = webp("animated.webp");
        assert_eq!((image.width, image.height), (6, 4));
        assert_eq!(image.pixels, [10, 60, 200, 255].repeat(24));
    }

    #[test]
    fn exif_orientation_rotates_the_picture() {
        // Stored 3x2 with orientation 6: the left column becomes the top row.
        let image = webp("rotated.webp");
        assert_eq!((image.width, image.height), (2, 3));
        let reds: Vec<u8> = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[2])
            .collect();
        assert_eq!(reds, [40, 10, 50, 20, 60, 30]);
    }

    #[test]
    fn exif_is_read_in_both_byte_orders_and_ignored_when_damaged() {
        let little = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0";
        let big = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0";
        assert_eq!(exif_orientation(little), Some(6));
        assert_eq!(exif_orientation(big), Some(6));
        assert_eq!(
            exif_orientation(&[b"Exif\0\0".as_slice(), big].concat()),
            Some(6)
        );
        for length in 0..18 {
            assert_eq!(exif_orientation(&little[..length]), None, "{length}");
        }
        let mut wrong_type = *little;
        wrong_type[12] = 4;
        assert_eq!(exif_orientation(&wrong_type), None);
        assert_eq!(exif_orientation(b"II\x2a\0\xff\xff\xff\xff"), None);
    }

    #[test]
    fn other_files_are_left_to_the_platform_decoder() {
        for name in ["odd.png", "truncated.png", "missing.webp"] {
            assert!(decode(&sample(name)).unwrap().is_none(), "{name}");
        }
        assert!(decode_bytes(b"RIFF\0\0\0\0WAVEfmt ").unwrap().is_none());
    }

    #[test]
    fn damage_is_a_corrupt_input_and_never_a_panic() {
        for name in ["odd.webp", "alpha.webp", "panel.webp", "animated.webp"] {
            let whole = std::fs::read(sample(name)).unwrap();
            for length in [12, 16, 20, 25, 30, whole.len() / 2] {
                let err = decode_bytes(&whole[..length]).unwrap_err();
                assert!(
                    matches!(err, TossError::CorruptInput { .. }),
                    "{name} cut at {length}: {err}"
                );
            }
            // Flip each early byte in turn; any answer but a panic will do.
            for at in 12..whole.len().min(80) {
                let mut bytes = whole.clone();
                bytes[at] ^= 0xff;
                let _ = decode_bytes(&bytes);
            }
        }
    }

    #[test]
    fn an_oversized_canvas_is_refused_before_the_pixels_are_allocated() {
        // VP8X stores the canvas as two 24-bit sizes minus one.
        let mut bytes = std::fs::read(sample("animated.webp")).unwrap();
        assert_eq!(&bytes[12..16], b"VP8X");
        bytes[24..27].copy_from_slice(&39_999_u32.to_le_bytes()[..3]);
        let err = decode_bytes(&bytes).unwrap_err();
        assert!(err.to_string().contains("native viewer limit"), "{err}");
    }
}
