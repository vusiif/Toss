//! Decoding an image with WIC — no window involved.
//!
//! Split from the viewer on purpose (`IMAGE_VIEWER.md` §8): this half runs on
//! a headless CI machine, which is the only way "does WIC actually work"
//! becomes a question a pipeline can answer rather than one a person has to
//! be asked.

use std::mem::DropGuard;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ,
    WINCODEC_ERR_PROPERTYNOTFOUND,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatTiff,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Variant::{VT_UI1, VT_UI2, VT_UI4, VT_VECTOR};
use windows::core::{Error, PCWSTR, w};

use crate::core::error::TossError;
use crate::platform::raster::{
    Decoded, MAX_TIFF_PAGES, corrupt, ico, pixel_buffer, pixel_layout, webp,
};

/// Decode `path` into 32-bit PBGRA, or say why it could not be done.
pub(crate) fn decode(path: &Path) -> Result<Decoded, TossError> {
    decode_with_page(path, 0).map(|(image, _)| image)
}

/// Decode page 0 of `path` and report a page count when it is a multi-page TIFF.
pub(crate) fn open(path: &Path) -> Result<(Decoded, Option<usize>), TossError> {
    decode_with_page(path, 0)
}

/// Decode one 0-based `page` of a multi-page TIFF.
pub(crate) fn decode_page(path: &Path, page: usize) -> Result<Decoded, TossError> {
    if page >= MAX_TIFF_PAGES {
        return Err(TossError::other(format!(
            "{}: TIFF page {} exceeds the {MAX_TIFF_PAGES}-page limit",
            path.display(),
            page + 1
        )));
    }
    decode_with_page(path, page).map(|(image, _)| image)
}

