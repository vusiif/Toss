//! What every image backend shares: the decoded-pixel contract, the decode
//! budget, the console text beside the window, and the sources a window can
//! browse (a folder of images, or the pages of a PDF).
//!
//! None of this knows how a platform decodes or draws. The Windows backend
//! (WIC + GDI) and the portable backend (bundled codecs + winit/softbuffer)
//! both hand their pixels over in this one shape and obey these limits, so
//! the two cannot drift apart on what Toss accepts or what it says.

use std::fmt::{self, Display, Write as _};
use std::path::{Path, PathBuf};

use crate::core::error::TossError;
use crate::core::{info, log};
use crate::platform::console::status::StatusLine;
use crate::platform::image::nav;

pub(crate) mod ico;
mod orientation;
#[cfg(test)]
pub(crate) mod samples;
pub(crate) mod webp;
#[cfg(test)]
pub(crate) use orientation::check_jpeg_orientation;

/// An image in memory: 32 bits per pixel, top-down, no row padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// `width * height * 4` bytes, ordered B, G, R, A, alpha premultiplied.
    pub(crate) pixels: Vec<u8>,
}

/// The longest side any viewer accepts.
pub(crate) const MAX_DIMENSION: u32 = 32_768;
/// The most pixels any viewer accepts.
pub(crate) const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// The largest decoded buffer any viewer allocates.
pub(crate) const MAX_PIXEL_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum pages browsed in a multi-page TIFF file.
pub(crate) const MAX_TIFF_PAGES: usize = 1024;

