//! TIFF, read with the `tiff` crate directly.
//!
//! The adapter in the `image` crate refuses layouts that scanners and fax
//! machines produce every day: palettes, 2- and 4-bit greys, grey with
//! transparency, and JPEG compression with its usual YCbCr colours. The codec
//! underneath delivers the samples of all of them, so they are turned into
//! pixels here. A file with several pages shows its first.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::{ColorType, TiffError};

use crate::core::error::TossError;
use crate::platform::raster::{
    Decoded, MAX_PIXEL_BYTES, corrupt, pixel_buffer, pixel_layout, premultiplied_bgra,
};

/// Decode `path` when its header says TIFF. `None` leaves the file, and any
/// error opening it, to the other codecs.
pub(super) fn decode(path: &Path) -> Result<Option<Decoded>, TossError> {
    let Ok(file) = File::open(path) else {
        return Ok(None);
    };
    let mut file = Source::new(file);
    let mut header = [0; 4];
    if file.read_exact(&mut header).is_err()
        || !matches!(
            &header,
            b"II\x2a\0" | b"MM\0\x2a" | b"II\x2b\0" | b"MM\0\x2b"
        )
    {
        return Ok(None);
    }
    // The codec will not hand out palette indices, but reads the very same
    // samples as grey ones.
    let palette = file.present_palette_as_grey(header[0] == b'I');
    file.rewind().map_err(|err| TossError::from_io(path, err))?;

    let refused = |err| refused(path, err);
    let mut limits = Limits::default();
    // Four 16-bit samples for every pixel of the largest picture.
    limits.decoding_buffer_size = MAX_PIXEL_BYTES as usize * 2;
    limits.intermediate_buffer_size = MAX_PIXEL_BYTES as usize * 2;
    let mut decoder = Decoder::new(file).map_err(refused)?.with_limits(limits);
    let (width, height) = decoder.dimensions().map_err(refused)?;
    let (_, length) = pixel_layout(path, width, height)?;

    let color = decoder.colortype().map_err(refused)?;
    let channels = usize::from(color.num_samples());
    let bits = usize::from(color.bit_depth());
    if channels == 0 {
        return Err(corrupt(path, "the image has no channels"));
    }
    if matches!(bits, 0 | 3 | 5 | 6 | 7) || bits > 16 {
        return Err(unsupported(path, &format!("{bits}-bit samples")));
    }
    let map = if palette {
        let map = decoder.get_tag_u16_vec(Tag::ColorMap).map_err(refused)?;
        if map.len() != 3 << bits {
            return Err(corrupt(path, "the palette does not match the pixels"));
        }
        Some(map)
    } else {
        None
    };
    let extra = decoder
        .find_tag_unsigned_vec::<u16>(Tag::ExtraSamples)
        .map_err(refused)?;
    let has_extra = channels >= 2;
    let premultiplied = has_extra
        && extra
            .as_ref()
            .is_some_and(|kinds| kinds.first() == Some(&1));
    let has_alpha =
        premultiplied || (has_extra && extra.is_some_and(|kinds| kinds.first() == Some(&2)));
    let orientation = decoder
        .find_tag_unsigned::<u16>(Tag::Orientation)
        .ok()
        .flatten()
        .and_then(|value| u8::try_from(value).ok())
        .unwrap_or(1);

    let mut samples = DecodingResult::U8(Vec::new());
    let layout = decoder
        .read_image_to_buffer(&mut samples)
        .map_err(refused)?;
    let samples = Samples {
        channels,
        bits,
        width: width as usize,
        plane: (layout.planes > 1)
            .then_some(layout.plane_stride)
            .flatten()
            .map(usize::from),
        data: match samples {
            DecodingResult::U8(data) => {
                if !matches!(bits, 1 | 2 | 4 | 8) {
                    return Err(unsupported(path, &format!("{bits}-bit packed samples")));
                }
                Data::Bytes(data)
            }
            DecodingResult::U16(data) => Data::Words(data),
            _ => {
                return Err(unsupported(
                    path,
                    "samples that are not 1 to 16 bit integers",
                ));
            }
        },
    };
    if samples.available() < layout.complete_len {
        return Err(corrupt(path, "the image is larger than the decoder allows"));
    }

    let alpha = |[r, g, b]: [u8; 3], a: u8| {
        if premultiplied {
            [b.min(a), g.min(a), r.min(a), a]
        } else {
            premultiplied_bgra(r, g, b, a)
        }
    };
    let mut pixels = pixel_buffer(length)?;
    let mut fill = |pixel: &dyn Fn(usize, usize) -> [u8; 4]| {
        let rows = pixels.chunks_exact_mut(width as usize * 4);
        for (y, row) in rows.enumerate() {
            for (x, out) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *out = pixel(x, y);
            }
        }
    };
    let at = |x, y, channel| samples.eight_bits(x, y, channel);
    let three = |x, y| [at(x, y, 0), at(x, y, 1), at(x, y, 2)];
    match color {
        ColorType::Gray(_) | ColorType::Multiband { .. } => match &map {
            Some(map) => {
                let count = map.len() / 3;
                fill(&|x, y| {
                    let index = usize::from(samples.raw(x, y, 0));
                    let channel = |nth: usize| (map[nth * count + index] >> 8) as u8;
                    [channel(2), channel(1), channel(0), 255]
                });
            }
            None => fill(&|x, y| {
                let opacity = if has_alpha { at(x, y, 1) } else { 255 };
                alpha([at(x, y, 0); 3], opacity)
            }),
        },
        ColorType::RGB(_) => fill(&|x, y| {
            let [r, g, b] = three(x, y);
            [b, g, r, 255]
        }),
        ColorType::RGBA(_) => fill(&|x, y| alpha(three(x, y), at(x, y, 3))),
        ColorType::CMYK(_) => fill(&|x, y| {
            let [r, g, b] = three(x, y).map(|ink| {
                let light = u16::from(255 - ink) * u16::from(255 - at(x, y, 3));
                ((light + 127) / 255) as u8
            });
            [b, g, r, 255]
        }),
        ColorType::YCbCr(8) => fill(&|x, y| {
            let [r, g, b] = rgb_from_ycbcr(three(x, y));
            [b, g, r, 255]
        }),
        other => return Err(unsupported(path, &format!("the pixel layout {other:?}"))),
    }

    Decoded {
        width,
        height,
        pixels,
    }
    .oriented(orientation)
    .map(Some)
}

