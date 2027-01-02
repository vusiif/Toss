//! Decoding an image with the bundled codecs — no window involved.
//!
//! The same contract as the Windows (WIC) decoder: premultiplied BGRA, the
//! shared budget checked from the header *before* the pixel buffer exists,
//! and the same exit codes for the same causes (4 missing, 5 refused,
//! 6 not decodable as the format it claimed to be).

use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::Path;

use image_codecs::{ColorType, ImageDecoder, ImageError, ImageReader, Limits};

use super::tiff;
use crate::core::error::TossError;
use crate::platform::raster::{
    Decoded, MAX_DIMENSION, MAX_PIXEL_BYTES, convert, corrupt, ico, pixel_buffer, pixel_layout,
    premultiplied_bgra, webp,
};

/// Decode `path` into premultiplied BGRA, or say why it could not be done.
pub(crate) fn decode(path: &Path) -> Result<Decoded, TossError> {
    if let Some(image) = webp::decode(path)? {
        return Ok(image);
    }
    if let Some(image) = tiff::decode(path)? {
        return Ok(image);
    }
    if let Some(picture) = ico::largest(path)? {
        return decode_from(path, Cursor::new(picture));
    }
    let file = crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
    decode_from(path, BufReader::new(file))
}

/// Decode `path` and report a page count when it is a multi-page TIFF.
pub(crate) fn open(path: &Path) -> Result<(Decoded, Option<usize>), TossError> {
    if let Some(image) = webp::decode(path)? {
        return Ok((image, None));
    }
    if let Some((image, pages)) = tiff::open(path)? {
        return Ok((image, (pages > 1).then_some(pages)));
    }
    if let Some(picture) = ico::largest(path)? {
        return Ok((decode_from(path, Cursor::new(picture))?, None));
    }
    let file = crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
    Ok((decode_from(path, BufReader::new(file))?, None))
}

/// Decode one 0-based page of a multi-page TIFF.
pub(crate) fn decode_tiff_page(path: &Path, page: usize) -> Result<Decoded, TossError> {
    tiff::decode_page(path, page)
}

/// Decode what `source` holds; `path` only names it in errors.
fn decode_from(path: &Path, source: impl BufRead + Seek) -> Result<Decoded, TossError> {
    let reader = ImageReader::new(source)
        .with_guessed_format()
        .map_err(|err| TossError::from_io(path, err))?;
    let Some(format) = reader.format() else {
        return Err(corrupt(path, "not a supported image format"));
    };
    let mut decoder = reader.into_decoder().map_err(|err| refused(path, err))?;

    // The codec's own working memory is capped as well as our output: a
    // header that lies about its size must not make the decoder allocate.
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_PIXEL_BYTES * 2);
    decoder
        .set_limits(limits)
        .map_err(|err| refused(path, err))?;

    let (width, height) = decoder.dimensions();
    let (_, length) = pixel_layout(path, width, height)?;
    let color = decoder.color_type();
    let orientation = if format == image_codecs::ImageFormat::Jpeg {
        decoder.orientation().map(|o| o.to_exif()).unwrap_or(1)
    } else {
        1
    };

    let native_length = native_size(color, length, decoder.total_bytes())
        .ok_or_else(|| corrupt(path, &format!("unsupported pixel layout {color:?}")))?;
    let mut pixels = pixel_buffer(native_length.max(length))?;
    decoder
        .read_image(&mut pixels[..native_length])
        .map_err(|err| refused(path, err))?;

    to_premultiplied_bgra(color, &mut pixels)
        .ok_or_else(|| corrupt(path, &format!("unsupported pixel layout {color:?}")))?;
    if native_length > length {
        pixels.truncate(length);
        pixels.shrink_to_fit();
    }

    Decoded {
        width,
        height,
        pixels,
    }
    .oriented(orientation)
}

/// The BGRA size has already passed the shared pixel budget. A native pixel
/// has at most four 16-bit channels, even before the in-place conversion.
fn native_size(color: ColorType, bgra_length: usize, reported: u64) -> Option<usize> {
    let bytes = usize::from(color.bytes_per_pixel());
    let expected = (bgra_length / 4).checked_mul(bytes)?;
    (bytes <= 8 && reported == expected as u64).then_some(expected)
}

