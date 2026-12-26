//! iTerm2 inline image protocol (OSC 1337 PNG).

use std::{fmt::Write, io::Cursor};

use image::{DynamicImage, ImageFormat};
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::{Rect, Size},
};

use super::{UNIT_WIDTH, clear_area};
use crate::{base64, picker::cap_parser::Parser};

#[derive(Clone, Default)]
pub(crate) struct Iterm2 {
    data: String,
    size: Size,
    is_tmux: bool,
}

impl Iterm2 {
    pub(crate) fn new_stateful(is_tmux: bool) -> Self {
        Self {
            data: String::new(),
            size: Size::default(),
            is_tmux,
        }
    }

    pub(crate) fn resize_encode(&mut self, img: &DynamicImage, size: Size) -> bool {
        let mut png = Vec::new();
        if img
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .is_err()
        {
            return false;
        }

        let (start, escape, end) = Parser::tmux_start_escape_end(self.is_tmux);
        let mut seq = String::from(start);
        clear_area(&mut seq, escape, size.width, size.height);
        write!(
            seq,
            "{escape}]1337;File=inline=1;size={};width={}px;height={}px;doNotMoveCursor=1:",
            png.len(),
            img.width(),
            img.height(),
        )
        .unwrap();
        base64::encode_append(&png, &mut seq);
        write!(seq, "\x07{end}").unwrap();

        self.data = seq;
        self.size = size;
        true
    }

    pub(crate) fn render(&self, area: Rect, buf: &mut Buffer) {
        if self.size.width > area.width || self.size.height > area.height {
            return;
        }
        let render_area = Rect::new(area.x, area.y, self.size.width, self.size.height);

        if let Some(cell) = buf.cell_mut(render_area) {
            cell.set_symbol(&self.data).set_diff_option(UNIT_WIDTH);
        }

        for y in render_area.top()..render_area.bottom() {
            for x in render_area.left()..render_area.right() {
                if x == render_area.left() && y == render_area.top() {
                    continue;
                }
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_diff_option(CellDiffOption::Skip);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};
    use ratatui::widgets::StatefulWidget;

    use crate::{
        FontSize, StatefulImage,
        picker::{Picker, ProtocolType},
    };

    use super::*;

    #[test]
    fn encodes_inline_png_and_skips_covered_cells() {
        let img: DynamicImage = ImageBuffer::from_pixel(16, 32, Rgba([255u8, 0, 128, 255])).into();
        let mut picker = Picker::from_fontsize(FontSize::new(8, 16));
        picker.set_protocol_type(ProtocolType::Iterm2);
        let mut proto = picker.new_resize_protocol(img);

        let area = Rect::new(0, 0, 2, 2);
        let mut buf = Buffer::empty(area);
        StatefulImage::new().render(area, &mut buf, &mut proto);

        let top_left = buf.cell((0, 0)).unwrap().symbol();
        assert!(top_left.contains("\x1b]1337;File=inline=1;size="));
        assert!(top_left.contains("width=16px;height=32px;doNotMoveCursor=1:"));
        assert!(top_left.ends_with('\x07'));
        assert_eq!(buf.cell((1, 0)).unwrap().diff_option, CellDiffOption::Skip);
        assert_eq!(buf.cell((0, 1)).unwrap().diff_option, CellDiffOption::Skip);
        assert_eq!(buf.cell((1, 1)).unwrap().diff_option, CellDiffOption::Skip);
    }

    #[test]
    fn tmux_wraps_clear_and_osc_1337() {
        let img: DynamicImage = ImageBuffer::from_pixel(8, 16, Rgba([10u8, 20, 30, 255])).into();
        let mut it = Iterm2::new_stateful(true);
        assert!(it.resize_encode(&img, Size::new(1, 1)));
        assert!(
            it.data
                .starts_with("\x1bPtmux;\x1b\x1b[1X\x1b\x1b]1337;File=inline=1;")
        );
        assert!(it.data.ends_with("\x07\x1b\\"));
    }
}