/// The full-range BT.601 conversion JPEG uses.
fn rgb_from_ycbcr([y, cb, cr]: [u8; 3]) -> [u8; 3] {
    let (y, cb, cr) = (f32::from(y), f32::from(cb) - 128.0, f32::from(cr) - 128.0);
    [
        y + 1.402 * cr,
        y - 0.344_136 * cb - 0.714_136 * cr,
        y + 1.772 * cb,
    ]
    .map(|value| value.round() as u8)
}

enum Data {
    Bytes(Vec<u8>),
    Words(Vec<u16>),
}

/// Decoded samples, as the codec lays them out: rows padded to whole bytes,
/// the channels of a pixel side by side or each in a plane of its own.
struct Samples {
    data: Data,
    channels: usize,
    bits: usize,
    width: usize,
    /// Bytes from one plane to the next, when the channels are apart.
    plane: Option<usize>,
}

impl Samples {
    /// How many bytes the codec delivered.
    fn available(&self) -> usize {
        match &self.data {
            Data::Bytes(data) => data.len(),
            Data::Words(data) => data.len() * 2,
        }
    }

    fn raw(&self, x: usize, y: usize, channel: usize) -> u16 {
        let (start, step, offset) = match self.plane {
            Some(plane) => (plane * channel, 1, 0),
            None => (0, self.channels, channel),
        };
        match &self.data {
            Data::Words(data) => data[start / 2 + (y * self.width + x) * step + offset],
            Data::Bytes(data) => {
                let row = (self.width * step * self.bits).div_ceil(8);
                let bit = (x * step + offset) * self.bits;
                let byte = data[start + y * row + bit / 8];
                let shift = 8 - self.bits - bit % 8;
                u16::from(byte >> shift) & ((1 << self.bits) - 1)
            }
        }
    }

    /// One sample stretched or cut to eight bits.
    fn eight_bits(&self, x: usize, y: usize, channel: usize) -> u8 {
        let value = self.raw(x, y, channel);
        match self.bits {
            8 => value as u8,
            16 => (value >> 8) as u8,
            bits => (u32::from(value) * 255 / ((1_u32 << bits) - 1)).min(255) as u8,
        }
    }
}

/// The file, with one stored value replaced on its way to the codec.
struct Source {
    file: BufReader<File>,
    position: u64,
    patch: Option<(u64, u8)>,
}