/// Check `width × height` against the budget before anything is allocated,
/// and answer with the row stride and the buffer length.
pub(crate) fn pixel_layout(
    path: &Path,
    width: u32,
    height: u32,
) -> Result<(u32, usize), TossError> {
    if width == 0 || height == 0 {
        return Err(corrupt(path, "the image reports no pixels"));
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_DIMENSION || height > MAX_DIMENSION || pixels > MAX_PIXELS {
        return Err(TossError::other(format!(
            "{}: image exceeds the native viewer limit (32768 pixels per side, 64 Mi pixels, 256 MiB decoded)",
            path.display()
        )));
    }
    let bytes = pixels * 4;
    if bytes > MAX_PIXEL_BYTES {
        return Err(TossError::other("image exceeds the decoded byte limit"));
    }
    Ok((width * 4, bytes as usize))
}

/// A zeroed buffer of `length` bytes, or an error instead of an abort when
/// the memory is not there.
pub(crate) fn pixel_buffer(length: usize) -> Result<Vec<u8>, TossError> {
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(length)
        .map_err(|_| TossError::other("not enough memory for the decoded image"))?;
    pixels.resize(length, 0);
    Ok(pixels)
}

/// Work backwards when expanding pixels and forwards when compressing them,
/// so that a write never reaches an unread pixel. The buffer holds the
/// larger of the packed source and BGRA destination.
pub(crate) fn convert<const N: usize>(buffer: &mut [u8], map: impl Fn(&[u8; N]) -> [u8; 4]) {
    let indices = 0..buffer.len() / N.max(4);
    let convert_at = |i: usize| {
        let pixel = map(buffer[i * N..].first_chunk::<N>().unwrap());
        buffer[i * 4..][..4].copy_from_slice(&pixel);
    };
    if N < 4 {
        indices.rev().for_each(convert_at);
    } else {
        indices.for_each(convert_at);
    }
}

pub(crate) fn premultiplied_bgra(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
    let premultiply = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    [premultiply(b), premultiply(g), premultiply(r), a]
}

/// The contents of `path` will not decode (§24: exit 6), in the words the
/// reason was found in.
pub(crate) fn corrupt(path: &Path, context: &str) -> TossError {
    TossError::CorruptInput {
        path: path.to_path_buf(),
        context: context.to_owned(),
    }
}

/// What the console says about the picture the viewer is about to show.
///
/// Only facts Toss already holds: the name from the path, the format from
/// the extension that got the file classified as an image in the first
/// place (§6.2), the dimensions the decoder just reported, and the size from
/// metadata. The dimensions include any JPEG orientation correction applied
/// by the decoder. Printing this summary requires no additional file access.
///
/// The controls list is the implemented ones. `Toss_AGENTS.md` §10 forbids
/// advertising what is not built, and that applies to a console the user
/// reads exactly as it applies to a README: a key printed here is a promise.
pub(crate) fn summary(path: &Path, image: &Decoded, bytes: Option<u64>) -> String {
    summary_with(path, image, bytes, WINDOW_CONTROLS)
}

/// The keys every viewer *window* answers to.
pub(crate) const WINDOW_CONTROLS: &[(&str, &str)] = &[
    ("Wheel", "Zoom around cursor"),
    ("+ / -", "Zoom in / out"),
    ("Left drag", "Pan"),
    ("Left/Right", "Previous / next image"),
    ("F", "Restore automatic fit"),
    ("1", "Actual size (100%)"),
    ("Esc", "Close"),
];

/// [`summary`] for a viewer that answers to a different set of keys.
pub(crate) fn summary_with(
    path: &Path,
    image: &Decoded,
    bytes: Option<u64>,
    controls: &[(&str, &str)],
) -> String {
    let mut text = String::from("Toss — Image Viewer\n\n");
    write_field(&mut text, "File", picture_name(path));
    write_field(&mut text, "Format", format_name(path));
    write_field(&mut text, "Dimensions", dimensions(image));
    write_field(&mut text, "Size", image_size(bytes));

    write_controls(&mut text, controls);
    text
}

fn write_controls(text: &mut String, controls: &[(&str, &str)]) {
    text.push_str("\nControls\n");
    for (key, action) in controls {
        writeln!(text, "  {key:<12}{action}").expect("formatting controls into a String");
    }
}

/// The current picture's name, format, dimensions, and size on one line.
fn picture_status(path: &Path, image: &Decoded, bytes: Option<u64>) -> String {
    format!(
        "→ {} ({}, {}, {})",
        picture_name(path),
        format_name(path),
        dimensions(image),
        image_size(bytes)
    )
}

/// The PDF viewer's console header: the keys a window answers to, or the
/// smaller set the terminal fallback does (`window == false`).
#[cfg(feature = "pdf")]
pub(crate) fn pdf_summary(path: &Path, pages: usize, window: bool) -> String {
    let controls = if window {
        "←/→ or PgUp/PgDn: page | wheel or +/-: zoom | drag: pan | F: auto-fit | 1: 144 dpi | Esc: close"
    } else {
        "←/→ or PgUp/PgDn: page | Esc or q: close"
    };
    format!("{} — PDF, {pages} pages\n{controls}", path.display())
}

/// The multi-page TIFF viewer's console header.
pub(crate) fn tiff_summary(path: &Path, pages: usize, window: bool) -> String {
    let controls = if window {
        "←/→ or PgUp/PgDn: page | wheel or +/-: zoom | drag: pan | F: auto-fit | 1: 100% | Esc: close"
    } else {
        "←/→ or PgUp/PgDn: page | Esc or q: close"
    };
    format!("{} — TIFF, {pages} pages\n{controls}", path.display())
}

fn write_field(text: &mut String, label: &str, value: impl Display) {
    writeln!(text, "{label:<12}{value}").expect("formatting image summary into a String");
}

fn picture_name(path: &Path) -> std::path::Display<'_> {
    path.file_name().map_or(path, Path::new).display()
}

fn dimensions(image: &Decoded) -> impl Display {
    fmt::from_fn(|f| write!(f, "{} × {}", image.width, image.height))
}

fn image_size(bytes: Option<u64>) -> impl Display {
    fmt::from_fn(move |f| match bytes {
        Some(bytes) => info::human_size(bytes).fmt(f),
        None => f.write_str("unknown"),
    })
}

/// The display name for the extension that identified this file as an image.
///
/// This is §6.2 made visible rather than a second detector: `detection`
/// already decided the file *is* an image from this extension, so naming the
/// format from it is reporting a decision, not repeating one.
pub(crate) fn format_name(path: &Path) -> &'static str {
    match path.extension() {
        Some(ext) if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") => "JPEG",
        Some(ext) if ext.eq_ignore_ascii_case("png") => "PNG",
        Some(ext) if ext.eq_ignore_ascii_case("bmp") => "BMP",
        Some(ext) if ext.eq_ignore_ascii_case("gif") => "GIF",
        Some(ext) if ext.eq_ignore_ascii_case("webp") => "WebP",
        Some(ext) if ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff") => "TIFF",
        Some(ext) if ext.eq_ignore_ascii_case("ico") => "ICO",
        _ => "(none)",
    }
}

