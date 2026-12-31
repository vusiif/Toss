//! Kitty graphics protocol using unicode placeholders and transmit-once state.

use std::{
    collections::hash_map::RandomState,
    fmt::Write,
    hash::BuildHasher,
    sync::atomic::{AtomicU32, Ordering},
};

use image::DynamicImage;
use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
    style::Color,
};

use super::UNIT_WIDTH;
use crate::{base64, picker::cap_parser::Parser};

/// The character Kitty reserves for image placeholders.
const PLACEHOLDER: char = '\u{10EEEE}';

static ID_COUNTER: AtomicU32 = AtomicU32::new(1);

/// Generates a non-zero pseudo-random Kitty image ID without `rand`.
pub(crate) fn next_image_id() -> u32 {
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = RandomState::new().hash_one(seq);
    let id = (mixed as u32) ^ ((mixed >> 32) as u32);
    if id == 0 { 1 } else { id }
}

pub(crate) struct StatefulKitty {
    id: u32,
    fg: Color,
    id_extra: u16,
    size: Size,
    transmit_str: Option<String>,
    transmitted: bool,
    is_tmux: bool,
}

impl StatefulKitty {
    pub(crate) fn new(id: u32, is_tmux: bool) -> Self {
        let [id_extra, id_r, id_g, id_b] = id.to_be_bytes();
        Self {
            id,
            fg: Color::Rgb(id_r, id_g, id_b),
            id_extra: u16::from(id_extra),
            size: Size::default(),
            transmit_str: None,
            transmitted: false,
            is_tmux,
        }
    }

    pub(crate) fn resize_encode(&mut self, img: &DynamicImage, size: Size) {
        self.size = size;
        let seq = match img {
            DynamicImage::ImageRgb8(rgb) => transmit_base64(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                24,
                size,
                self.id,
                self.is_tmux,
            ),
            DynamicImage::ImageRgba8(rgba) => transmit_base64(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                32,
                size,
                self.id,
                self.is_tmux,
            ),
            other if !other.color().has_alpha() => {
                let rgb = other.to_rgb8();
                transmit_base64(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    24,
                    size,
                    self.id,
                    self.is_tmux,
                )
            }
            other => {
                let rgba = other.to_rgba8();
                transmit_base64(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    32,
                    size,
                    self.id,
                    self.is_tmux,
                )
            }
        };
        self.transmit_str = Some(seq);
        self.transmitted = false;
    }

    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer) {
        let mut seq = if self.transmitted {
            None
        } else {
            self.transmitted = true;
            self.transmit_str.as_deref()
        };

        let max = DIACRITICS.len() as u16;
        let width = area.width.min(self.size.width).min(max);
        let height = area.height.min(self.size.height).min(max);

        let mut symbol = String::with_capacity(64);
        for y in 0..height {
            let Some(cy) = area.top().checked_add(y) else {
                continue;
            };
            for x in 0..width {
                let Some(cx) = area.left().checked_add(x) else {
                    continue;
                };
                let Some(cell) = buf.cell_mut((cx, cy)) else {
                    continue;
                };

                symbol.clear();
                if let Some(transmit) = seq.take() {
                    symbol.push_str(transmit);
                }
                symbol.push(PLACEHOLDER);
                if x == 0 {
                    symbol.push(diacritic(y));
                    symbol.push(diacritic(x));
                    symbol.push(diacritic(self.id_extra));
                }

                cell.set_symbol(&symbol)
                    .set_fg(self.fg)
                    .set_diff_option(UNIT_WIDTH);
            }
        }
    }
}

fn transmit_base64(
    bytes: &[u8],
    w: u32,
    h: u32,
    format: u8,
    size: Size,
    id: u32,
    is_tmux: bool,
) -> String {
    let (start, escape, end) = Parser::tmux_start_escape_end(is_tmux);

    // Max chunk size is 4096 bytes of base64 encoded data.
    const CHARS_PER_CHUNK: usize = 4096;
    const CHUNK_SIZE: usize = (CHARS_PER_CHUNK / 4) * 3;
    let chunks = bytes.chunks(CHUNK_SIZE);
    let chunk_count = chunks.len();

    const HEADER_EXTRA: usize = 50;
    let bytes_per_chunk = start.len() + 11 + CHARS_PER_CHUNK + escape.len() * 2 + end.len();
    let mut data = String::with_capacity(chunk_count * bytes_per_chunk + HEADER_EXTRA);

    for (i, chunk) in chunks.enumerate() {
        data.push_str(start);
        write!(data, "{escape}_Gq=2,").unwrap();
        if i == 0 {
            write!(
                data,
                "i={id},a=T,U=1,f={format},t=d,s={w},v={h},c={},r={},",
                size.width, size.height
            )
            .unwrap();
        }
        let more = u8::from(chunk_count > i + 1);
        write!(data, "m={more};").unwrap();
        base64::encode_append(chunk, &mut data);
        write!(data, "{escape}\\").unwrap();
        data.push_str(end);
    }

    data
}