impl Source {
    fn new(file: File) -> Self {
        Self {
            file: BufReader::new(file),
            position: 0,
            patch: None,
        }
    }

    /// Find the entry of the first directory that says how to read samples
    /// (262) and turn "palette" (3) into "black is zero" (1). BigTIFF is left
    /// alone, and so is a damaged file: the codec reports on both.
    fn present_palette_as_grey(&mut self, little: bool) -> bool {
        let mut find = || -> io::Result<Option<u64>> {
            let mut head = [0; 8];
            self.rewind()?;
            self.read_exact(&mut head)?;
            let short = |bytes: [u8; 2]| {
                if little {
                    u16::from_le_bytes(bytes)
                } else {
                    u16::from_be_bytes(bytes)
                }
            };
            if short([head[2], head[3]]) != 42 {
                return Ok(None);
            }
            let first = [head[4], head[5], head[6], head[7]];
            let directory = u64::from(if little {
                u32::from_le_bytes(first)
            } else {
                u32::from_be_bytes(first)
            });
            self.seek(SeekFrom::Start(directory))?;
            let mut count = [0; 2];
            self.read_exact(&mut count)?;
            for index in 0..u64::from(short(count)) {
                let mut entry = [0; 12];
                self.read_exact(&mut entry)?;
                if short([entry[0], entry[1]]) == 262 {
                    let palette =
                        short([entry[2], entry[3]]) == 3 && short([entry[8], entry[9]]) == 3;
                    let value = directory + 2 + index * 12 + 8 + u64::from(!little);
                    return Ok(palette.then_some(value));
                }
            }
            Ok(None)
        };
        let found = find().ok().flatten();
        self.patch = found.map(|at| (at, 1));
        found.is_some()
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        if let Some((at, value)) = self.patch
            && let Some(index) = at.checked_sub(self.position)
            && index < count as u64
        {
            buffer[index as usize] = value;
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.position = self.file.seek(to)?;
        Ok(self.position)
    }
}

/// A valid TIFF this build cannot show is not a damaged one (§24: 3, not 6).
fn unsupported(path: &Path, what: &str) -> TossError {
    TossError::not_implemented(format!("{}: TIFF with {what}", path.display()))
}

fn refused(path: &Path, err: TiffError) -> TossError {
    match err {
        TiffError::UnsupportedError(what) => {
            TossError::not_implemented(format!("{}: {what}", path.display()))
        }
        TiffError::LimitsExceeded => TossError::other(format!(
            "{}: image exceeds the native viewer limit (32768 pixels per side, 64 Mi pixels, 256 MiB decoded)",
            path.display()
        )),
        TiffError::IoError(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
            corrupt(path, &err.to_string())
        }
        TiffError::IoError(err) => TossError::from_io(path, err),
        other => corrupt(path, &other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::Path;

    use tiff::TiffError;

    use super::{decode, refused};
    use crate::core::error::TossError;
    use crate::platform::raster::samples::synthetic_grey_tiff;

    #[test]
    fn odd_sub_byte_bit_depths_are_refused_as_unsupported_without_panicking() {
        let root = tempfile::tempdir().unwrap();
        for bits in [3_u16, 5, 6, 7] {
            let path = root.path().join(format!("grey-{bits}.tif"));
            std::fs::write(&path, synthetic_grey_tiff(bits, 1, None)).unwrap();
            let err = decode(&path).unwrap_err();
            assert!(
                matches!(err, TossError::NotImplemented(_)),
                "bits={bits}: expected NotImplemented, got {err:?}"
            );
        }
    }

    #[test]
    fn refused_maps_limits_and_io_errors_without_reporting_corruption() {
        let path = Path::new("sample.tif");
        let limits = refused(path, TiffError::LimitsExceeded);
        assert!(matches!(limits, TossError::Other(_)), "{limits:?}");
        assert!(
            limits.to_string().contains("native viewer limit"),
            "{limits}"
        );

        let denied = refused(
            path,
            TiffError::IoError(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
        );
        assert!(
            matches!(denied, TossError::PermissionDenied(_)),
            "{denied:?}"
        );

        let disk = refused(path, TiffError::IoError(io::Error::other("read error")));
        assert!(matches!(disk, TossError::Io(_)), "{disk:?}");

        let truncated = refused(
            path,
            TiffError::IoError(io::Error::new(io::ErrorKind::UnexpectedEof, "eof")),
        );
        assert!(
            matches!(truncated, TossError::CorruptInput { .. }),
            "{truncated:?}"
        );
    }
}