fn decode_with_page(path: &Path, page: usize) -> Result<(Decoded, Option<usize>), TossError> {
    if page == 0
        && let Some(image) = webp::decode(path)?
    {
        return Ok((image, None));
    }
    let icon = if page == 0 { ico::largest(path)? } else { None };
    // SAFETY: the reserved pointer is null, and the guard pairs every
    // successful initialization with CoUninitialize on this thread.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(platform)?;
    let _apartment = DropGuard::new((), |()| {
        // SAFETY: initialization succeeded, and this runs on the same thread
        // after the WIC objects have been dropped.
        unsafe { CoUninitialize() };
    });
    let wide = wide_path(path)?;

    // SAFETY:
    // - `wide` is NUL-terminated, outlives the block and is only read; WIC
    //   copies the name rather than keeping it;
    // - `icon` outlives the stream reading it, and is not changed meanwhile;
    // - every interface below arrives inside a `Result`, is borrowed only
    //   until the block ends, and is released by windows-rs when it drops —
    //   the converter holds its own reference to the frame, so the frame and
    //   factory may go out of scope while the converter is still in use;
    // - `pixels` is plain storage whose length is computed from dimensions
    //   WIC itself reported, checked for overflow before allocation, and
    //   passed to `CopyPixels` as the buffer it is.
    unsafe {
        // The two object *factories* are about this machine working, not
        // about this file: a failure there is a broken Windows, not a broken
        // picture, so it stays a generic failure (§24's 1) rather than
        // being reported as a corrupt input the user could fix.
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|err| super::failed("decode the image", err))?;

        // Everything from here down is about *this file*, and `refused` is
        // the one place that decides which number it answers with.
        let decoder = match &icon {
            Some(picture) => factory.CreateStream().and_then(|stream| {
                stream.InitializeFromMemory(picture)?;
                factory.CreateDecoderFromStream(
                    &stream,
                    std::ptr::null(),
                    WICDecodeMetadataCacheOnDemand,
                )
            }),
            None => factory.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            ),
        }
        .map_err(|err| refused(path, err))?;
        let container_format = decoder.GetContainerFormat().ok();
        let tiff_pages = if container_format == Some(GUID_ContainerFormatTiff) {
            decoder
                .GetFrameCount()
                .ok()
                .map(|count| (count as usize).min(MAX_TIFF_PAGES))
                .filter(|&count| count > 1)
        } else {
            None
        };
        let frame = decoder
            .GetFrame(page as u32)
            .map_err(|err| refused(path, err))?;

        // Reject dimensions before initializing pixel conversion or allocating
        // our output. WIC's private decoder allocations are outside this budget.
        let (mut width, mut height) = (0_u32, 0_u32);
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|err| refused(path, err))?;
        let (stride, length) = pixel_layout(path, width, height)?;
        // Where each format keeps EXIF tag 274, and what else a TIFF has to say.
        let mut orientation = None;
        let mut extra_channel = false;
        match container_format {
            Some(format) if format == GUID_ContainerFormatJpeg => {
                if let StoredUnsigned::Value(value) =
                    stored_unsigned(&frame, w!("/app1/ifd/{ushort=274}"), false)
                {
                    orientation = Some(value);
                }
            }
            Some(format) if format == GUID_ContainerFormatTiff => {
                // WIC answers a compression it does not know with black pixels
                // instead of an error. Only a genuinely absent tag uses the
                // TIFF default (1: uncompressed).
                match stored_unsigned(&frame, w!("/ifd/{ushort=259}"), false) {
                    StoredUnsigned::Missing => {}
                    StoredUnsigned::Value(compression)
                        if u16::try_from(compression)
                            .ok()
                            .is_some_and(|code| TIFF_COMPRESSIONS.contains(&code)) => {}
                    StoredUnsigned::Value(compression) => {
                        return Err(TossError::not_implemented(format!(
                            "{}: TIFF compression method {compression}",
                            path.display()
                        )));
                    }
                    StoredUnsigned::Other => {
                        return Err(TossError::not_implemented(format!(
                            "{}: unsupported TIFF compression tag",
                            path.display()
                        )));
                    }
                }
                if let StoredUnsigned::Value(value) =
                    stored_unsigned(&frame, w!("/ifd/{ushort=274}"), false)
                {
                    orientation = Some(value);
                }
                // WIC takes any fourth channel for opacity, even one the file
                // says is something else.
                extra_channel = matches!(
                    stored_unsigned(&frame, w!("/ifd/{ushort=338}"), true),
                    StoredUnsigned::Value(0)
                );
            }
            _ => {}
        }
        let orientation = orientation
            .and_then(|value| u8::try_from(value).ok())
            .unwrap_or(1);

        let converter = factory
            .CreateFormatConverter()
            .map_err(|err| super::failed("decode the image", err))?;
        converter
            .Initialize(
                &frame,
                if extra_channel {
                    &GUID_WICPixelFormat32bppBGRA
                } else {
                    &GUID_WICPixelFormat32bppPBGRA
                },
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|err| refused(path, err))?;

        let (mut converted_width, mut converted_height) = (0_u32, 0_u32);
        converter
            .GetSize(&mut converted_width, &mut converted_height)
            .map_err(|err| refused(path, err))?;
        if (converted_width, converted_height) != (width, height) {
            return Err(corrupt(
                path,
                "pixel converter changed the image dimensions",
            ));
        }
        let mut pixels = pixel_buffer(length)?;
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .map_err(|err| refused(path, err))?;
        if extra_channel {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }

        let decoded = Decoded {
            width,
            height,
            pixels,
        }
        .oriented(orientation)?;
        Ok((decoded, tiff_pages))
    }
}

/// None, the CCITT fax methods, LZW, both kinds of JPEG, both numbers of
/// Deflate, and PackBits.
const TIFF_COMPRESSIONS: [u16; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 32773, 32946];

/// Result of reading an unsigned integer metadata entry from WIC.
enum StoredUnsigned {
    /// The entry is absent from the frame's metadata.
    Missing,
    /// The entry holds an unsigned integer (or the first element of one).
    Value(u32),
    /// The entry exists (or could not be read as absent) with another type.
    Other,
}

