//! Unicode half-block fallback protocol (`▀`, `▄`, and ` `).

use image::DynamicImage;
#[cfg(test)]
use image::imageops::FilterType;
use ratatui::{
    buffer::{Buffer, Cell},
    layout::{Rect, Size},
    style::Color,
};

const HALF_UPPER: char = '▀';
const HALF_LOWER: char = '▄';
const SPACE: char = ' ';

#[derive(Clone, Default)]
pub(crate) struct Halfblocks {
    data: Vec<HalfBlock>,
    size: Size,
}

#[derive(Clone, Copy, Debug)]
struct HalfBlock {
    upper: [u8; 3],
    lower: [u8; 3],
    ch: char,
}

impl HalfBlock {
    fn pick_side(&mut self) {
        if self.upper == self.lower {
            self.ch = SPACE;
            return;
        }
        if luminance(self.lower) > luminance(self.upper) {
            std::mem::swap(&mut self.upper, &mut self.lower);
            self.ch = HALF_LOWER;
        }
    }

    fn set_cell(&self, cell: &mut Cell) {
        cell.set_fg(Color::Rgb(self.upper[0], self.upper[1], self.upper[2]))
            .set_bg(Color::Rgb(self.lower[0], self.lower[1], self.lower[2]))
            .set_char(self.ch);
    }
}

fn luminance([r, g, b]: [u8; 3]) -> u32 {
    2126 * u32::from(r) + 7152 * u32::from(g) + 722 * u32::from(b)
}

impl Halfblocks {
    #[cfg(test)]
    pub(crate) fn resize_encode(&mut self, img: &DynamicImage, size: Size) {
        let img = img.resize_exact(
            u32::from(size.width),
            u32::from(size.height) * 2,
            FilterType::Triangle,
        );
        self.encode_grid(&img, size);
    }

    /// Encodes an image already sized to `size.width x (size.height * 2)`.
    pub(crate) fn encode_grid(&mut self, img: &DynamicImage, size: Size) {
        let Some(cells) = usize::from(size.width).checked_mul(usize::from(size.height)) else {
            return;
        };

        let mut data = vec![
            HalfBlock {
                upper: [0, 0, 0],
                lower: [0, 0, 0],
                ch: HALF_UPPER,
            };
            cells
        ];

        let width = usize::from(size.width);
        let fill_from_raw = |data: &mut [HalfBlock], raw: &[u8], stride: usize| {
            let row_bytes = width * stride;
            for (y, row) in raw
                .chunks_exact(row_bytes)
                .take(usize::from(size.height) * 2)
                .enumerate()
            {
                let row_offset = width * (y / 2);
                let is_upper = y % 2 == 0;
                for (x, pixel) in row.chunks_exact(stride).enumerate() {
                    let rgb = [pixel[0], pixel[1], pixel[2]];
                    let slot = &mut data[row_offset + x];
                    if is_upper {
                        slot.upper = rgb;
                    } else {
                        slot.lower = rgb;
                    }
                }
            }
        };

        match img {
            DynamicImage::ImageRgb8(rgb) => fill_from_raw(&mut data, rgb.as_raw(), 3),
            DynamicImage::ImageRgba8(rgba) => fill_from_raw(&mut data, rgba.as_raw(), 4),
            other => {
                let rgb = other.to_rgb8();
                fill_from_raw(&mut data, rgb.as_raw(), 3);
            }
        }
        for hb in &mut data {
            hb.pick_side();
        }
        self.data = data;
        self.size = size;
    }

    pub(crate) fn render(&self, area: Rect, buf: &mut Buffer) {
        let width = usize::from(self.size.width);
        if width == 0 {
            return;
        }
        for (i, hb) in self.data.iter().enumerate() {
            let x = (i % width) as u16;
            let y = (i / width) as u16;
            if x >= area.width || y >= area.height {
                continue;
            }
            if let (Some(cx), Some(cy)) = (area.x.checked_add(x), area.y.checked_add(y))
                && let Some(cell) = buf.cell_mut((cx, cy))
            {
                hb.set_cell(cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};
    use ratatui::{buffer::Buffer, layout::Rect, style::Color};

    use super::*;

    #[test]
    fn encodes_upper_lower_and_uniform_cells() {
        let mut img = ImageBuffer::from_pixel(2, 2, Rgba([0, 0, 0, 255]));
        // Column 0: dark top, bright bottom -> swaps to lower block ▄.
        img.put_pixel(0, 0, Rgba([10, 10, 10, 255]));
        img.put_pixel(0, 1, Rgba([240, 240, 240, 255]));
        // Column 1: identical top and bottom -> space.
        img.put_pixel(1, 0, Rgba([100, 50, 25, 255]));
        img.put_pixel(1, 1, Rgba([100, 50, 25, 255]));

        let mut hb = Halfblocks::default();
        hb.resize_encode(&DynamicImage::ImageRgba8(img), Size::new(2, 1));
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        hb.render(area, &mut buf);

        let c0 = buf.cell((0, 0)).unwrap();
        assert_eq!(c0.symbol(), "▄");
        assert_eq!(c0.fg, Color::Rgb(240, 240, 240));
        assert_eq!(c0.bg, Color::Rgb(10, 10, 10));

        let c1 = buf.cell((1, 0)).unwrap();
        assert_eq!(c1.symbol(), " ");
        assert_eq!(c1.fg, Color::Rgb(100, 50, 25));
        assert_eq!(c1.bg, Color::Rgb(100, 50, 25));
    }

    #[test]
    fn renders_grids_larger_than_u16_max_cells() {
        let size = Size::new(458, 144);
        let cells = usize::from(size.width) * usize::from(size.height);
        assert!(cells > usize::from(u16::MAX));

        let mut data = vec![
            HalfBlock {
                upper: [0, 255, 0],
                lower: [0, 255, 0],
                ch: HALF_UPPER,
            };
            cells
        ];
        for cell in &mut data[..usize::from(size.width)] {
            cell.upper = [255, 0, 0];
            cell.lower = [255, 0, 0];
        }
        for cell in &mut data[cells - usize::from(size.width)..] {
            cell.upper = [0, 0, 255];
            cell.lower = [0, 0, 255];
        }

        let hb = Halfblocks { data, size };
        let area = Rect::new(0, 0, size.width, size.height);
        let mut buf = Buffer::empty(area);
        hb.render(area, &mut buf);

        assert_eq!(buf.cell((10, 0)).unwrap().fg, Color::Rgb(255, 0, 0));
        assert_eq!(
            buf.cell((10, size.height - 1)).unwrap().fg,
            Color::Rgb(0, 0, 255)
        );
    }
}
