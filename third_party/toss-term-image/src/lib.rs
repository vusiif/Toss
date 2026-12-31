//! Minimal terminal image widget for Toss, derived from `ratatui-image` 12.0.0.
//!
//! Supports Halfblocks, Kitty unicode placeholders, iTerm2 inline images, and
//! Sixel graphics, with tmux passthrough and proportional fit resizing.

use std::cmp::{max, min};

use image::{DynamicImage, GenericImageView, ImageBuffer, Rgba, imageops, imageops::FilterType};
use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
    widgets::StatefulWidget,
};

mod base64;
pub mod picker;
pub mod protocol;

use protocol::StatefulProtocol;

/// Upper bound on encoded pixel count (16 Mi pixels = 64 MiB RGBA) to prevent
/// unbounded allocations on pathological areas, images, or cell dimensions.
pub(crate) const MAX_ENCODE_PIXELS: u64 = 16 * 1024 * 1024;

/// Maximum single pixel dimension for resized output.
const MAX_ENCODE_DIM: u32 = u16::MAX as u32;

const DEFAULT_BACKGROUND: Rgba<u8> = Rgba([0, 0, 0, 0]);

/// The terminal's cell size in pixels `(width, height)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FontSize {
    pub width: u16,
    pub height: u16,
}

impl FontSize {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }
}

impl From<(u16, u16)> for FontSize {
    fn from((width, height): (u16, u16)) -> Self {
        Self::new(width, height)
    }
}

/// Resizable image widget backed by a [`StatefulProtocol`].
#[derive(Default, Clone, Copy, Debug)]
pub struct StatefulImage;

impl StatefulImage {
    pub const fn new() -> Self {
        Self
    }
}

impl StatefulWidget for StatefulImage {
    type State = StatefulProtocol;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        state.resize_encode_render(area, buf);
    }
}

/// Computes the cell dimensions that proportionally fit `image` inside
/// `available` cells at `font_size` without upscaling past the source image.
pub(crate) fn fit_size(image: &DynamicImage, font_size: FontSize, available: Size) -> Size {
    let img_w = image.width();
    let img_h = image.height();
    let fw = u32::from(font_size.width);
    let fh = u32::from(font_size.height);

    if img_w == 0
        || img_h == 0
        || fw == 0
        || fh == 0
        || available.width == 0
        || available.height == 0
    {
        return Size::new(0, 0);
    }
    if u64::from(fw) * u64::from(fh) > MAX_ENCODE_PIXELS {
        return Size::new(0, 0);
    }

    let avail_w = u64::from(available.width) * u64::from(fw);
    let avail_h = u64::from(available.height) * u64::from(fh);
    let target_w = min(avail_w, u64::from(img_w)).min(u64::from(MAX_ENCODE_DIM)) as u32;
    let target_h = min(avail_h, u64::from(img_h)).min(u64::from(MAX_ENCODE_DIM)) as u32;

    let (mut pw, mut ph) = fit_area_proportionally(img_w, img_h, target_w, target_h);

    let mut cols = round_cells(pw, fw).min(available.width);
    let mut rows = round_cells(ph, fh).min(available.height);

    let px = u64::from(cols) * u64::from(fw) * u64::from(rows) * u64::from(fh);
    if px > MAX_ENCODE_PIXELS {
        let scale = (MAX_ENCODE_PIXELS as f64 / px as f64).sqrt();
        pw = max((f64::from(pw) * scale).floor() as u32, 1);
        ph = max((f64::from(ph) * scale).floor() as u32, 1);
        cols = round_cells(pw, fw).min(available.width);
        rows = round_cells(ph, fh).min(available.height);
        while cols > 1
            && rows > 1
            && u64::from(cols) * u64::from(fw) * u64::from(rows) * u64::from(fh) > MAX_ENCODE_PIXELS
        {
            if u64::from(cols) * u64::from(fw) >= u64::from(rows) * u64::from(fh) {
                cols -= 1;
            } else {
                rows -= 1;
            }
        }
        while cols > 1
            && u64::from(cols) * u64::from(fw) * u64::from(rows) * u64::from(fh) > MAX_ENCODE_PIXELS
        {
            cols -= 1;
        }
        while rows > 1
            && u64::from(cols) * u64::from(fw) * u64::from(rows) * u64::from(fh) > MAX_ENCODE_PIXELS
        {
            rows -= 1;
        }
    }

    Size::new(cols, rows)
}