fn to_premultiplied_bgra(color: ColorType, buffer: &mut [u8]) -> Option<()> {
    let bgra = premultiplied_bgra;
    let wide =
        |chunk: &[u8], i: usize| (u16::from_ne_bytes([chunk[2 * i], chunk[2 * i + 1]]) >> 8) as u8;
    match color {
        ColorType::L8 => convert::<1>(buffer, |&[l]| [l, l, l, 255]),
        ColorType::La8 => convert::<2>(buffer, |&[l, a]| bgra(l, l, l, a)),
        ColorType::Rgb8 => convert::<3>(buffer, |&[r, g, b]| [b, g, r, 255]),
        ColorType::Rgba8 => convert::<4>(buffer, |&[r, g, b, a]| bgra(r, g, b, a)),
        ColorType::L16 => convert::<2>(buffer, |p| {
            let l = wide(p, 0);
            [l, l, l, 255]
        }),
        ColorType::La16 => convert::<4>(buffer, |p| {
            let l = wide(p, 0);
            bgra(l, l, l, wide(p, 1))
        }),
        ColorType::Rgb16 => convert::<6>(buffer, |p| [wide(p, 2), wide(p, 1), wide(p, 0), 255]),
        ColorType::Rgba16 => convert::<8>(buffer, |p| {
            bgra(wide(p, 0), wide(p, 1), wide(p, 2), wide(p, 3))
        }),
        _ => return None,
    }
    Some(())
}

