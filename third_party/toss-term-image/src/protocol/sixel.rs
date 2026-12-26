//! Self-contained Sixel quantizer and encoder.
//!
//! Uses an exact-palette fast path for images with at most 256 unique opaque
//! colours, and Xiaolin Wu's 3D variance-minimizing quantizer (32x32x32 bins)
//! with Floyd-Steinberg error diffusion otherwise. Transparency follows the
//! `P2=1` convention: pixels with alpha < 128 are left undrawn.

use image::DynamicImage;
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::{Position, Rect, Size},
};

use super::{UNIT_WIDTH, clear_area};
use crate::picker::cap_parser::Parser;

const MAX_COLORS: usize = 256;
const SIDE: usize = 33; // 32 bins + 1 origin slice for 3D summed-area tables
const CUBE: usize = SIDE * SIDE * SIDE;
const MAX_RLE_RUN: usize = 65535;

#[derive(Clone, Default)]
pub(crate) struct Sixel {
    data: String,
    size: Size,
    is_tmux: bool,
}

impl Sixel {
    pub(crate) fn new_stateful(is_tmux: bool) -> Self {
        Self {
            data: String::new(),
            size: Size::default(),
            is_tmux,
        }
    }

    pub(crate) fn resize_encode(&mut self, img: &DynamicImage, size: Size) {
        let rgba = img.to_rgba8();
        let (w, h) = (rgba.width() as usize, rgba.height() as usize);
        let (start, escape, end) = Parser::tmux_start_escape_end(self.is_tmux);

        let mut data = String::new();
        if self.is_tmux {
            data.push_str(start);
        }
        clear_area(&mut data, escape, size.width, size.height);
        encode_sixel_into(&mut data, rgba.as_raw(), w, h, escape);
        if self.is_tmux {
            data.push_str(end);
        }

        self.data = data;
        self.size = size;
    }