/// Resizes `image` to fit `size` cells at `font_size`, padding any remaining
/// margin with transparent pixels.
pub(crate) fn resize_fit(
    image: &DynamicImage,
    font_size: FontSize,
    size: Size,
) -> Option<DynamicImage> {
    if image.width() == 0
        || image.height() == 0
        || font_size.width == 0
        || font_size.height == 0
        || size.width == 0
        || size.height == 0
    {
        return None;
    }

    let width = u32::from(size.width).checked_mul(u32::from(font_size.width))?;
    let height = u32::from(size.height).checked_mul(u32::from(font_size.height))?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_ENCODE_PIXELS {
        return None;
    }

    let mut resized = if width >= image.width() && height >= image.height() {
        // At most the rounding up to whole cells: keep the pixels sharp.
        image.resize(width, height, FilterType::Nearest)
    } else {
        shrink(image, width, height)
    };
    if resized.width() != width || resized.height() != height {
        let mut bg: DynamicImage =
            ImageBuffer::from_pixel(width, height, DEFAULT_BACKGROUND).into();
        imageops::overlay(&mut bg, &resized, 0, 0);
        resized = bg;
    }
    Some(resized)
}

/// Resizes `image` once directly to half-block resolution (`cols x rows*2`)
/// while preserving the aspect ratio and margin padding implied by `font_size`.
pub(crate) fn resize_halfblocks(
    image: &DynamicImage,
    font_size: FontSize,
    size: Size,
) -> Option<DynamicImage> {
    if image.width() == 0
        || image.height() == 0
        || font_size.width == 0
        || font_size.height == 0
        || size.width == 0
        || size.height == 0
    {
        return None;
    }

    let pixel_w = u32::from(size.width).checked_mul(u32::from(font_size.width))?;
    let pixel_h = u32::from(size.height).checked_mul(u32::from(font_size.height))?;
    let hb_w = u32::from(size.width);
    let hb_h = u32::from(size.height).checked_mul(2)?;
    if pixel_w == 0 || pixel_h == 0 || u64::from(pixel_w) * u64::from(pixel_h) > MAX_ENCODE_PIXELS {
        return None;
    }

    let (fit_w, fit_h) = fit_area_proportionally(image.width(), image.height(), pixel_w, pixel_h);
    let inner_w = ((u64::from(fit_w) * u64::from(hb_w) + u64::from(pixel_w) / 2)
        / u64::from(pixel_w))
    .clamp(1, u64::from(hb_w)) as u32;
    let inner_h = ((u64::from(fit_h) * u64::from(hb_h) + u64::from(pixel_h) / 2)
        / u64::from(pixel_h))
    .clamp(1, u64::from(hb_h)) as u32;

    let mut resized = if inner_w == image.width() && inner_h == image.height() {
        image.clone()
    } else if inner_w >= image.width() && inner_h >= image.height() {
        image.resize_exact(inner_w, inner_h, FilterType::Nearest)
    } else {
        shrink_exact(image, inner_w, inner_h)
    };
    if resized.width() != hb_w || resized.height() != hb_h {
        let mut bg: DynamicImage = ImageBuffer::from_pixel(hb_w, hb_h, DEFAULT_BACKGROUND).into();
        imageops::overlay(&mut bg, &resized, 0, 0);
        resized = bg;
    }
    Some(resized)
}