/// Read an unsigned integer metadata entry (BYTE, SHORT or LONG, and
/// optionally the first element of a vector of those).
fn stored_unsigned(
    frame: &IWICBitmapFrameDecode,
    query: PCWSTR,
    allow_vector: bool,
) -> StoredUnsigned {
    // SAFETY: every caller passes a static wide string and the initialized out
    // parameter is cleared by PROPVARIANT's Drop, including on failure. Union
    // members are only read for the exact matching `vt` tag, and vector
    // pointers are checked for non-empty count and non-null before reading
    // element 0.
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else {
            return StoredUnsigned::Other;
        };
        let mut value = PROPVARIANT::default();
        if let Err(err) = reader.GetMetadataByName(query, &mut value) {
            return if err.code() == WINCODEC_ERR_PROPERTYNOTFOUND {
                StoredUnsigned::Missing
            } else {
                StoredUnsigned::Other
            };
        }
        let header = &*value.Anonymous.Anonymous;
        match header.vt {
            VT_UI1 => StoredUnsigned::Value(u32::from(header.Anonymous.bVal)),
            VT_UI2 => StoredUnsigned::Value(u32::from(header.Anonymous.uiVal)),
            VT_UI4 => StoredUnsigned::Value(header.Anonymous.ulVal),
            vt if allow_vector && vt == (VT_VECTOR | VT_UI1) => {
                let vec = header.Anonymous.caub;
                if vec.cElems > 0 && !vec.pElems.is_null() {
                    StoredUnsigned::Value(u32::from(*vec.pElems))
                } else {
                    StoredUnsigned::Other
                }
            }
            vt if allow_vector && vt == (VT_VECTOR | VT_UI2) => {
                let vec = header.Anonymous.caui;
                if vec.cElems > 0 && !vec.pElems.is_null() {
                    StoredUnsigned::Value(u32::from(*vec.pElems))
                } else {
                    StoredUnsigned::Other
                }
            }
            vt if allow_vector && vt == (VT_VECTOR | VT_UI4) => {
                let vec = header.Anonymous.caul;
                if vec.cElems > 0 && !vec.pElems.is_null() {
                    StoredUnsigned::Value(*vec.pElems)
                } else {
                    StoredUnsigned::Other
                }
            }
            _ => StoredUnsigned::Other,
        }
    }
}

/// The path as WIC wants it: a NUL-terminated UTF-16 buffer.
///
/// A Windows path already *is* UTF-16, so this widens rather than converts —
/// a name with no UTF-8 form still reaches the decoder (§22). An interior NUL
/// cannot be represented in a C string at all and is refused rather than
/// truncated at the first one (§16, §23).
fn wide_path(path: &Path) -> Result<Vec<u16>, TossError> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();

    if wide.contains(&0) {
        // The path came from the command line, and one with an interior NUL
        // is not a path Windows can name at all — so this is the argument's
        // fault, not the file's (§24: 2 rather than 6).
        return Err(TossError::invalid_arguments(format!(
            "path cannot be opened: {}",
            path.display()
        )));
    }
    wide.push(0);

    Ok(wide)
}

/// A `windows-rs` failure about *this machine*, in words a person can act
/// on (§23). Not for failures about the file being decoded — those go
/// through [`refused`], which knows which of §24's numbers each one earns.
fn platform(err: Error) -> TossError {
    super::failed("decode the image", err)
}

/// A decoder said no. This is the one place that decides which of §24's
/// numbers a failed decode answers with.
///
/// Toss only reaches a decoder with a file it has already classified as an
/// image — by extension or by magic (§6) — so a decoder that refuses it is
/// reporting on the *contents*. That is §24's "corrupt or incomplete",
/// **exit 6**, not exit 3: the format was recognised, the bytes were not
/// usable as that format. WIC's own text (`Unknown image format`) reads
/// like "unsupported", but it is answering for a file whose extension said
/// `png`, and the difference between "no decoder for this" and "this is no
/// longer a png" is exactly what the two codes exist to keep apart.
///
/// Two answers are about the file's *availability* rather than its contents
/// and keep their own numbers: a file that vanished is 4, one that is shut
/// against us is 5. A script waiting for a lock to clear has no use for
/// being told the picture is broken.
fn refused(path: &Path, err: Error) -> TossError {
    let code = err.code().0;

    if code == from_win32(ERROR_ACCESS_DENIED.0) {
        return TossError::PermissionDenied(path.to_path_buf());
    }
    if code == from_win32(ERROR_FILE_NOT_FOUND.0) || code == from_win32(ERROR_PATH_NOT_FOUND.0) {
        return TossError::InputNotFound(path.to_path_buf());
    }

    corrupt(path, &err.to_string())
}