/// How a backend decodes one page of a multi-page TIFF.
pub(crate) type DecodePageFn = fn(&Path, usize) -> Result<Decoded, TossError>;

/// What a viewer window is walking through. PDF and multi-page TIFF navigation
/// are bounded and never silently skip a failed page; image-directory browsing
/// keeps its rule of skipping pictures that will not open.
pub(crate) enum Source {
    Images(Vec<PathBuf>),
    Tiff {
        path: PathBuf,
        pages: usize,
        decode_page: DecodePageFn,
    },
    #[cfg(feature = "pdf")]
    Pdf(crate::backend::pdf::Document),
}

/// How a backend turns a path into pixels; the source decides *which* path.
pub(crate) type DecodeFn = fn(&Path) -> Result<Decoded, TossError>;

impl Source {
    /// The window title for entry `index`.
    pub(crate) fn title(&self, index: usize) -> String {
        match self {
            Self::Images(images) => images
                .get(index)
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Toss".into()),
            Self::Tiff { path, pages, .. } => format!(
                "{} — Page {} / {} — Toss",
                path.file_name().unwrap_or_default().to_string_lossy(),
                index + 1,
                pages
            ),
            #[cfg(feature = "pdf")]
            Self::Pdf(document) => format!(
                "{} — Page {} / {} — Toss",
                document
                    .path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                index + 1,
                document.len()
            ),
        }
    }

