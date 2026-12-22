use std::mem::size_of;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::LPARAM;
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;

use super::super::decode::decode;
use super::paint::bitmap_info;
use super::{drawn_size, outer_size, point_of, within_half_screen, zoom_key};
use crate::platform::image::pan;
use crate::platform::raster::Decoded;

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join("image")
        .join(name)
}

/// The two ends of the range that matter: an odd, tiny image where a
/// stride mistake is most likely, and the one a person looks at.
const CASES: [(&str, u32, u32); 2] = [("odd.png", 7, 5), ("panel.png", 320, 200)];

#[test]
fn the_header_describes_the_buffer_it_is_given() {
    for (name, width, height) in CASES {
        let image = decode(&sample(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        let header = bitmap_info(&image).bmiHeader;

        assert_eq!(header.biSize as usize, size_of::<BITMAPINFOHEADER>());
        assert_eq!(header.biWidth, width as i32, "{name}: width");
        assert_eq!(
            header.biHeight,
            -(height as i32),
            "{name}: a positive height means GDI reads the buffer upside down"
        );
        assert_eq!(header.biPlanes, 1, "{name}");
        assert_eq!(header.biBitCount, 32, "{name}: WIC hands over PBGRA");

        // What GDI will actually read: `abs(biHeight)` rows of
        // `width * 4` bytes. A buffer of any other length means the
        // header and the pixels have drifted apart, which is the one
        // bug this pairing is here to catch.
        assert_eq!(
            image.pixels.len(),
            (width * height * 4) as usize,
            "{name}: the buffer is not the size the header describes"
        );
    }
}

#[test]
fn the_window_is_bigger_than_the_picture_it_shows() {
    // `CreateWindowExW` takes an outer rectangle. Passing the image's
    // own size through would leave the client area smaller than the
    // picture and silently clip its bottom and right edge — a bug that
    // looks like a rendering problem rather than a sizing one.
    let image = decode(&sample("odd.png")).expect("the sample decodes");
    let (width, height) = outer_size(&image, false).expect("the frame can be measured");

    assert!(
        width > 7,
        "the horizontal frame was not accounted for: {width}"
    );
    assert!(
        height > 5,
        "the vertical frame was not accounted for: {height}"
    );
}

#[test]
fn a_window_bigger_than_half_the_screen_comes_down_to_it() {
    // The report behind the cap: a picture larger than the display asked
    // for a window larger than the display, and half of both was off the
    // screen where no drag could reach it (§12's console shares that
    // screen, which is where "half" comes from).
    assert_eq!(
        within_half_screen((7680, 4320), (2560, 1440)),
        (1280, 720),
        "an 8K picture on a full-HD screen"
    );

    // One axis at a time: too tall but perfectly short enough stays
    // exactly as wide as it asked to be.
    assert_eq!(within_half_screen((900, 5000), (2560, 1440)), (900, 720));

    // Already inside the limit — every picture a person opens on a
    // normal screen — is left alone: the cap is a ceiling, not a resize.
    assert_eq!(within_half_screen((320, 200), (2560, 1440)), (320, 200));

    // A screen that reports nothing must not turn into a window that
    // shows nothing (§23): the direction to fail in is "as before".
    assert_eq!(within_half_screen((640, 480), (0, 0)), (640, 480));
}

#[test]
fn zooming_scales_the_destination_and_leaves_the_source_alone() {
    // The whole of what a zoom is: the destination rectangle moves and
    // the source stays the whole image, so nothing is cropped before GDI
    // sees it — cropping at the client edge is panning's rule to decide
    // (M5), and this test is about neither.
    let image = decode(&sample("odd.png")).expect("the sample decodes");

    assert_eq!(
        drawn_size(&image, 1.0),
        (7, 5),
        "the default level has to be M3's behaviour exactly"
    );
    assert_eq!(
        drawn_size(&image, 0.25),
        (2, 1),
        "7*0.25 rounds to 2, 5*0.25 rounds to 1"
    );
    assert_eq!(drawn_size(&image, 4.0), (28, 20));
}

#[test]
fn the_limit_the_rule_allows_is_where_the_picture_edge_lands() {
    // Two halves that have to agree: `pan::clamp` decides how far the
    // origin may travel, and `drawn_size` is what produced the content
    // size it is handed. If they ever disagree about that size, the
    // limit either stops short — a strip of picture nobody can reach —
    // or runs past it and shows background behind the edge.
    //
    // At the default level of the larger sample: 320x200 of picture in a
    // 40x30 window, so 280x170 of travel.
    let image = decode(&sample("panel.png")).expect("the sample decodes");
    let content = drawn_size(&image, 1.0);
    let viewport = (40, 30);

    assert_eq!(content, (320, 200), "the sample's own size at 1:1");

    let origin = pan::clamp((-10_000, -10_000), content, viewport);

    assert_eq!(
        origin,
        (viewport.0 - content.0, viewport.1 - content.1),
        "the far edge of the picture has to land exactly on the far edge of the window"
    );
    assert_eq!(origin.0 + content.0, viewport.0, "x: edge meets edge");
    assert_eq!(origin.1 + content.1, viewport.1, "y: edge meets edge");
}

#[test]
fn zoom_keys_move_one_wheel_detent_and_leave_other_keys_alone() {
    // Main row and numeric keypad, by their documented virtual-key codes.
    assert_eq!([0xBB, 0x6B].map(zoom_key), [Some(120); 2]);
    assert_eq!([0xBD, 0x6D].map(zoom_key), [Some(-120); 2]);
    for key in [b'F', b'1', b'0', 0x1B, 0x25, 0x27].map(u16::from) {
        assert_eq!(zoom_key(key), None, "{key:#x}");
    }
}

#[test]
fn a_mouse_message_carries_signed_client_coordinates() {
    // Both halves of `lparam` are signed 16-bit positions, and getting
    // the packing wrong is invisible until someone drags left of the
    // origin: read as unsigned, -5 becomes 65531 and the picture jumps
    // off the right-hand side of the screen.
    let pack = |x: i16, y: i16| LPARAM((x as u16 as isize) | ((y as u16 as isize) << 16));

    assert_eq!(point_of(pack(0, 0)), (0, 0));
    assert_eq!(point_of(pack(300, 200)), (300, 200));
    assert_eq!(
        point_of(pack(-5, -7)),
        (-5, -7),
        "up and to the left of the client origin stays negative"
    );
    assert_eq!(point_of(pack(7, -1)), (7, -1));
}

#[test]
fn a_scale_that_would_draw_nothing_still_draws_one_pixel() {
    // Rounding a small side at the smallest level reaches zero, and
    // asking GDI for a zero-wide rectangle is asking for a picture that
    // never appears — with no error to say so.
    let tiny = Decoded {
        width: 1,
        height: 1,
        pixels: vec![0, 0, 0, 255],
    };

    assert_eq!(drawn_size(&tiny, 0.25), (1, 1));
}

#[test]
fn a_scale_beyond_a_device_coordinate_stops_at_the_largest_one() {
    // The dimensions came from a file and the scale from wheel input, so
    // a huge image at four times size would ask for coordinates an `i32`
    // device position cannot hold. No panic, and no wrap into a negative
    // rectangle either (§23).
    let huge = Decoded {
        width: u32::MAX / 4,
        height: u32::MAX / 4,
        pixels: Vec::new(),
    };

    assert_eq!(drawn_size(&huge, 4.0), (i32::MAX, i32::MAX));
}