/// A Win32 error code in its HRESULT form: `HRESULT_FROM_WIN32(n)` puts the
/// code in the low word under facility 5. Computed rather than imported
/// because `windows-rs` 0.62 does not export the conversion helper.
const fn from_win32(code: u32) -> i32 {
    (0x8007_0000_u32 | code) as i32
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::decode;
    use crate::core::error::TossError;

    #[test]
    fn wic_applies_jpeg_orientation() {
        crate::platform::raster::check_jpeg_orientation(decode);
    }

    #[test]
    fn tiff_samples_keep_their_pixels_and_orientation() {
        crate::platform::raster::samples::check_tiff(decode);
    }

    #[test]
    fn wic_handles_byte_compression_and_multi_extra_samples_tags() {
        let write_and_decode = |bytes: &[u8]| {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("sample.tif");
            std::fs::write(&path, bytes).unwrap();
            decode(&path)
        };

        // Compression stored as BYTE with an unknown code is refused as unsupported, not black.
        let mut bytes = crate::platform::raster::samples::synthetic_grey_tiff(8, 1, None);
        // Tag 259 is entry index 3 (offset 8 + 2 + 3 * 12 = 46).
        bytes[46 + 2..46 + 8].copy_from_slice(&[1, 0, 1, 0, 0, 0]);
        bytes[46 + 8..46 + 12].copy_from_slice(&200_u32.to_le_bytes());
        let err = write_and_decode(&bytes).unwrap_err();
        assert!(matches!(err, TossError::NotImplemented(_)), "{err}");

        // 5-channel RGB + two unspecified extra channels (ExtraSamples = [0, 0])
        // keeps its RGB color instead of premultiplying by channel 4 = 0.
        let ifd_offset = 8_u32;
        let bps_offset = ifd_offset + 2 + 10 * 12 + 4;
        let data_offset = bps_offset + 10;
        let data = [200_u8, 100, 50, 0, 0];
        let entries: [(u16, u16, u32, u32); 10] = [
            (256, 3, 1, 1),
            (257, 3, 1, 1),
            (258, 3, 5, bps_offset),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, data_offset),
            (277, 3, 1, 5),
            (278, 3, 1, 1),
            (279, 4, 1, data.len() as u32),
            (338, 3, 2, 0),
        ];
        let mut rgb5 = Vec::new();
        rgb5.extend_from_slice(b"II\x2a\x00");
        rgb5.extend_from_slice(&ifd_offset.to_le_bytes());
        rgb5.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            rgb5.extend_from_slice(&tag.to_le_bytes());
            rgb5.extend_from_slice(&kind.to_le_bytes());
            rgb5.extend_from_slice(&count.to_le_bytes());
            rgb5.extend_from_slice(&value.to_le_bytes());
        }
        rgb5.extend_from_slice(&0_u32.to_le_bytes());
        for _ in 0..5 {
            rgb5.extend_from_slice(&8_u16.to_le_bytes());
        }
        rgb5.extend_from_slice(&data);

        let image = write_and_decode(&rgb5).unwrap();
        assert_eq!(image.pixels, [50, 100, 200, 255]);

        // ExtraSamples=0 stored as LONG still treats the fourth channel as non-alpha.
        let mut long_extra = std::fs::read(sample("alpha.tif")).unwrap();
        let dir = u32::from_le_bytes(*long_extra[4..].first_chunk().unwrap()) as usize;
        let entry = (dir + 2..long_extra.len())
            .step_by(12)
            .find(|&at| long_extra[at..at + 2] == 338_u16.to_le_bytes())
            .unwrap();
        long_extra[entry + 2..][..6].copy_from_slice(&[4, 0, 1, 0, 0, 0]);
        long_extra[entry + 8..][..4].copy_from_slice(&0_u32.to_le_bytes());
        assert_eq!(
            write_and_decode(&long_extra).unwrap().pixels,
            [0, 0, 255, 255, 0, 0, 0, 255, 0, 255, 0, 255]
        );
    }

    #[test]
    fn the_largest_picture_of_an_icon_is_shown() {
        crate::platform::raster::samples::check_icons(decode);
    }

    #[test]
    fn multipage_tiff_pages_decode_in_order() {
        crate::platform::raster::samples::check_multipage_tiff(super::open, super::decode_page);
    }

    #[test]
    fn oversized_bmp_is_refused_through_wic_without_pixel_payload() {
        let path =
            std::env::temp_dir().join(format!("toss-image-budget-{}.bmp", std::process::id()));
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

    /// The colour every lossless sample was written with, in RGB.
    const TOP_LEFT: [u8; 3] = [200, 60, 10];

    /// `(name, width, height)`. The sizes are deliberately not all multiples
    /// of four, because a decoder that gets the row stride wrong still
    /// succeeds on 8x8 and only fails on 7x5.
    const SAMPLES: [(&str, u32, u32); 7] = [
        ("odd.webp", 7, 5),
        ("odd.png", 7, 5),
        ("odd.bmp", 9, 4),
        ("small.gif", 5, 3),
        ("block.jpg", 8, 8),
        ("unicode 中文 😊.png", 3, 3),
        ("panel.png", 320, 200),
    ];

    /// Formats that cannot lose a pixel, so the first one can be compared
    /// exactly rather than merely being present.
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
            assert_eq!(
                image.pixels.len(),
                (width * height * 4) as usize,
                "{name} is not 32 bits per pixel with no row padding"
            );
            assert!(
                image.pixels.iter().any(|byte| *byte != 0),
                "{name} decoded to nothing but zeroes"
            );
        }
    }

    #[test]
    fn lossless_samples_keep_the_colour_they_were_written_with() {
        // PBGRA, so the RGB triple arrives back to front.
        let expected = [TOP_LEFT[2], TOP_LEFT[1], TOP_LEFT[0], 255];

        for name in LOSSLESS {
            let image = decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));

            assert_eq!(
                &image.pixels[..4],
                &expected,
                "{name} decoded the wrong pixel, which means the channel order is wrong"
            );
        }
    }

    #[test]
    fn a_name_without_an_ascii_form_reaches_the_decoder() {
        // §22: the file name goes to WIC as UTF-16, so a name with no UTF-8
        // form is an ordinary case rather than an edge that fails.
        let image = decode(&sample("unicode 中文 😊.png")).expect("the sample decodes");

        assert_eq!((image.width, image.height), (3, 3));
    }

    #[test]
    fn a_broken_png_is_reported_as_a_corrupt_input_not_a_failure() {
        // §24 keeps exit 6 and exit 1 apart, and this is the case that
        // earns the 6: the extension said `png`, the format was recognised,
        // and the bytes inside are not one. Reporting it as a generic
        // failure would tell a script nothing — a script cannot act on
        // "something went wrong" the way it can on "this file is broken".
        //
        // The fixture stops inside its header on purpose. A file cut in the
        // middle of its pixel data is a different case — WIC returns the rows
        // it managed to read and zeroes the rest — and asserting on that
        // would be asserting how the OS happens to behave today.
        let err = decode(&sample("truncated.png")).expect_err("a broken PNG is not an image");

        assert!(
            matches!(err, TossError::CorruptInput { .. }),
            "expected a corrupt input, got {err:?}"
        );
        assert_eq!(
            err.exit_code(),
            crate::core::exit_code::ExitCode::CorruptInput,
            "the number §24 tables for this is 6, got {err}"
        );
        assert!(
            err.to_string().contains("truncated.png"),
            "the error should name the file it is about: {err}"
        );
    }

    #[test]
    fn a_file_that_is_not_an_image_at_all_is_refused_without_panic() {
        // Reached only by calling the decoder directly — `toss view` is
        // refused by the classifier long before this (§6), so what is
        // asserted here is that a wrong input never *panics* (§23) and
        // never masquerades as a system fault.
        let err = decode(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect_err("a manifest is not a picture");

        assert!(
            matches!(err, TossError::CorruptInput { .. }),
            "expected a decode failure, got {err:?}"
        );
    }
}