fn has_translucent_pixel(image: &DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    match image {
        DynamicImage::ImageRgba8(img) => {
            img.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] != 255)
        }
        DynamicImage::ImageLumaA8(img) => {
            img.as_raw().as_chunks::<2>().0.iter().any(|p| p[1] != 255)
        }
        DynamicImage::ImageRgba16(img) => img
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] != u16::MAX),
        DynamicImage::ImageLumaA16(img) => img
            .as_raw()
            .as_chunks::<2>()
            .0
            .iter()
            .any(|p| p[1] != u16::MAX),
        DynamicImage::ImageRgba32F(img) => {
            img.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] < 1.0)
        }
        _ => image.pixels().any(|(_, _, pixel)| pixel[3] != 255),
    }
}

/// Scales down by averaging, so thin lines and small text fade rather than
/// drop out. Colours count by their opacity, or whatever hides in transparent
/// pixels would show up along the edges.
fn shrink(image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    shrink_with(image, |img| img.resize(width, height, FilterType::Triangle))
}

fn shrink_exact(image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    shrink_with(image, |img| {
        img.resize_exact(width, height, FilterType::Triangle)
    })
}

fn shrink_with(
    image: &DynamicImage,
    scale: impl Fn(&DynamicImage) -> DynamicImage,
) -> DynamicImage {
    if !has_translucent_pixel(image) {
        return scale(image);
    }
    let mut premultiplied = image.to_rgba8();
    for Rgba([r, g, b, a]) in premultiplied.pixels_mut() {
        for channel in [r, g, b] {
            *channel = ((u32::from(*channel) * u32::from(*a) + 127) / 255) as u8;
        }
    }
    let mut resized = scale(&DynamicImage::from(premultiplied)).into_rgba8();
    for Rgba([r, g, b, a]) in resized.pixels_mut() {
        let alpha = u32::from(*a).max(1);
        for channel in [r, g, b] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    resized.into()
}

fn round_cells(pixels: u32, cell: u32) -> u16 {
    pixels.div_ceil(cell).min(u32::from(u16::MAX)) as u16
}

fn fit_area_proportionally(width: u32, height: u32, nwidth: u32, nheight: u32) -> (u32, u32) {
    let wratio = f64::from(nwidth) / f64::from(width);
    let hratio = f64::from(nheight) / f64::from(height);
    let ratio = f64::min(wratio, hratio);

    let nw = max((f64::from(width) * ratio).round() as u64, 1);
    let nh = max((f64::from(height) * ratio).round() as u64, 1);

    let cap = u64::from(MAX_ENCODE_DIM);
    if nw > cap {
        let ratio = cap as f64 / f64::from(width);
        (
            MAX_ENCODE_DIM,
            max((f64::from(height) * ratio).round() as u32, 1),
        )
    } else if nh > cap {
        let ratio = cap as f64 / f64::from(height);
        (
            max((f64::from(width) * ratio).round() as u32, 1),
            MAX_ENCODE_DIM,
        )
    } else {
        (nw as u32, nh as u32)
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};
    use ratatui::buffer::Buffer;

    use crate::picker::{Picker, ProtocolType};

    use super::*;

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> DynamicImage {
        ImageBuffer::from_pixel(w, h, Rgba(rgba)).into()
    }

    #[test]
    fn fit_size_preserves_aspect_and_does_not_upscale() {
        let fs = FontSize::new(10, 10);
        assert_eq!(
            fit_size(&solid(100, 100, [255, 0, 0, 255]), fs, Size::new(10, 10)),
            Size::new(10, 10)
        );
        assert_eq!(
            fit_size(&solid(100, 100, [255, 0, 0, 255]), fs, Size::new(8, 10)),
            Size::new(8, 8)
        );
        assert_eq!(
            fit_size(&solid(100, 50, [255, 0, 0, 255]), fs, Size::new(4, 4)),
            Size::new(4, 2)
        );
        assert_eq!(
            fit_size(&solid(50, 100, [255, 0, 0, 255]), fs, Size::new(4, 4)),
            Size::new(2, 4)
        );
        assert_eq!(
            fit_size(&solid(100, 100, [255, 0, 0, 255]), fs, Size::new(15, 15)),
            Size::new(10, 10)
        );
    }

    #[test]
    fn shrinking_keeps_every_thin_line() {
        // One black column in eight. Taking every other pixel would miss them all.
        let lines = ImageBuffer::from_fn(160, 20, |x, _| {
            Rgba(if x % 8 == 0 {
                [0u8, 0, 0, 255]
            } else {
                [255; 4]
            })
        });
        let small = resize_fit(&lines.into(), FontSize::new(10, 10), Size::new(8, 1))
            .unwrap()
            .to_rgba8();
        assert_eq!(small.dimensions(), (80, 10));
        for line in 0..20 {
            let darkest = (0..4).map(|x| small.get_pixel(line * 4 + x, 5)[0]).min();
            assert!(darkest < Some(200), "line {line}: {darkest:?}");
        }
    }

    #[test]
    fn shrinking_does_not_bleed_colour_out_of_transparent_pixels() {
        let half = ImageBuffer::from_fn(90, 30, |x, _| {
            Rgba(if x < 44 { [220u8, 40, 40, 255] } else { [0; 4] })
        });
        let small = resize_fit(&half.into(), FontSize::new(10, 10), Size::new(3, 1))
            .unwrap()
            .to_rgba8();
        let edges = small.pixels().filter(|p| (32..255).contains(&p[3]));
        assert!(edges.clone().count() > 0);
        for &Rgba([r, g, b, _]) in edges {
            assert!(r.abs_diff(220) < 6 && g.abs_diff(40) < 6 && b.abs_diff(40) < 6);
        }
    }

    #[test]
    fn a_picture_that_fits_is_not_resampled() {
        let image = ImageBuffer::from_fn(20, 10, |x, y| {
            Rgba([(x * 12) as u8, (y * 25) as u8, 7, 255])
        });
        let same = resize_fit(
            &image.clone().into(),
            FontSize::new(10, 10),
            Size::new(2, 1),
        );
        assert_eq!(same.unwrap().to_rgba8(), image);
    }

    #[test]
    fn edge_cases_never_panic_or_allocate_unboundedly() {
        let protocols = [
            ProtocolType::Halfblocks,
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
            ProtocolType::Sixel,
        ];
        let images = [
            DynamicImage::new_rgba8(0, 0),
            DynamicImage::new_rgba8(0, 10),
            solid(1, 1, [12, 34, 56, 255]),
            solid(1, 1, [0, 0, 0, 0]),
            solid(4096, 1, [200, 100, 50, 255]),
            solid(1, 4096, [50, 100, 200, 255]),
            solid(17, 13, [80, 160, 240, 128]),
        ];
        let font_sizes = [
            FontSize::new(0, 0),
            FontSize::new(0, 16),
            FontSize::new(8, 0),
            FontSize::new(1, 1),
            FontSize::new(8, 16),
            FontSize::new(u16::MAX, u16::MAX),
        ];
        let areas = [
            Rect::new(0, 0, 0, 0),
            Rect::new(0, 0, 1, 1),
            Rect::new(0, 0, 20, 10),
            Rect::new(0, 0, 320, 5),
        ];

        for &proto in &protocols {
            for &fs in &font_sizes {
                let mut picker = Picker::from_fontsize(fs);
                picker.set_protocol_type(proto);
                for img in &images {
                    let mut state = picker.new_resize_protocol(img.clone());
                    for &area in &areas {
                        let mut buf = Buffer::empty(area);
                        StatefulImage::new().render(area, &mut buf, &mut state);
                    }
                }
            }
        }
    }

    #[test]
    fn huge_area_is_bounded_and_never_overflows() {
        let img = solid(4000, 4000, [10, 20, 30, 255]);
        let size = fit_size(&img, FontSize::new(8, 16), Size::new(u16::MAX, u16::MAX));
        assert!(size.width > 0 && size.height > 0);
        let px = u64::from(size.width) * 8 * u64::from(size.height) * 16;
        assert!(px <= MAX_ENCODE_PIXELS, "pixels {px} exceeded cap");

        // Zero font size or pathological font size > MAX_ENCODE_PIXELS returns 0x0.
        assert_eq!(
            fit_size(&img, FontSize::new(10000, 10000), Size::new(10, 10)),
            Size::new(0, 0)
        );
    }
}