/// A codec said no. The one place that decides which of §24's numbers a
/// failed decode answers with, mirroring the WIC backend's `refused`.
fn refused(path: &Path, err: ImageError) -> TossError {
    match err {
        // The file is already open, so a read that fails now is about its
        // contents (a truncated stream is `UnexpectedEof`), not about
        // availability — except the two cases that keep their own numbers.
        ImageError::IoError(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            TossError::from_io(path, err)
        }
        ImageError::IoError(err) => corrupt(path, &err.to_string()),
        ImageError::Limits(_) => TossError::other(format!(
            "{}: image exceeds the native viewer limit (32768 pixels per side, 64 Mi pixels, 256 MiB decoded)",
            path.display()
        )),
        other => corrupt(path, &other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::decode;
    use crate::core::error::TossError;

    #[test]
    fn portable_decoder_applies_jpeg_orientation() {
        crate::platform::raster::check_jpeg_orientation(decode);
    }

    #[test]
    fn tiff_samples_keep_their_pixels_and_orientation() {
        crate::platform::raster::samples::check_tiff(decode);
        crate::platform::raster::samples::check_multipage_tiff(
            super::open,
            super::decode_tiff_page,
        );
    }

    #[test]
    fn the_largest_picture_of_an_icon_is_shown() {
        crate::platform::raster::samples::check_icons(decode);
    }

    /// The colour every lossless sample was written with, in RGB.
    const TOP_LEFT: [u8; 3] = [200, 60, 10];

    /// `(name, width, height)` — the same corpus the WIC decoder is held to.
    const SAMPLES: [(&str, u32, u32); 7] = [
        ("odd.webp", 7, 5),
        ("odd.png", 7, 5),
        ("odd.bmp", 9, 4),
        ("small.gif", 5, 3),
        ("block.jpg", 8, 8),
        ("unicode 中文 😊.png", 3, 3),
        ("panel.png", 320, 200),
    ];

    const LOSSLESS: [&str; 5] = ["odd.webp", "odd.png", "odd.bmp", "small.gif", "panel.png"];

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("corpus")
            .join("image")
            .join(name)
    }

    #[test]
    fn every_sample_decodes_to_the_size_it_advertises() {
        for (name, width, height) in SAMPLES {
            let image = decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!((image.width, image.height), (width, height), "{name}");
            assert_eq!(image.pixels.len(), (width * height * 4) as usize, "{name}");
            assert!(image.pixels.iter().any(|byte| *byte != 0), "{name}");
        }
    }

    #[test]
    fn lossless_samples_keep_the_colour_they_were_written_with() {
        let expected = [TOP_LEFT[2], TOP_LEFT[1], TOP_LEFT[0], 255];
        for name in LOSSLESS {
            let image = decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(&image.pixels[..4], &expected, "{name}: wrong channel order");
        }
    }

    #[test]
    fn a_broken_png_is_a_corrupt_input() {
        let err = decode(&sample("truncated.png")).expect_err("a broken PNG is not an image");
        assert!(matches!(err, TossError::CorruptInput { .. }), "{err:?}");
        assert!(err.to_string().contains("truncated.png"), "{err}");
    }

    #[test]
    fn a_missing_file_is_not_found() {
        let err = decode(&sample("missing.png")).expect_err("absent");
        assert!(matches!(err, TossError::InputNotFound(_)), "{err:?}");
    }

    #[test]
    fn a_file_that_is_not_an_image_is_refused_without_panic() {
        let err = decode(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect_err("a manifest is not a picture");
        assert!(matches!(err, TossError::CorruptInput { .. }), "{err:?}");
    }

    #[test]
    fn an_oversized_header_is_refused_before_the_pixels_are_allocated() {
        let path =
            std::env::temp_dir().join(format!("toss-portable-budget-{}.bmp", std::process::id()));
        let mut bytes = std::fs::read(sample("odd.bmp")).unwrap();
        bytes[18..22].copy_from_slice(&40_000_i32.to_le_bytes());
        bytes[22..26].copy_from_slice(&1_i32.to_le_bytes());
        bytes.resize(54 + 120_000, 0);
        bytes[2..6].copy_from_slice(&120_054_u32.to_le_bytes());
        bytes[34..38].copy_from_slice(&120_000_u32.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let result = decode(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("native viewer limit")
        );
    }

    #[test]
    fn in_place_conversion_preserves_neighbours_and_premultiplies_alpha() {
        use image_codecs::ColorType::*;
        let check = |color, mut bytes: Vec<u8>, expected: [u8; 12]| {
            let native = super::native_size(color, expected.len(), bytes.len() as u64).unwrap();
            bytes.resize(native.max(expected.len()), 0xEE);
            super::to_premultiplied_bgra(color, &mut bytes).unwrap();
            assert_eq!(bytes[..expected.len()], expected, "{color:?}");
        };
        for (narrow, wide, source, expected) in [
            (
                L8,
                L16,
                vec![1, 2, 3],
                [1, 1, 1, 255, 2, 2, 2, 255, 3, 3, 3, 255],
            ),
            (
                La8,
                La16,
                vec![200, 128, 42, 0, 99, 255],
                [100, 100, 100, 128, 0, 0, 0, 0, 99, 99, 99, 255],
            ),
            (
                Rgb8,
                Rgb16,
                vec![1, 2, 3, 4, 5, 6, 7, 8, 9],
                [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255],
            ),
            (
                Rgba8,
                Rgba16,
                vec![200, 100, 50, 128, 1, 2, 3, 0, 4, 5, 6, 255],
                [25, 50, 100, 128, 0, 0, 0, 0, 6, 5, 4, 255],
            ),
        ] {
            let words = source
                .iter()
                .flat_map(|&v| ((u16::from(v) << 8) | 0x5A).to_ne_bytes())
                .collect();
            check(narrow, source, expected);
            check(wide, words, expected);
        }
    }

    #[test]
    fn native_size_checks_codec_length_and_the_widest_supported_layout() {
        use image_codecs::ColorType;
        let max = super::MAX_PIXEL_BYTES;
        assert_eq!(
            super::native_size(ColorType::Rgba16, max as usize, max * 2),
            Some((max * 2) as usize)
        );
        assert_eq!(super::native_size(ColorType::Rgba8, 4, 8), None);
        assert_eq!(super::native_size(ColorType::Rgb32F, 4, 12), None);
    }
}
