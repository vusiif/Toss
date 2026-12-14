//! JPEG EXIF orientation on a checked, packed BGRA buffer.

use super::{Decoded, TossError, pixel_buffer};

impl Decoded {
    /// Missing or unknown orientation tags leave the stored pixels untouched.
    pub(crate) fn oriented(mut self, orientation: u8) -> Result<Self, TossError> {
        let pixels = self.pixels.as_chunks_mut::<4>().0;
        let width = self.width as usize;
        match orientation {
            2 => pixels.chunks_exact_mut(width).for_each(<[_]>::reverse),
            3 => pixels.reverse(),
            4 => {
                pixels.reverse();
                pixels.chunks_exact_mut(width).for_each(<[_]>::reverse);
            }
            5..=8 => {
                // The four axis-swapping transformations permute a rectangular
                // image in cycles. Keep one pixel in flight and one visited bit
                // per pixel (at most 8 MiB under the shared pixel budget).
                let height = self.height as usize;
                let mut seen = pixel_buffer(pixels.len().div_ceil(8))?;
                for start in 0..pixels.len() {
                    if seen[start / 8] & (1 << (start % 8)) != 0 {
                        continue;
                    }
                    let mut pixel = pixels[start];
                    let mut source = start;
                    loop {
                        seen[source / 8] |= 1 << (source % 8);
                        let (x, y) = (source % width, source / width);
                        let row = if orientation >= 7 { width - 1 - x } else { x };
                        let col = if matches!(orientation, 6 | 7) {
                            height - 1 - y
                        } else {
                            y
                        };
                        let target = row * height + col;
                        std::mem::swap(&mut pixel, &mut pixels[target]);
                        if target == start {
                            break;
                        }
                        source = target;
                    }
                }
                std::mem::swap(&mut self.width, &mut self.height);
            }
            _ => {}
        }
        Ok(self)
    }
}

#[test]
fn all_exif_orientations_preserve_whole_pixels_and_the_original_allocation() {
    let image = Decoded {
        width: 3,
        height: 2,
        pixels: (1..=6).flat_map(|p| [p, p + 10, p + 20, 255]).collect(),
    };
    for (orientation, expected) in [
        (1, [1, 2, 3, 4, 5, 6]),
        (2, [3, 2, 1, 6, 5, 4]),
        (3, [6, 5, 4, 3, 2, 1]),
        (4, [4, 5, 6, 1, 2, 3]),
        (5, [1, 4, 2, 5, 3, 6]),
        (6, [4, 1, 5, 2, 6, 3]),
        (7, [6, 3, 5, 2, 4, 1]),
        (8, [3, 6, 2, 5, 1, 4]),
    ] {
        let input = image.clone();
        let buffer = input.pixels.as_ptr();
        let result = input.oriented(orientation).unwrap();
        assert_eq!(buffer, result.pixels.as_ptr());
        let dimensions = if orientation < 5 { (3, 2) } else { (2, 3) };
        assert_eq!((result.width, result.height), dimensions);
        assert_eq!(
            result.pixels.as_chunks::<4>().0,
            expected.map(|p| [p, p + 10, p + 20, 255]),
            "orientation {orientation}"
        );
    }
}

/// Exercise the platform's real metadata path against the same JPEG payload.
#[cfg(test)]
pub(crate) fn check_jpeg_orientation(decode: super::DecodeFn) {
    use std::fs;

    let dir = std::env::temp_dir().join(format!("toss-jpeg-orientation-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("photo.jpg");
    let _cleanup = std::mem::DropGuard::new((), |()| {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    });

    // Crop the fixture to 8x5 through SOF0. Its single JPEG block is unchanged.
    let mut jpeg = include_bytes!("../../../tests/corpus/image/block.jpg").to_vec();
    let sof = jpeg.windows(2).position(|b| b == [0xff, 0xc0]).unwrap();
    jpeg[sof + 6] = 5;
    fs::write(&path, &jpeg).unwrap();
    let original = decode(&path).unwrap();
    assert_eq!((original.width, original.height), (8, 5));

    for orientation in 0..=9 {
        // APP1 containing a little-endian TIFF IFD with one SHORT tag (274).
        let mut tagged = jpeg[..2].to_vec();
        tagged.extend_from_slice(b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0");
        tagged.extend_from_slice(b"\x01\0\x12\x01\x03\0\x01\0\0\0");
        tagged.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
        tagged.extend_from_slice(&jpeg[2..]);
        fs::write(&path, tagged).unwrap();
        let expected = original.clone().oriented(orientation).unwrap();
        assert_eq!(
            decode(&path).unwrap(),
            expected,
            "orientation {orientation}"
        );
    }
}