/// Kitty row/column diacritic table (297 entries).
static DIACRITICS: [char; 297] = [
    '\u{305}',
    '\u{30D}',
    '\u{30E}',
    '\u{310}',
    '\u{312}',
    '\u{33D}',
    '\u{33E}',
    '\u{33F}',
    '\u{346}',
    '\u{34A}',
    '\u{34B}',
    '\u{34C}',
    '\u{350}',
    '\u{351}',
    '\u{352}',
    '\u{357}',
    '\u{35B}',
    '\u{363}',
    '\u{364}',
    '\u{365}',
    '\u{366}',
    '\u{367}',
    '\u{368}',
    '\u{369}',
    '\u{36A}',
    '\u{36B}',
    '\u{36C}',
    '\u{36D}',
    '\u{36E}',
    '\u{36F}',
    '\u{483}',
    '\u{484}',
    '\u{485}',
    '\u{486}',
    '\u{487}',
    '\u{592}',
    '\u{593}',
    '\u{594}',
    '\u{595}',
    '\u{597}',
    '\u{598}',
    '\u{599}',
    '\u{59C}',
    '\u{59D}',
    '\u{59E}',
    '\u{59F}',
    '\u{5A0}',
    '\u{5A1}',
    '\u{5A8}',
    '\u{5A9}',
    '\u{5AB}',
    '\u{5AC}',
    '\u{5AF}',
    '\u{5C4}',
    '\u{610}',
    '\u{611}',
    '\u{612}',
    '\u{613}',
    '\u{614}',
    '\u{615}',
    '\u{616}',
    '\u{617}',
    '\u{657}',
    '\u{658}',
    '\u{659}',
    '\u{65A}',
    '\u{65B}',
    '\u{65D}',
    '\u{65E}',
    '\u{6D6}',
    '\u{6D7}',
    '\u{6D8}',
    '\u{6D9}',
    '\u{6DA}',
    '\u{6DB}',
    '\u{6DC}',
    '\u{6DF}',
    '\u{6E0}',
    '\u{6E1}',
    '\u{6E2}',
    '\u{6E4}',
    '\u{6E7}',
    '\u{6E8}',
    '\u{6EB}',
    '\u{6EC}',
    '\u{730}',
    '\u{732}',
    '\u{733}',
    '\u{735}',
    '\u{736}',
    '\u{73A}',
    '\u{73D}',
    '\u{73F}',
    '\u{740}',
    '\u{741}',
    '\u{743}',
    '\u{745}',
    '\u{747}',
    '\u{749}',
    '\u{74A}',
    '\u{7EB}',
    '\u{7EC}',
    '\u{7ED}',
    '\u{7EE}',
    '\u{7EF}',
    '\u{7F0}',
    '\u{7F1}',
    '\u{7F3}',
    '\u{816}',
    '\u{817}',
    '\u{818}',
    '\u{819}',
    '\u{81B}',
    '\u{81C}',
    '\u{81D}',
    '\u{81E}',
    '\u{81F}',
    '\u{820}',
    '\u{821}',
    '\u{822}',
    '\u{823}',
    '\u{825}',
    '\u{826}',
    '\u{827}',
    '\u{829}',
    '\u{82A}',
    '\u{82B}',
    '\u{82C}',
    '\u{82D}',
    '\u{951}',
    '\u{953}',
    '\u{954}',
    '\u{F82}',
    '\u{F83}',
    '\u{F86}',
    '\u{F87}',
    '\u{135D}',
    '\u{135E}',
    '\u{135F}',
    '\u{17DD}',
    '\u{193A}',
    '\u{1A17}',
    '\u{1A75}',
    '\u{1A76}',
    '\u{1A77}',
    '\u{1A78}',
    '\u{1A79}',
    '\u{1A7A}',
    '\u{1A7B}',
    '\u{1A7C}',
    '\u{1B6B}',
    '\u{1B6D}',
    '\u{1B6E}',
    '\u{1B6F}',
    '\u{1B70}',
    '\u{1B71}',
    '\u{1B72}',
    '\u{1B73}',
    '\u{1CD0}',
    '\u{1CD1}',
    '\u{1CD2}',
    '\u{1CDA}',
    '\u{1CDB}',
    '\u{1CE0}',
    '\u{1DC0}',
    '\u{1DC1}',
    '\u{1DC3}',
    '\u{1DC4}',
    '\u{1DC5}',
    '\u{1DC6}',
    '\u{1DC7}',
    '\u{1DC8}',
    '\u{1DC9}',
    '\u{1DCB}',
    '\u{1DCC}',
    '\u{1DD1}',
    '\u{1DD2}',
    '\u{1DD3}',
    '\u{1DD4}',
    '\u{1DD5}',
    '\u{1DD6}',
    '\u{1DD7}',
    '\u{1DD8}',
    '\u{1DD9}',
    '\u{1DDA}',
    '\u{1DDB}',
    '\u{1DDC}',
    '\u{1DDD}',
    '\u{1DDE}',
    '\u{1DDF}',
    '\u{1DE0}',
    '\u{1DE1}',
    '\u{1DE2}',
    '\u{1DE3}',
    '\u{1DE4}',
    '\u{1DE5}',
    '\u{1DE6}',
    '\u{1DFE}',
    '\u{20D0}',
    '\u{20D1}',
    '\u{20D4}',
    '\u{20D5}',
    '\u{20D6}',
    '\u{20D7}',
    '\u{20DB}',
    '\u{20DC}',
    '\u{20E1}',
    '\u{20E7}',
    '\u{20E9}',
    '\u{20F0}',
    '\u{2CEF}',
    '\u{2CF0}',
    '\u{2CF1}',
    '\u{2DE0}',
    '\u{2DE1}',
    '\u{2DE2}',
    '\u{2DE3}',
    '\u{2DE4}',
    '\u{2DE5}',
    '\u{2DE6}',
    '\u{2DE7}',
    '\u{2DE8}',
    '\u{2DE9}',
    '\u{2DEA}',
    '\u{2DEB}',
    '\u{2DEC}',
    '\u{2DED}',
    '\u{2DEE}',
    '\u{2DEF}',
    '\u{2DF0}',
    '\u{2DF1}',
    '\u{2DF2}',
    '\u{2DF3}',
    '\u{2DF4}',
    '\u{2DF5}',
    '\u{2DF6}',
    '\u{2DF7}',
    '\u{2DF8}',
    '\u{2DF9}',
    '\u{2DFA}',
    '\u{2DFB}',
    '\u{2DFC}',
    '\u{2DFD}',
    '\u{2DFE}',
    '\u{2DFF}',
    '\u{A66F}',
    '\u{A67C}',
    '\u{A67D}',
    '\u{A6F0}',
    '\u{A6F1}',
    '\u{A8E0}',
    '\u{A8E1}',
    '\u{A8E2}',
    '\u{A8E3}',
    '\u{A8E4}',
    '\u{A8E5}',
    '\u{A8E6}',
    '\u{A8E7}',
    '\u{A8E8}',
    '\u{A8E9}',
    '\u{A8EA}',
    '\u{A8EB}',
    '\u{A8EC}',
    '\u{A8ED}',
    '\u{A8EE}',
    '\u{A8EF}',
    '\u{A8F0}',
    '\u{A8F1}',
    '\u{AAB0}',
    '\u{AAB2}',
    '\u{AAB3}',
    '\u{AAB7}',
    '\u{AAB8}',
    '\u{AABE}',
    '\u{AABF}',
    '\u{AAC1}',
    '\u{FE20}',
    '\u{FE21}',
    '\u{FE22}',
    '\u{FE23}',
    '\u{FE24}',
    '\u{FE25}',
    '\u{FE26}',
    '\u{10A0F}',
    '\u{10A38}',
    '\u{1D185}',
    '\u{1D186}',
    '\u{1D187}',
    '\u{1D188}',
    '\u{1D189}',
    '\u{1D1AA}',
    '\u{1D1AB}',
    '\u{1D1AC}',
    '\u{1D1AD}',
    '\u{1D242}',
    '\u{1D243}',
    '\u{1D244}',
];

