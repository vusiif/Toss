//! GDI painting for the software player's visible frame.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, DIB_RGB_COLORS, FillRect, GetDC,
    GetStockObject, HALFTONE, HBRUSH, HDC, RGBQUAD, ReleaseDC, SRCCOPY, SetBrushOrgEx,
    SetStretchBltMode, StretchDIBits,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use super::SoftwareState;

/// Draw the current picture now, drawing straight to the window's DC.
///
/// Deliberately *not* `InvalidateRect` + `UpdateWindow`: the latter sends a
/// `WM_PAINT` synchronously, re-entering the window procedure while the
/// caller holds a mutable borrow of the state. Drawing here re-enters
/// nothing, so the visible picture is exactly the one the clock has reached —
/// never the decoded-ahead one in `pending`.
pub(super) fn present(state: &SoftwareState, window: HWND) {
    if !state.visible_valid || state.visible.pixels().is_empty() {
        return;
    }

    // SAFETY: `window` is live for this call; `GetDC` returns a DC the paired
    // `ReleaseDC` gives back, and `render` only reads `state`.
    unsafe {
        let dc = GetDC(Some(window));
        if !dc.is_invalid() {
            render(state, window, dc);
            let _ = ReleaseDC(Some(window), dc);
        }
    }
}

/// Paint the *visible* buffer into `dc`, letterboxed, over a black client.
pub(super) fn render(state: &SoftwareState, window: HWND, dc: HDC) {
    let mut client = RECT::default();
    // SAFETY: writable out-storage; the window is live for this message.
    unsafe {
        let _ = GetClientRect(window, &mut client);
    }

    let frame_width = state.visible.width as i32;
    let frame_height = state.visible.height as i32;
    if !state.visible_valid
        || state.visible.pixels().is_empty()
        || frame_width <= 0
        || frame_height <= 0
    {
        // SAFETY: The paint DC and stock brush are valid during this call.
        unsafe {
            let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            let _ = FillRect(dc, &client, black);
        }
        return;
    }

    let client_width = client.right - client.left;
    let client_height = client.bottom - client.top;
    if client_width <= 0 || client_height <= 0 {
        return;
    }

    // Aspect-preserving fit, centred: the largest rectangle of the frame's
    // shape that fits the client, with black bars where it does not.
    let scale = f64::min(
        f64::from(client_width) / f64::from(frame_width),
        f64::from(client_height) / f64::from(frame_height),
    );
    let draw_width = ((f64::from(frame_width) * scale).round() as i32).max(1);
    let draw_height = ((f64::from(frame_height) * scale).round() as i32).max(1);
    let x = client.left + (client_width - draw_width) / 2;
    let y = client.top + (client_height - draw_height) / 2;

    let info = bitmap_info(state.visible.width, state.visible.height);

    // SAFETY: `dc` came from `BeginPaint` or `GetDC` on this window and stays
    // valid for the call; `info` describes `pixels`, which stays borrowed from
    // the state; `StretchDIBits` reads the buffer during the call and keeps
    // no pointer.
    unsafe {
        // Averaging only when shrinking: enlarging has no samples to drop,
        // and the viewer's lesson is that HALFTONE smears an enlarged edge.
        if draw_width < frame_width || draw_height < frame_height {
            let _ = SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
        }
        let _ = StretchDIBits(
            dc,
            x,
            y,
            draw_width,
            draw_height,
            0,
            0,
            frame_width,
            frame_height,
            Some(state.visible.pixels().as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        // Clear only the letterbox margins so the visible picture is never
        // erased between frames. The margins can change after a resize.
        let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
        for (left, top, right, bottom) in [
            (client.left, client.top, client.right, y),
            (client.left, y + draw_height, client.right, client.bottom),
            (client.left, y, x, y + draw_height),
            (x + draw_width, y, client.right, y + draw_height),
        ] {
            if left < right && top < bottom {
                let _ = FillRect(
                    dc,
                    &RECT {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    black,
                );
            }
        }
    }
}

/// The `BITMAPINFO` describing a BGRA8 buffer to GDI.
///
/// The negative height means top-down, the order swscale writes and GDI
/// would otherwise flip. Same header the viewer asserts directly.
fn bitmap_info(width: u32, height: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            ..BITMAPINFOHEADER::default()
        },
        // 32-bit BI_RGB reads no colour table; one placeholder satisfies the
        // struct's shape and nothing consults it.
        bmiColors: [RGBQUAD::default()],
    }
}