    pub(crate) fn render(&self, area: Rect, buf: &mut Buffer) {
        if self.size.width > area.width || self.size.height > area.height {
            return;
        }
        let render_area = Rect::new(area.x, area.y, self.size.width, self.size.height);

        if let Some(cell) = buf.cell_mut(Position::from(render_area)) {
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

/// Encodes raw RGBA pixels into a complete Sixel DCS sequence (for tests/bench).
pub fn encode_rgba(rgba: &[u8], width: usize, height: usize) -> String {
    let mut out = String::new();
    encode_sixel_into(&mut out, rgba, width, height, "\x1b");
    out
}

fn encode_sixel_into(out: &mut String, rgba: &[u8], width: usize, height: usize, escape: &str) {
    if width == 0 || height == 0 || rgba.len() < width.saturating_mul(height).saturating_mul(4) {
        return;
    }

    // DCS introducer: P1=9 (1:1 square pixels), P2=1 (transparent background), P3=0.
    // Raster attributes mirror 1:1 ratio and declare exact pixel dimensions.
    out.push_str(escape);
    out.push_str("P9;1;0q\"1;1;");
    push_usize(out, width);
    out.push(';');
    push_usize(out, height);

    if let Some(exact) = try_exact_palette(rgba, width * height) {
        if exact.palette.is_empty() {
            out.push_str(escape);
            out.push('\\');
            return;
        }
        write_palette(out, &exact.palette);
        emit_bands(out, width, height, exact.palette.len(), |y, x| {
            let off = (y * width + x) * 4;
            if rgba[off + 3] < 128 {
                return None;
            }
            Some(exact.lookup(rgba[off], rgba[off + 1], rgba[off + 2]))
        });
    } else {
        let palette = wu_quantize(rgba, width * height);
        if palette.is_empty() {
            out.push_str(escape);
            out.push('\\');
            return;
        }
        write_palette(out, &palette);
        let indices = map_dithered(rgba, width, height, &palette);
        emit_bands(out, width, height, palette.len(), |y, x| {
            let idx = indices[y * width + x];
            (idx != NO_PIXEL).then_some(idx as usize)
        });
    }

    out.push_str(escape);
    out.push('\\');
}

const NO_PIXEL: u16 = u16::MAX;

struct ExactPalette {
    keys: [u32; 512],
    vals: [u8; 512],
    palette: Vec<[u8; 3]>,
}

impl ExactPalette {
    #[inline]
    fn hash(key: u32) -> usize {
        ((key.wrapping_mul(0x9E37_79B1)) >> 23) as usize & 511
    }

    #[inline]
    fn lookup(&self, r: u8, g: u8, b: u8) -> usize {
        let key = 0x0100_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        let mut slot = Self::hash(key);
        loop {
            if self.keys[slot] == key {
                return usize::from(self.vals[slot]);
            }
            slot = (slot + 1) & 511;
        }
    }
}

/// Attempts to collect all unique opaque RGB colours if there are at most 256.
fn try_exact_palette(rgba: &[u8], pixel_count: usize) -> Option<ExactPalette> {
    let mut keys = [0u32; 512];
    let mut vals = [0u8; 512];
    let mut palette = Vec::with_capacity(64);

    for px in rgba[..pixel_count * 4].as_chunks::<4>().0 {
        if px[3] < 128 {
            continue;
        }
        let key =
            0x0100_0000 | (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        let mut slot = ExactPalette::hash(key);
        loop {
            let existing = keys[slot];
            if existing == key {
                break;
            }
            if existing == 0 {
                if palette.len() >= MAX_COLORS {
                    return None;
                }
                let index = palette.len() as u8;
                keys[slot] = key;
                vals[slot] = index;
                palette.push([px[0], px[1], px[2]]);
                break;
            }
            slot = (slot + 1) & 511;
        }
    }

    Some(ExactPalette {
        keys,
        vals,
        palette,
    })
}

/// Converts a channel byte to Sixel 0..=100 percentage (rounded).
#[inline]
fn byte_to_percent(v: u8) -> u8 {
    ((u32::from(v) * 100 + 127) / 255) as u8
}

/// Reconstructs the 8-bit channel value a Sixel decoder produces for `pct`.
#[inline]
fn percent_to_byte(pct: u8) -> u8 {
    ((u32::from(pct) * 255 + 50) / 100) as u8
}

fn write_palette(out: &mut String, palette: &[[u8; 3]]) {
    for (i, &[r, g, b]) in palette.iter().enumerate() {
        out.push('#');
        push_usize(out, i);
        out.push_str(";2;");
        push_usize(out, usize::from(byte_to_percent(r)));
        out.push(';');
        push_usize(out, usize::from(byte_to_percent(g)));
        out.push(';');
        push_usize(out, usize::from(byte_to_percent(b)));
    }
}

#[derive(Clone, Copy)]
struct ColorBox {
    r0: usize,
    r1: usize,
    g0: usize,
    g1: usize,
    b0: usize,
    b1: usize,
    vol: usize,
}

#[derive(Clone, Copy)]
enum Axis {
    Red,
    Green,
    Blue,
}

#[inline]
const fn cube_idx(r: usize, g: usize, b: usize) -> usize {
    (r * SIDE + g) * SIDE + b
}

struct Moments {
    wt: Vec<u64>,
    mr: Vec<u64>,
    mg: Vec<u64>,
    mb: Vec<u64>,
    m2: Vec<u64>,
}

impl Moments {
    fn from_rgba(rgba: &[u8], pixel_count: usize) -> Self {
        let mut wt = vec![0u64; CUBE];
        let mut mr = vec![0u64; CUBE];
        let mut mg = vec![0u64; CUBE];
        let mut mb = vec![0u64; CUBE];
        let mut m2 = vec![0u64; CUBE];

        for px in rgba[..pixel_count * 4].as_chunks::<4>().0 {
            if px[3] < 128 {
                continue;
            }
            let r = u64::from(px[0]);
            let g = u64::from(px[1]);
            let b = u64::from(px[2]);
            let i = cube_idx(
                (px[0] >> 3) as usize + 1,
                (px[1] >> 3) as usize + 1,
                (px[2] >> 3) as usize + 1,
            );
            wt[i] += 1;
            mr[i] += r;
            mg[i] += g;
            mb[i] += b;
            m2[i] += r * r + g * g + b * b;
        }

        let mut area = [0u64; SIDE];
        let mut area_r = [0u64; SIDE];
        let mut area_g = [0u64; SIDE];
        let mut area_b = [0u64; SIDE];
        let mut area_2 = [0u64; SIDE];

        for r in 1..SIDE {
            area.fill(0);
            area_r.fill(0);
            area_g.fill(0);
            area_b.fill(0);
            area_2.fill(0);
            for g in 1..SIDE {
                let mut line = 0u64;
                let mut line_r = 0u64;
                let mut line_g = 0u64;
                let mut line_b = 0u64;
                let mut line_2 = 0u64;
                for b in 1..SIDE {
                    let i = cube_idx(r, g, b);
                    line += wt[i];
                    line_r += mr[i];
                    line_g += mg[i];
                    line_b += mb[i];
                    line_2 += m2[i];
                    area[b] += line;
                    area_r[b] += line_r;
                    area_g[b] += line_g;
                    area_b[b] += line_b;
                    area_2[b] += line_2;
                    let prev = cube_idx(r - 1, g, b);
                    wt[i] = wt[prev] + area[b];
                    mr[i] = mr[prev] + area_r[b];
                    mg[i] = mg[prev] + area_g[b];
                    mb[i] = mb[prev] + area_b[b];
                    m2[i] = m2[prev] + area_2[b];
                }
            }
        }

        Self { wt, mr, mg, mb, m2 }
    }

    #[inline]
    fn vol(c: &ColorBox, m: &[u64]) -> i64 {
        let v = |r, g, b| m[cube_idx(r, g, b)] as i64;
        v(c.r1, c.g1, c.b1) - v(c.r1, c.g1, c.b0) - v(c.r1, c.g0, c.b1) + v(c.r1, c.g0, c.b0)
            - v(c.r0, c.g1, c.b1)
            + v(c.r0, c.g1, c.b0)
            + v(c.r0, c.g0, c.b1)
            - v(c.r0, c.g0, c.b0)
    }

    #[inline]
    fn bottom(c: &ColorBox, axis: Axis, m: &[u64]) -> i64 {
        let v = |r, g, b| m[cube_idx(r, g, b)] as i64;
        match axis {
            Axis::Red => {
                -v(c.r0, c.g1, c.b1) + v(c.r0, c.g1, c.b0) + v(c.r0, c.g0, c.b1)
                    - v(c.r0, c.g0, c.b0)
            }
            Axis::Green => {
                -v(c.r1, c.g0, c.b1) + v(c.r1, c.g0, c.b0) + v(c.r0, c.g0, c.b1)
                    - v(c.r0, c.g0, c.b0)
            }
            Axis::Blue => {
                -v(c.r1, c.g1, c.b0) + v(c.r1, c.g0, c.b0) + v(c.r0, c.g1, c.b0)
                    - v(c.r0, c.g0, c.b0)
            }
        }
    }

    #[inline]
    fn top(c: &ColorBox, axis: Axis, pos: usize, m: &[u64]) -> i64 {
        let v = |r, g, b| m[cube_idx(r, g, b)] as i64;
        match axis {
            Axis::Red => {
                v(pos, c.g1, c.b1) - v(pos, c.g1, c.b0) - v(pos, c.g0, c.b1) + v(pos, c.g0, c.b0)
            }
            Axis::Green => {
                v(c.r1, pos, c.b1) - v(c.r1, pos, c.b0) - v(c.r0, pos, c.b1) + v(c.r0, pos, c.b0)
            }
            Axis::Blue => {
                v(c.r1, c.g1, pos) - v(c.r1, c.g0, pos) - v(c.r0, c.g1, pos) + v(c.r0, c.g0, pos)
            }
        }
    }

    fn variance(&self, c: &ColorBox) -> f64 {
        let w = Self::vol(c, &self.wt) as f64;
        if w <= 0.0 {
            return 0.0;
        }
        let dr = Self::vol(c, &self.mr) as f64;
        let dg = Self::vol(c, &self.mg) as f64;
        let db = Self::vol(c, &self.mb) as f64;
        let xx = Self::vol(c, &self.m2) as f64;
        xx - (dr * dr + dg * dg + db * db) / w
    }

    #[allow(clippy::too_many_arguments)]
    fn maximize(
        &self,
        c: &ColorBox,
        axis: Axis,
        first: usize,
        last: usize,
        whole_r: i64,
        whole_g: i64,
        whole_b: i64,
        whole_w: i64,
    ) -> (f64, Option<usize>) {
        let base_r = Self::bottom(c, axis, &self.mr);
        let base_g = Self::bottom(c, axis, &self.mg);
        let base_b = Self::bottom(c, axis, &self.mb);
        let base_w = Self::bottom(c, axis, &self.wt);

        let mut max_val = 0.0f64;
        let mut cut = None;

        for pos in first..last {
            let half_w = base_w + Self::top(c, axis, pos, &self.wt);
            if half_w <= 0 {
                continue;
            }
            let rest_w = whole_w - half_w;
            if rest_w <= 0 {
                continue;
            }
            let half_r = (base_r + Self::top(c, axis, pos, &self.mr)) as f64;
            let half_g = (base_g + Self::top(c, axis, pos, &self.mg)) as f64;
            let half_b = (base_b + Self::top(c, axis, pos, &self.mb)) as f64;

            let rest_r = whole_r as f64 - half_r;
            let rest_g = whole_g as f64 - half_g;
            let rest_b = whole_b as f64 - half_b;

            let score = (half_r * half_r + half_g * half_g + half_b * half_b) / half_w as f64
                + (rest_r * rest_r + rest_g * rest_g + rest_b * rest_b) / rest_w as f64;
            if score > max_val {
                max_val = score;
                cut = Some(pos);
            }
        }
        (max_val, cut)
    }

    fn cut(&self, set1: &mut ColorBox, set2: &mut ColorBox) -> bool {
        let whole_r = Self::vol(set1, &self.mr);
        let whole_g = Self::vol(set1, &self.mg);
        let whole_b = Self::vol(set1, &self.mb);
        let whole_w = Self::vol(set1, &self.wt);

        let (maxr, cutr) = self.maximize(
            set1,
            Axis::Red,
            set1.r0 + 1,
            set1.r1,
            whole_r,
            whole_g,
            whole_b,
            whole_w,
        );
        let (maxg, cutg) = self.maximize(
            set1,
            Axis::Green,
            set1.g0 + 1,
            set1.g1,
            whole_r,
            whole_g,
            whole_b,
            whole_w,
        );
        let (maxb, cutb) = self.maximize(
            set1,
            Axis::Blue,
            set1.b0 + 1,
            set1.b1,
            whole_r,
            whole_g,
            whole_b,
            whole_w,
        );

        let (axis, cut_pos) = if maxr >= maxg && maxr >= maxb {
            match cutr {
                Some(pos) => (Axis::Red, pos),
                None => return false,
            }
        } else if maxg >= maxr && maxg >= maxb {
            match cutg {
                Some(pos) => (Axis::Green, pos),
                None => return false,
            }
        } else {
            match cutb {
                Some(pos) => (Axis::Blue, pos),
                None => return false,
            }
        };

        set2.r1 = set1.r1;
        set2.g1 = set1.g1;
        set2.b1 = set1.b1;

        match axis {
            Axis::Red => {
                set1.r1 = cut_pos;
                set2.r0 = cut_pos;
                set2.g0 = set1.g0;
                set2.b0 = set1.b0;
            }
            Axis::Green => {
                set1.g1 = cut_pos;
                set2.g0 = cut_pos;
                set2.r0 = set1.r0;
                set2.b0 = set1.b0;
            }
            Axis::Blue => {
                set1.b1 = cut_pos;
                set2.b0 = cut_pos;
                set2.r0 = set1.r0;
                set2.g0 = set1.g0;
            }
        }

        set1.vol = (set1.r1 - set1.r0) * (set1.g1 - set1.g0) * (set1.b1 - set1.b0);
        set2.vol = (set2.r1 - set2.r0) * (set2.g1 - set2.g0) * (set2.b1 - set2.b0);
        true
    }
}

/// Builds up to 256 representative RGB colours via Wu's 3D variance quantizer.
fn wu_quantize(rgba: &[u8], pixel_count: usize) -> Vec<[u8; 3]> {
    let moments = Moments::from_rgba(rgba, pixel_count);
    let mut boxes = [ColorBox {
        r0: 0,
        r1: 0,
        g0: 0,
        g1: 0,
        b0: 0,
        b1: 0,
        vol: 0,
    }; MAX_COLORS];
    boxes[0] = ColorBox {
        r0: 0,
        r1: 32,
        g0: 0,
        g1: 32,
        b0: 0,
        b1: 32,
        vol: 32 * 32 * 32,
    };

    let mut vv = [0.0f64; MAX_COLORS];
    let mut next = 0usize;
    let mut count = 1usize;

    while count < MAX_COLORS {
        let mut first = boxes[next];
        let mut second = boxes[count];
        if moments.cut(&mut first, &mut second) {
            boxes[next] = first;
            boxes[count] = second;
            vv[next] = if first.vol > 1 {
                moments.variance(&first)
            } else {
                0.0
            };
            vv[count] = if second.vol > 1 {
                moments.variance(&second)
            } else {
                0.0
            };
            count += 1;
        } else {
            vv[next] = 0.0;
        }

        next = 0;
        let mut best = vv[0];
        for (i, &v) in vv.iter().enumerate().take(count).skip(1) {
            if v > best {
                best = v;
                next = i;
            }
        }
        if best <= 0.0 {
            break;
        }
    }

    let mut palette = Vec::with_capacity(count);
    for b in &boxes[..count] {
        let w = Moments::vol(b, &moments.wt);
        if w > 0 {
            let r = ((Moments::vol(b, &moments.mr) + w / 2) / w).clamp(0, 255) as u8;
            let g = ((Moments::vol(b, &moments.mg) + w / 2) / w).clamp(0, 255) as u8;
            let b_ch = ((Moments::vol(b, &moments.mb) + w / 2) / w).clamp(0, 255) as u8;
            palette.push([r, g, b_ch]);
        }
    }
    palette
}

/// Maps RGBA pixels to palette indices with lazy 5-bit exact-nearest LUT and
/// integer Floyd-Steinberg error diffusion (7/8 strength, matching `icy_sixel`).
fn map_dithered(rgba: &[u8], width: usize, height: usize, palette: &[[u8; 3]]) -> Vec<u16> {
    let pal_len = palette.len();
    // Use the exact RGB values that Sixel's 0..=100% palette decodes to, so
    // nearest-colour lookup and error diffusion compensate for % rounding.
    let mut pal_r = [0i32; MAX_COLORS];
    let mut pal_g = [0i32; MAX_COLORS];
    let mut pal_b = [0i32; MAX_COLORS];
    for (i, &[r, g, b]) in palette.iter().enumerate() {
        pal_r[i] = i32::from(percent_to_byte(byte_to_percent(r)));
        pal_g[i] = i32::from(percent_to_byte(byte_to_percent(g)));
        pal_b[i] = i32::from(percent_to_byte(byte_to_percent(b)));
    }

    let mut lut = vec![NO_PIXEL; 32 * 32 * 32];
    let mut indices = vec![NO_PIXEL; width * height];

    // Padded by 1 on both ends to remove edge checks from the inner loop.
    let mut cur_err = vec![[0i32; 3]; width + 2];
    let mut nxt_err = vec![[0i32; 3]; width + 2];

    for y in 0..height {
        nxt_err.fill([0, 0, 0]);
        let row_base = y * width;

        for x in 0..width {
            let off = (row_base + x) * 4;
            if rgba[off + 3] < 128 {
                continue;
            }

            let e = cur_err[x + 1];
            let r = (i32::from(rgba[off]) + (e[0] >> 7)).clamp(0, 255);
            let g = (i32::from(rgba[off + 1]) + (e[1] >> 7)).clamp(0, 255);
            let b = (i32::from(rgba[off + 2]) + (e[2] >> 7)).clamp(0, 255);

            let bin =
                (((r >> 3) as usize) << 10) | (((g >> 3) as usize) << 5) | ((b >> 3) as usize);
            let mut best = lut[bin];
            if best == NO_PIXEL {
                let cr = (r & !7) + 4;
                let cg = (g & !7) + 4;
                let cb = (b & !7) + 4;
                let mut best_dist = i32::MAX;
                let mut best_i = 0usize;
                for i in 0..pal_len {
                    let dr = cr - pal_r[i];
                    let dg = cg - pal_g[i];
                    let db = cb - pal_b[i];
                    let d = dr * dr + dg * dg + db * db;
                    if d < best_dist {
                        best_dist = d;
                        best_i = i;
                    }
                }
                best = best_i as u16;
                lut[bin] = best;
            }

            let idx = best as usize;
            indices[row_base + x] = best;

            // Floyd-Steinberg with 7/8 strength (sum of weights = 7/8 = 112/128:
            // right 49, bottom-left 21, bottom 35, bottom-right 7).
            let er = r - pal_r[idx];
            let eg = g - pal_g[idx];
            let eb = b - pal_b[idx];

            cur_err[x + 2][0] += er * 49;
            cur_err[x + 2][1] += eg * 49;
            cur_err[x + 2][2] += eb * 49;

            nxt_err[x][0] += er * 21;
            nxt_err[x][1] += eg * 21;
            nxt_err[x][2] += eb * 21;

            nxt_err[x + 1][0] += er * 35;
            nxt_err[x + 1][1] += eg * 35;
            nxt_err[x + 1][2] += eb * 35;

            nxt_err[x + 2][0] += er * 7;
            nxt_err[x + 2][1] += eg * 7;
            nxt_err[x + 2][2] += eb * 7;
        }

        std::mem::swap(&mut cur_err, &mut nxt_err);
    }

    indices
}

fn emit_bands(
    out: &mut String,
    width: usize,
    height: usize,
    palette_len: usize,
    pixel_color: impl Fn(usize, usize) -> Option<usize>,
) {
    let bands = height.div_ceil(6);
    let mut sixels = vec![0u8; palette_len * width];
    let mut min_x = [usize::MAX; MAX_COLORS];
    let mut max_x = [0usize; MAX_COLORS];
    let mut used = Vec::with_capacity(palette_len);

    for band in 0..bands {
        let y0 = band * 6;
        let y_max = (y0 + 6).min(height);

        // Clear only the spans written by the previous band.
        for &c in &used {
            let base = c * width;
            sixels[base + min_x[c]..=base + max_x[c]].fill(0);
            min_x[c] = usize::MAX;
            max_x[c] = 0;
        }
        used.clear();

        for y in y0..y_max {
            let bit = 1u8 << (y - y0);
            for x in 0..width {
                if let Some(c) = pixel_color(y, x) {
                    if min_x[c] == usize::MAX {
                        used.push(c);
                        min_x[c] = x;
                        max_x[c] = x;
                    } else {
                        if x < min_x[c] {
                            min_x[c] = x;
                        }
                        if x > max_x[c] {
                            max_x[c] = x;
                        }
                    }
                    sixels[c * width + x] |= bit;
                }
            }
        }

        used.sort_unstable();

        for (i, &c) in used.iter().enumerate() {
            if i > 0 {
                out.push('$');
            }
            out.push('#');
            push_usize(out, c);

            let start = min_x[c];
            let end = max_x[c] + 1;
            if start > 0 {
                push_rle(out, 0, start);
            }

            let row = &sixels[c * width + start..c * width + end];
            let mut pos = 0;
            while pos < row.len() {
                let bits = row[pos];
                let mut run = 1;
                while pos + run < row.len() && row[pos + run] == bits {
                    run += 1;
                }
                push_rle(out, bits, run);
                pos += run;
            }
        }

        if band + 1 < bands {
            out.push('-');
        }
    }
}

#[inline]
fn push_rle(out: &mut String, bits: u8, mut run: usize) {
    let ch = char::from(63 + bits);
    while run > 0 {
        let chunk = run.min(MAX_RLE_RUN);
        if chunk > 3 {
            out.push('!');
            push_usize(out, chunk);
            out.push(ch);
        } else {
            for _ in 0..chunk {
                out.push(ch);
            }
        }
        run -= chunk;
    }
}

#[inline]
fn push_usize(out: &mut String, mut n: usize) {
    if n == 0 {
        out.push('0');
        return;
    }
    let mut digits = [0u8; 20];
    let mut i = digits.len();
    while n > 0 {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    for &b in &digits[i..] {
        out.push(char::from(b));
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
    fn encodes_valid_sixel_header_dimensions_and_determinism() {
        let mut rgba = Vec::with_capacity(64 * 24 * 4);
        for y in 0..24u32 {
            for x in 0..64u32 {
                rgba.extend_from_slice(&[(x * 4) as u8, (y * 10) as u8, ((x + y) * 3) as u8, 255]);
            }
        }
        let a = encode_rgba(&rgba, 64, 24);
        let b = encode_rgba(&rgba, 64, 24);
        assert_eq!(a, b, "sixel encoding must be deterministic");
        assert!(a.starts_with("\x1bP9;1;0q\"1;1;64;24"));
        assert!(a.ends_with("\x1b\\"));
    }

    #[test]
    fn transparent_image_emits_no_drawn_sixels() {
        let rgba = vec![255, 0, 0, 0, 0, 255, 0, 127];
        let s = encode_rgba(&rgba, 2, 1);
        assert_eq!(s, "\x1bP9;1;0q\"1;1;2;1\x1b\\");
    }

    /// Minimal test-only Sixel decoder to verify round-trip dimensions,
    /// transparency, and colour fidelity without depending on `icy_sixel`.
    fn decode_sixel_test(sixel: &str) -> (usize, usize, Vec<[u8; 4]>) {
        let bytes = sixel.as_bytes();
        assert!(bytes.starts_with(b"\x1bP9;1;0q"), "missing DCS header");
        assert!(bytes.ends_with(b"\x1b\\"), "missing ST terminator");
        let body = &bytes[8..bytes.len() - 2];

        let mut i = 0usize;
        let read_num = |i: &mut usize| -> usize {
            let mut n = 0usize;
            while *i < body.len() && body[*i].is_ascii_digit() {
                n = n * 10 + usize::from(body[*i] - b'0');
                *i += 1;
            }
            n
        };

        // Raster attributes: "Pan;Pad;Ph;Pv
        assert_eq!(body[i], b'"');
        i += 1;
        let _pad = read_num(&mut i);
        assert_eq!(body[i], b';');
        i += 1;
        let _pan = read_num(&mut i);
        assert_eq!(body[i], b';');
        i += 1;
        let w = read_num(&mut i);
        assert_eq!(body[i], b';');
        i += 1;
        let h = read_num(&mut i);

        let mut palette = [[0u8; 3]; 256];
        let mut pixels = vec![[0u8, 0, 0, 0]; w * h];
        let mut color = 0usize;
        let mut x = 0usize;
        let mut y = 0usize;

        while i < body.len() {
            match body[i] {
                b'#' => {
                    i += 1;
                    color = read_num(&mut i);
                    if i < body.len() && body[i] == b';' {
                        i += 1;
                        let mode = read_num(&mut i);
                        assert_eq!(mode, 2);
                        assert_eq!(body[i], b';');
                        i += 1;
                        let r = read_num(&mut i);
                        assert_eq!(body[i], b';');
                        i += 1;
                        let g = read_num(&mut i);
                        assert_eq!(body[i], b';');
                        i += 1;
                        let b = read_num(&mut i);
                        palette[color] = [
                            percent_to_byte(r as u8),
                            percent_to_byte(g as u8),
                            percent_to_byte(b as u8),
                        ];
                    }
                }
                b'!' => {
                    i += 1;
                    let count = read_num(&mut i);
                    let bits = body[i] - 63;
                    i += 1;
                    for _ in 0..count {
                        for row in 0..6 {
                            if (bits & (1 << row)) != 0 && y + row < h && x < w {
                                let [r, g, b] = palette[color];
                                pixels[(y + row) * w + x] = [r, g, b, 255];
                            }
                        }
                        x += 1;
                    }
                }
                b'$' => {
                    x = 0;
                    i += 1;
                }
                b'-' => {
                    x = 0;
                    y += 6;
                    i += 1;
                }
                b'?'..=b'~' => {
                    let bits = body[i] - 63;
                    i += 1;
                    for row in 0..6 {
                        if (bits & (1 << row)) != 0 && y + row < h && x < w {
                            let [r, g, b] = palette[color];
                            pixels[(y + row) * w + x] = [r, g, b, 255];
                        }
                    }
                    x += 1;
                }
                other => panic!("unexpected sixel byte {other:?} at {i}"),
            }
        }
        (w, h, pixels)
    }

    #[test]
    fn round_trip_exact_and_quantized_images_preserve_size_alpha_and_colour() {
        // 1. Exact-palette image with mixed transparency and odd dimensions (13x11).
        let (w, h) = (13, 11);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                if (x + y) % 3 == 0 {
                    rgba.extend_from_slice(&[200, 10, 10, 127]); // transparent
                } else {
                    rgba.extend_from_slice(&[50, 180, 90, 128]); // opaque
                }
            }
        }
        let enc = encode_rgba(&rgba, w, h);
        let (dw, dh, dec) = decode_sixel_test(&enc);
        assert_eq!((dw, dh), (w, h));
        for (src, dst) in rgba.as_chunks::<4>().0.iter().zip(&dec) {
            if src[3] < 128 {
                assert_eq!(dst[3], 0);
            } else {
                assert_eq!(dst[3], 255);
                for c in 0..3 {
                    assert!(i32::from(src[c]).abs_diff(i32::from(dst[c])) <= 2);
                }
            }
        }

        // 2. Smooth gradient (>256 colours) exercises Wu quantizer + dithering.
        let (gw, gh) = (64, 48);
        let mut grad = Vec::with_capacity(gw * gh * 4);
        for y in 0..gh {
            for x in 0..gw {
                grad.extend_from_slice(&[(x * 4) as u8, (y * 5) as u8, ((x + y) * 2) as u8, 255]);
            }
        }
        let genc = encode_rgba(&grad, gw, gh);
        let (dw, dh, dec) = decode_sixel_test(&genc);
        assert_eq!((dw, dh), (gw, gh));
        let mut total_err = 0u64;
        for (src, dst) in grad.as_chunks::<4>().0.iter().zip(&dec) {
            assert_eq!(dst[3], 255);
            for c in 0..3 {
                total_err += u64::from(src[c].abs_diff(dst[c]));
            }
        }
        let mae = total_err as f64 / (gw * gh * 3) as f64;
        assert!(mae < 8.0, "gradient MAE too high: {mae:.2}");
    }

    #[test]
    fn stateful_sixel_renders_and_wraps_tmux() {
        let img: DynamicImage = ImageBuffer::from_pixel(16, 16, Rgba([20u8, 140, 220, 255])).into();
        let mut picker = Picker::from_fontsize(FontSize::new(8, 16));
        picker.set_protocol_type(ProtocolType::Sixel);
        picker.set_tmux(true);
        let mut proto = picker.new_resize_protocol(img);

        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        StatefulImage::new().render(area, &mut buf, &mut proto);

        let sym = buf.cell((0, 0)).unwrap().symbol();
        assert!(sym.starts_with("\x1bPtmux;\x1b\x1b[2X\x1b\x1bP9;1;0q\"1;1;16;16"));
        assert!(sym.ends_with("\x1b\x1b\\\x1b\\"));
        assert_eq!(buf.cell((1, 0)).unwrap().diff_option, CellDiffOption::Skip);
    }
}