#[inline]
fn diacritic(index: u16) -> char {
    *DIACRITICS.get(usize::from(index)).unwrap_or(&DIACRITICS[0])
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgb, Rgba, RgbaImage};
    use ratatui::widgets::StatefulWidget;

    use crate::{
        FontSize, StatefulImage,
        picker::{Picker, ProtocolType},
    };

    use super::*;

    #[test]
    fn transmits_once_then_reuses_placeholders_until_resized() {
        let img: DynamicImage = ImageBuffer::from_pixel(16, 16, Rgba([1u8, 2, 3, 255])).into();
        let mut picker = Picker::from_fontsize(FontSize::new(8, 16));
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut proto = picker.new_resize_protocol(img);

        let area = Rect::new(0, 0, 2, 1);
        let mut buf1 = Buffer::empty(area);
        StatefulImage::new().render(area, &mut buf1, &mut proto);
        assert!(buf1.cell((0, 0)).unwrap().symbol().contains("_Gq=2,i="));
        assert!(buf1.cell((0, 0)).unwrap().symbol().contains(PLACEHOLDER));
        assert_eq!(buf1.cell((1, 0)).unwrap().symbol(), PLACEHOLDER.to_string());

        let mut buf2 = Buffer::empty(area);
        StatefulImage::new().render(area, &mut buf2, &mut proto);
        assert!(!buf2.cell((0, 0)).unwrap().symbol().contains("_Gq=2"));
        assert!(buf2.cell((0, 0)).unwrap().symbol().starts_with(PLACEHOLDER));

        // Changing area triggers a re-encode and fresh transmission.
        let smaller = Rect::new(0, 0, 1, 1);
        let mut buf3 = Buffer::empty(smaller);
        StatefulImage::new().render(smaller, &mut buf3, &mut proto);
        assert!(buf3.cell((0, 0)).unwrap().symbol().contains("_Gq=2,i="));
    }

    #[test]
    fn tmux_wraps_every_kitty_chunk() {
        // 32x32 RGBA = 4096 bytes -> 2 chunks (3072 + 1024).
        let img = RgbaImage::from_pixel(32, 32, Rgba([10, 20, 30, 255]));
        let seq = transmit_base64(img.as_raw(), 32, 32, 32, Size::new(4, 2), 42, true);
        assert_eq!(seq.matches("\x1bPtmux;\x1b\x1b_Gq=2,").count(), 2);
        assert!(seq.contains("f=32,"));
        assert!(seq.contains("m=1;"));
        assert!(seq.contains("m=0;"));
        assert_eq!(seq.matches("\x1b\x1b\\\x1b\\").count(), 2);
    }

    #[test]
    fn opaque_rgb8_uses_f24_without_alpha_inflation() {
        let img: DynamicImage = ImageBuffer::from_pixel(32, 32, Rgb([10u8, 20, 30])).into();
        let mut picker = Picker::from_fontsize(FontSize::new(8, 16));
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut proto = picker.new_resize_protocol(img);

        let area = Rect::new(0, 0, 4, 2);
        let mut buf = Buffer::empty(area);
        StatefulImage::new().render(area, &mut buf, &mut proto);
        let sym = buf.cell((0, 0)).unwrap().symbol();
        assert!(sym.contains("f=24,"));
        assert!(!sym.contains("f=32,"));
        // 32x32 RGB = 3072 bytes -> fits in a single chunk (m=0 only).
        assert_eq!(sym.matches("_Gq=2,").count(), 1);
        assert!(sym.contains("m=0;"));
    }

    #[test]
    fn clips_to_diacritic_table_limit() {
        let mut kt = StatefulKitty::new(0x0102_0304, false);
        kt.size = Size::new(320, 320);
        kt.transmitted = true;
        let area = Rect::new(0, 0, 320, 2);
        let mut buf = Buffer::empty(area);
        kt.render(area, &mut buf);
        assert_eq!(
            buf.cell((296, 0)).unwrap().symbol(),
            PLACEHOLDER.to_string()
        );
        assert_eq!(buf.cell((297, 0)).unwrap().symbol(), " ");
    }
}
