//! GDI drawing for the current image or PDF page.

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLOR_WINDOW, DIB_RGB_COLORS, FillRect, GetSysColorBrush,
    HALFTONE, HDC, RGBQUAD, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
};

use super::ViewerState;
use crate::platform::raster::Decoded;

/// Draw `state`'s pixels into `dc` at the current zoom and pan origin.
///
/// The *source* rectangle is always the whole image and the *destination* is
/// its scaled size starting at the origin — which is the whole of what
/// zooming and panning are here: GDI does the interpolation, Toss supplies
/// the zoom factor and the edges. Content past the client edge is clipped by the
/// device context, so an origin of zero is M3's picture exactly, and a
/// negative one is that same picture slid under the window's corner with
/// nothing but the frame of the window hiding what went past.
pub(super) fn render(state: &ViewerState, dc: HDC, client: (i32, i32)) {
    let image = &state.image;
    let source = (image.width as i32, image.height as i32);
    let destination = drawn_size(image, state.zoom);
    let info = bitmap_info(image);

    // Interpolate scaling in either direction; 100% preserves exact source pixels.
    if destination.0 != source.0 || destination.1 != source.1 {
        // SAFETY: `dc` came from the `BeginPaint` a line above and stays
        // valid until `EndPaint`; both calls only set state on it.
        // `SetStretchBltMode` answers with the previous mode and
        // `SetBrushOrgEx` with whether it worked — the device context is
        // discarded with `EndPaint`, so there is nothing to restore and
        // nowhere either answer needs to go.
        unsafe {
            let _ = SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
        }
    }

    // SAFETY: `dc` came from the `BeginPaint` a line above and stays valid
    // until `EndPaint`; `info` describes `pixels`, which live as long as
    // `state`, which lives as long as the loop; `StretchDIBits` reads the
    // buffer during the call and does not keep it.
    unsafe {
        // Zero means nothing was drawn. M4 has no recovery to attempt and no
        // way to report one that a person would see — the pixel probe is what
        // notices, and M7 gives this a real failure path rather than a
        // swallowed return code.
        let _ = StretchDIBits(
            dc,
            state.origin.0,
            state.origin.1,
            destination.0,
            destination.1,
            0,
            0,
            source.0,
            source.1,
            Some(image.pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
    let width = client.0.max(0);
    let height = client.1.max(0);
    let left = state.origin.0.clamp(0, width);
    let right = state.origin.0.saturating_add(destination.0).clamp(0, width);
    let top = state.origin.1.clamp(0, height);
    let bottom = state
        .origin
        .1
        .saturating_add(destination.1)
        .clamp(0, height);
    for rect in [
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: top,
        },
        RECT {
            left: 0,
            top: bottom,
            right: width,
            bottom: height,
        },
        RECT {
            left: 0,
            top,
            right: left,
            bottom,
        },
        RECT {
            left: right,
            top,
            right: width,
            bottom,
        },
    ] {
        if rect.right > rect.left && rect.bottom > rect.top {
            // SAFETY: the paint DC and rectangle are valid; the system owns the brush.
            unsafe {
                let _ = FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW));
            }
        }
    }
}

/// The size an image is drawn at, in client pixels.
///
/// Rounded, never zero and never past what an `i32` device coordinate holds:
/// the scale is a `f64` and the dimensions came from a file, so this is
/// arithmetic on numbers Toss did not choose (§23). `drawn_size(image, 1.0)`
/// is the image's own size — M3's behaviour, unchanged at the default level.
pub(super) fn drawn_size(image: &Decoded, scale: f64) -> (i32, i32) {
    let side = |length: u32| -> i32 {
        (f64::from(length) * scale)
            .round()
            .clamp(1.0, f64::from(i32::MAX)) as i32
    };

    (side(image.width), side(image.height))
}

/// The `BITMAPINFO` that describes `image`'s buffer to GDI.
///
/// Its own function because the header is the part where a wrong sign or a
/// wrong bit count produces a garbled picture with no error anywhere — so it
/// is asserted directly rather than inferred from a paint that appeared to
/// work.
pub(super) fn bitmap_info(image: &Decoded) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: image.width as i32,
            // Negative means top-down, which is the order WIC handed the
            // pixels over in. A positive height makes GDI read the buffer
            // from the bottom up, and the picture arrives flipped without
            // anything failing.
            biHeight: -(image.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            // Legal to leave zero for `BI_RGB`. The length that matters is
            // the buffer's, checked against these dimensions in the test
            // below rather than restated in the header.
            biSizeImage: 0,
            ..BITMAPINFOHEADER::default()
        },
        // 32-bit `BI_RGB` reads no colour table, so one placeholder entry
        // satisfies the struct's shape and nothing consults it.
        bmiColors: [RGBQUAD::default()],
    }
}