    /// The entry beside `index` in `forward`'s direction, decoded.
    pub(crate) fn adjacent(
        &self,
        index: usize,
        forward: bool,
        decode: DecodeFn,
    ) -> Result<Option<(usize, Decoded)>, TossError> {
        match self {
            Self::Images(images) => {
                for candidate in nav::attempts(index, images.len(), forward) {
                    if let Ok(image) = decode(&images[candidate]) {
                        return Ok(Some((candidate, image)));
                    }
                }
                Ok(None)
            }
            Self::Tiff {
                path,
                pages,
                decode_page,
            } => {
                let _ = decode;
                let candidate = if forward {
                    index.checked_add(1)
                } else {
                    index.checked_sub(1)
                };
                let Some(candidate) = candidate.filter(|&index| index < *pages) else {
                    return Ok(None);
                };
                let image = decode_page(path, candidate)?;
                Ok(Some((candidate, image)))
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(document) => {
                let _ = decode;
                let candidate = if forward {
                    index.checked_add(1)
                } else {
                    index.checked_sub(1)
                };
                let Some(candidate) = candidate.filter(|&index| index < document.len()) else {
                    return Ok(None);
                };
                let image = document.render(candidate)?;
                Ok(Some((
                    candidate,
                    Decoded {
                        width: image.width,
                        height: image.height,
                        pixels: image.pixels,
                    },
                )))
            }
        }
    }

    fn current_status(&self, index: usize, image: &Decoded) -> String {
        match self {
            Self::Images(images) => {
                let path = &images[index];
                let bytes = std::fs::metadata(path).ok().map(|meta| meta.len());
                picture_status(path, image, bytes)
            }
            Self::Tiff { pages, .. } => {
                format!("→ Page {} / {} ({})", index + 1, pages, dimensions(image))
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(document) => format!("→ Page {} / {}", index + 1, document.len()),
        }
    }

    /// Pages open at their own aspect; photos open at the half-screen cap.
    pub(crate) fn preserve_initial_aspect(&self) -> bool {
        !matches!(self, Self::Images(_))
    }
}

/// Console output for one native viewer window. Redirected stdout stays a
/// plain-text transcript, while a terminal gets a replaceable current row.
pub(crate) struct ViewerConsole(Option<StatusLine>);

impl ViewerConsole {
    pub(crate) fn open(source: &Source, index: usize, image: &Decoded) -> Self {
        let mut line = StatusLine::open();
        let header = match source {
            Source::Images(_) if line.is_some() => {
                let mut text = String::from("Toss — Image Viewer\n");
                write_controls(&mut text, WINDOW_CONTROLS);
                text
            }
            Source::Images(images) => {
                let path = &images[index];
                let bytes = std::fs::metadata(path).ok().map(|meta| meta.len());
                summary(path, image, bytes)
            }
            Source::Tiff { path, pages, .. } => tiff_summary(path, *pages, true),
            #[cfg(feature = "pdf")]
            Source::Pdf(document) => pdf_summary(document.path(), document.len(), true),
        };
        log::out(&header);
        if let Some(line) = &mut line {
            line.show(&source.current_status(index, image));
        }
        Self(line)
    }

    pub(crate) fn update(&mut self, source: &Source, index: usize, image: &Decoded) {
        let text = source.current_status(index, image);
        if let Some(line) = &mut self.0 {
            line.show(&text);
        } else {
            log::out(&text);
        }
    }

    pub(crate) fn navigation_error(
        &mut self,
        err: &TossError,
        source: &Source,
        index: usize,
        image: &Decoded,
    ) {
        if let Some(line) = &mut self.0 {
            line.clear();
        }
        log::error(format_args!("could not open the adjacent page: {err}"));
        if let Some(line) = &mut self.0 {
            line.show(&source.current_status(index, image));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Decoded, format_name, picture_status, pixel_buffer, pixel_layout, summary};

    /// A picture as the decoder would hand it over, sized but not filled:
    /// `summary` reads the dimensions and never the pixels.
    fn picture(width: u32, height: u32) -> Decoded {
        Decoded {
            width,
            height,
            pixels: Vec::new(),
        }
    }

    #[test]
    fn pixel_budget_rejects_before_allocation_and_preserves_common_sizes() {
        let path = Path::new("budget.png");
        for (width, height) in [(3840, 2160), (8000, 6000), (8192, 8192), (32768, 1)] {
            assert_eq!(
                pixel_layout(path, width, height).unwrap(),
                (width * 4, width as usize * height as usize * 4)
            );
        }
        for (width, height) in [
            (0, 1),
            (1, 0),
            (32769, 1),
            (8192, 8193),
            (u32::MAX, u32::MAX),
        ] {
            assert!(pixel_layout(path, width, height).is_err());
        }
        assert!(
            pixel_buffer(usize::MAX).is_err(),
            "capacity overflow must be recoverable"
        );
        assert_eq!(pixel_buffer(4).unwrap(), [0; 4]);
    }

    #[test]
    fn the_summary_reports_what_toss_already_holds_and_nothing_more() {
        let text = summary(Path::new("photos/panel.png"), &picture(320, 200), Some(747));

        assert!(text.contains("Toss — Image Viewer"), "{text}");
        assert!(text.contains("panel.png"), "{text}");
        assert!(text.contains("PNG"), "{text}");
        assert!(text.contains("320 × 200"), "{text}");
        assert!(text.contains("747 bytes"), "{text}");
    }

    #[test]
    fn the_controls_promise_only_keys_that_work() {
        let text = summary(Path::new("photo.png"), &picture(1, 1), None);
        let controls_start = text.find("Controls").expect("has controls section");
        let controls = &text[controls_start..];

        for key in ["Wheel", "+ / -", "Left drag", "Left/Right", "F", "1", "Esc"] {
            let key_pattern = format!("  {key}");
            let at = controls
                .find(&key_pattern)
                .unwrap_or_else(|| panic!("{key_pattern:?} is not printed in controls"));
            let after = &controls[at + key_pattern.len()..];
            assert!(
                after.starts_with("  "),
                "{key:?} is not padded before its action: {after:?}"
            );
        }
    }

    #[test]
    fn a_step_announces_the_picture_it_landed_on() {
        let line = picture_status(Path::new("photos/odd.bmp"), &picture(9, 4), Some(166));

        assert_eq!(line, "→ odd.bmp (BMP, 9 × 4, 166 bytes)");
    }

    #[test]
    fn a_format_is_named_from_the_extension_that_got_it_here() {
        assert_eq!(format_name(Path::new("photo.png")), "PNG");
        assert_eq!(format_name(Path::new("PHOTO.PNG")), "PNG");
        assert_eq!(format_name(Path::new("scan.jpeg")), "JPEG");
        assert_eq!(format_name(Path::new("scan.jpg")), "JPEG");
        assert_eq!(format_name(Path::new("screenshot")), "(none)");
        assert_eq!(format_name(Path::new("mystery.xyz")), "(none)");
    }
}
