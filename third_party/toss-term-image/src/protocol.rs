//! Terminal graphics protocol implementations and stateful resize cache.

use std::{fmt::Write, num::NonZeroU16};

use image::DynamicImage;
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::{Rect, Size},
};

use self::{halfblocks::Halfblocks, iterm2::Iterm2, kitty::StatefulKitty, sixel::Sixel};
use crate::{FontSize, fit_size, resize_fit, resize_halfblocks};

pub mod halfblocks;
pub mod iterm2;
pub mod kitty;
pub mod sixel;

pub(crate) const UNIT_WIDTH: CellDiffOption =
    CellDiffOption::ForcedWidth(NonZeroU16::new(1).unwrap());

pub(crate) enum StatefulProtocolInner {
    Halfblocks(Halfblocks),
    Sixel(Sixel),
    Kitty(StatefulKitty),
    Iterm2(Iterm2),
}

/// Stateful resizing image protocol backing [`crate::StatefulImage`].
pub struct StatefulProtocol {
    image: DynamicImage,
    font_size: FontSize,
    encoded_size: Option<Size>,
    inner: StatefulProtocolInner,
}

impl StatefulProtocol {
    pub(crate) fn new(
        image: DynamicImage,
        font_size: FontSize,
        inner: StatefulProtocolInner,
    ) -> Self {
        Self {
            image,
            font_size,
            encoded_size: None,
            inner,
        }
    }

    /// Cell dimensions this image occupies when fitted into `available`.
    pub fn size_for(&self, available: Size) -> Size {
        fit_size(&self.image, self.font_size, available)
    }

    /// Resizes and encodes if the fitted target size changed, then draws into `buf`.
    pub(crate) fn resize_encode_render(&mut self, area: Rect, buf: &mut Buffer) {
        let target = fit_size(&self.image, self.font_size, area.into());
        if target.width == 0 || target.height == 0 {
            return;
        }

        if self.encoded_size != Some(target) {
            let ok = match &mut self.inner {
                StatefulProtocolInner::Halfblocks(hb) => {
                    let Some(resized) = resize_halfblocks(&self.image, self.font_size, target)
                    else {
                        return;
                    };
                    hb.encode_grid(&resized, target);
                    true
                }
                StatefulProtocolInner::Sixel(sx) => {
                    let Some(resized) = resize_fit(&self.image, self.font_size, target) else {
                        return;
                    };
                    sx.resize_encode(&resized, target);
                    true
                }
                StatefulProtocolInner::Kitty(kt) => {
                    let Some(resized) = resize_fit(&self.image, self.font_size, target) else {
                        return;
                    };
                    kt.resize_encode(&resized, target);
                    true
                }
                StatefulProtocolInner::Iterm2(it) => {
                    let Some(resized) = resize_fit(&self.image, self.font_size, target) else {
                        return;
                    };
                    it.resize_encode(&resized, target)
                }
            };
            if ok {
                self.encoded_size = Some(target);
            } else {
                return;
            }
        }

        match &mut self.inner {
            StatefulProtocolInner::Halfblocks(hb) => hb.render(area, buf),
            StatefulProtocolInner::Sixel(sx) => sx.render(area, buf),
            StatefulProtocolInner::Kitty(kt) => kt.render(area, buf),
            StatefulProtocolInner::Iterm2(it) => it.render(area, buf),
        }
    }
}

/// Erases `width x height` cells with ECH + CUD + CUU so transparent pixels do
/// not show stale terminal characters behind skipped cells.
pub(crate) fn clear_area(data: &mut String, escape: &str, width: u16, height: u16) {
    if height == 1 {
        write!(data, "{escape}[{width}X").unwrap();
    } else {
        for _ in 0..height {
            write!(data, "{escape}[{width}X{escape}[1B").unwrap();
        }
        write!(data, "{escape}[{height}A").unwrap();
    }
}
