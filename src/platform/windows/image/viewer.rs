//! The window, its state and its message loop.
//!
//! M1 built the window and M2 could decode; this is the first milestone that
//! puts pixels on screen. What the window procedure touches is a borrow of
//! [`ViewerState`], never its owner — the ownership story is in one place
//! below, because a `HWND` slot is exactly where a double free would hide.

mod paint;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, EndPaint, GetSysColorBrush, InvalidateRect, PAINTSTRUCT,
    ScreenToClient, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_ADD, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_PRIOR, VK_RIGHT, VK_SUBTRACT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, IDC_ARROW, IDC_HAND, IsWindow, LoadCursorW, MSG, PostQuitMessage,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, WM_CAPTURECHANGED, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SIZE, WNDCLASS_STYLES, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, w};

use self::paint::{drawn_size, render};
use crate::core::error::TossError;
use crate::platform::image::{ViewRequest, pan, zoom};
use crate::platform::raster::{Decoded, Source, ViewerConsole};

/// Class name for every window this process creates.
const CLASS_NAME: PCWSTR = w!("TossImageViewer");

/// What belongs to *this* window.
///
/// Owned by [`run`] on its stack; the `GWLP_USERDATA` slot holds an address
/// of that box and nothing more. Freeing it is `run`'s job on every path out,
/// which is what makes the three ways a window can end — creation refused,
/// the loop failing, the window closing — all reduce to "one box, one drop".
///
/// `zoom` is the scale selected from continuous wheel input or automatic fit
/// (`platform::image`). `origin` is the cursor
/// into the legal range Toss defines for panning; the range itself is a rule
/// and does not live here either. That is the split `IMAGE_VIEWER.md` §4
/// draws: the wheel and the mouse belong to this half, the levels and the
/// edges they move between do not.
struct ViewerState {
    image: Decoded,
    /// The source owns image order or PDF pages; the window keeps its cursor.
    source: Source,
    console: ViewerConsole,
    index: usize,
    zoom: f64,
    auto_fit: bool,
    /// Where the picture's top-left corner sits in client coordinates.
    /// Centered on axes that fit; the range it is allowed
    /// to reach is `pan::clamp`'s answer, not this struct's guess.
    origin: (i32, i32),
    /// Present only while the left button is held. The single source of truth
    /// for "a drag is happening": `SetCapture` is what makes the moves arrive,
    /// but this is what decides they mean anything.
    drag: Option<Drag>,
}

/// One drag in progress: where the button went down, and where the picture
/// was at that moment.
///
/// Both ends are kept rather than only the starting point, so a move is the
/// distance travelled added to where the drag *began*. Recomputing from the
/// previous message instead would drift by whatever the queue dropped
/// between two mouse moves — the picture would slip away from under the
/// cursor instead of staying pinned to it.
#[derive(Clone, Copy)]
struct Drag {
    at: (i32, i32),
    origin: (i32, i32),
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: The viewer owns this handle on the current thread. Detach
        // before destroying a window left open by the message loop.
        unsafe {
            if IsWindow(Some(self.0)).as_bool() {
                SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

/// Show `image` in a native window and run until it closes.
pub fn run(request: &ViewRequest, image: Decoded) -> Result<(), TossError> {
    run_source(Source::Images(request.images.clone()), request.index, image)
}

pub(super) fn run_source(source: Source, index: usize, image: Decoded) -> Result<(), TossError> {
    let console = ViewerConsole::open(&source, index, &image);
    // Before anything that could depend on it: the API only accepts the
    // setting ahead of first use, so it has to be first. A failure is not
    // fatal — a manifest may already have set it, and the window then simply
    // inherits whatever the process was given (IMAGE_VIEWER.md §2).
    //
    // SAFETY: the argument is a constant the system defines, and the returned
    // pointer is the previous context — deliberately dropped, because restoring
    // it would undo the setting for the rest of the process.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let instance = module()?;
    let title = HSTRING::from(source.title(index));

    register_class(instance)?;

    // The single allocation this viewer makes for its own bookkeeping. It
    // lives on this stack frame for the whole message loop, so every address
    // the window is later handed stays valid until nothing can read it.
    let mut state = Box::new(ViewerState {
        image,
        source,
        console,
        index,
        zoom: 1.0,
        auto_fit: true,
        origin: (0, 0),
        drag: None,
    });
    let (width, height) = outer_size(&state.image, state.source.preserve_initial_aspect())?;

    // SAFETY: the class is registered, the title outlives the call, and no
    // parameter here is a pointer the window keeps beyond creation — the
    // state is attached separately, below.
    let window = unsafe {
        CreateWindowExW(
            Default::default(),
            CLASS_NAME,
            &title,
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|err| super::failed("open a window", err))?;
    let _window_owner = Window(window);

    // Fit against the actual client area, including images needing <25%.
    resize_view(&mut state, window);

    // The window is told where the state lives *after* it exists, rather than
    // through creation data and `WM_NCCREATE`, because nothing that reads the
    // slot can run before this line: any message the system sent during
    // `CreateWindowExW` found an empty slot and fell through to the default
    // handling, and `ShowWindow` — the first call that can ask for a paint —
    // is next. One attachment point instead of two is one fewer place for the
    // two to disagree.
    //
    // SAFETY: `state` is a live box that outlives the loop below, and
    // `GWLP_USERDATA` is the slot Windows reserves for exactly this use.
    unsafe {
        SetWindowLongPtrW(
            window,
            GWLP_USERDATA,
            std::ptr::from_mut(&mut *state).expose_provenance() as isize,
        );
    }

    // SAFETY: `window` was just handed to us by the successful create above,
    // Show it, then take the foreground — and the focus that comes with it.
    //
    // `SW_SHOW` activates, but "activated" describes this window's own state,
    // not its place among every other top-level window on the screen. The
    // console this process was given is one of those windows: it existed
    // before this one did, and on the dropped-file path it is sitting exactly
    // where the picture should be. A viewer *behind* a terminal is the bug a
    // person reports and a `GetPixel` probe never sees (§8).
    //
    // The focus matters as much as the stacking. Arrow keys are delivered to
    // whichever window has focus, so a viewer that lost the foreground to its
    // own console would not only be hidden — it would be deaf, and the next
    // press of a direction key would go to the terminal instead.
    //
    // Windows grants the foreground to the process the user just interacted
    // with — dropping a file on it, pressing Enter at a prompt — and that is
    // how Toss arrives on every supported path, so the request is one the
    // system expects.
    //
    // SAFETY: `window` was handed over by the successful create above, so it
    // is live for these calls. `ShowWindow`'s BOOL reports the previous
    // visibility rather than success and `UpdateWindow`'s whether the window
    // was visible — neither is an outcome to act on — and while
    // `SetForegroundWindow` *does* answer whether the system granted the
    // request, a refusal here leaves the window exactly where `ShowWindow`
    // put it, which is the state this code was already written to accept.
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        let _ = UpdateWindow(window);
    }

    pump()
}

/// The current instance, as the `HINSTANCE` window creation wants.
fn module() -> Result<HINSTANCE, TossError> {
    // SAFETY: a null module name asks for the calling process, which always
    // has one.
    let module =
        unsafe { GetModuleHandleW(None) }.map_err(|err| super::failed("find itself", err))?;

    Ok(HINSTANCE(module.0))
}

/// Request a usable client area even for tiny Word icons. The outer frame is
/// still capped at half the screen. Image scale is selected separately by
/// `fit_factor`, which never enlarges a small source image automatically.
fn outer_size(image: &Decoded, preserve_aspect: bool) -> Result<(i32, i32), TossError> {
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: (image.width as i32).max(320),
        bottom: (image.height as i32).max(200),
    };

    // SAFETY: `frame` is writable storage the system fills in; the style and
    // extended style describe the window being created and there is no menu.
    unsafe { AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, false, Default::default()) }
        .map_err(|err| super::failed("size the window", err))?;

    if preserve_aspect {
        let decorations = (
            frame.right - frame.left - (image.width as i32).max(320),
            frame.bottom - frame.top - (image.height as i32).max(200),
        );
        let screen = screen_size();
        let limit = (
            if screen.0 > 0 {
                screen.0 / 2
            } else {
                frame.right - frame.left
            },
            if screen.1 > 0 {
                screen.1 / 2
            } else {
                frame.bottom - frame.top
            },
        );
        let client = crate::platform::pdf::initial_client_size(
            (image.width, image.height),
            limit,
            decorations,
        );
        return Ok((client.0 + decorations.0, client.1 + decorations.1));
    }
    Ok(within_half_screen(
        (frame.right - frame.left, frame.bottom - frame.top),
        screen_size(),
    ))
}

/// The primary screen's size, as this DPI-aware process measures it.
///
/// Set up before anything else in `run`, so these are physical pixels — the
/// same currency `CreateWindowExW` and the window procedure deal in.
fn screen_size() -> (i32, i32) {
    // SAFETY: both calls read a system metric and involve no pointers, no
    // handles and nothing that can be released by someone else.
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// Cap `size` at half of `screen`, one axis at a time.
///
/// One axis at a time because the two are independent questions — a picture
/// can be far too wide and perfectly short enough — and because that is the
/// same way panning decides how far it may travel.
///
/// A screen that reports nothing — a session with no display attached, where
/// the metrics come back zero — must not produce a zero-sized window, so a
/// cap that is not positive leaves the size exactly as it was. The direction
/// to fail in is "as before", never "invisible" (§23).
fn within_half_screen(size: (i32, i32), screen: (i32, i32)) -> (i32, i32) {
    let cap = (screen.0 / 2, screen.1 / 2);

    (
        if cap.0 > 0 { size.0.min(cap.0) } else { size.0 },
        if cap.1 > 0 { size.1.min(cap.1) } else { size.1 },
    )
}

/// Install the window procedure under `CLASS_NAME`.
///
/// The cursor is the system arrow rather than a null handle, because a window
/// that reports "no idea what the mouse is doing over me" is a window people
/// think has frozen.
fn register_class(instance: HINSTANCE) -> Result<(), TossError> {
    // A Word reading session can open and close this viewer repeatedly. The
    // class belongs to the process and remains registered after a window closes.
    static REGISTERED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    match REGISTERED
        .get_or_init(|| register_class_once(instance).map_err(|error| error.to_string()))
    {
        Ok(()) => Ok(()),
        Err(message) => Err(TossError::other(message.clone())),
    }
}

fn register_class_once(instance: HINSTANCE) -> Result<(), TossError> {
    // SAFETY: the system cursor is a shared, immortal handle; nothing here
    // owns it.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
        .map_err(|err| super::failed("load the arrow cursor", err))?;

    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(CS_HREDRAW.0 | CS_VREDRAW.0),
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: Default::default(),
        hCursor: cursor,
        // SAFETY: `GetSysColorBrush` only indexes a table the system owns and
        // documents as returning an immortal handle.
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszMenuName: PCWSTR::null(),
        lpszClassName: CLASS_NAME,
        hIconSm: Default::default(),
    };

    // SAFETY: every field above is initialised, `lpszClassName` and `hInstance`
    // outlive the call, and `lpfnWndProc` names a real function — the whole
    // point of building the struct here rather than assembling it elsewhere.
    let registered = unsafe { RegisterClassExW(&class) };

    // Zero on failure. The reason lives in the thread's last error, but a
    // class registration can only fail for reasons the process cannot act on
    // (§23: an understandable message rather than a silent zero).
    if registered == 0 {
        return Err(TossError::other(
            "image viewer could not register its window class",
        ));
    }

    Ok(())
}

/// Run until the window says it is gone.
///
/// `GetMessageW` answers with more than a truth value: positive for a message,
/// zero for `WM_QUIT`, negative for failure. Reading it as a boolean would
/// take the negative case as "keep going" and spin forever on an error.
fn pump() -> Result<(), TossError> {
    let mut message = MSG::default();

    loop {
        // SAFETY: `message` is valid writable storage for the call, and no
        // other message loop runs in this process.
        let arrived = unsafe { GetMessageW(&mut message, None, 0, 0) };

        if arrived.0 < 0 {
            return Err(TossError::other("image viewer lost its message queue"));
        }
        if arrived.0 == 0 {
            return Ok(());
        }

        // SAFETY: `message` holds a message `GetMessageW` just filled in and
        // the call does not retain it.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// The window procedure.
///
/// It borrows [`ViewerState`] through the `GWLP_USERDATA` slot and never
/// frees it — the slot is cleared when the window dies so nothing afterwards
/// can read a stale address, and the box itself is dropped by [`run`], once,
/// whether the window opened, failed to open or closed.
///
/// Each arm takes its own reference and lets go before anything that could
/// re-enter this procedure. `DefWindowProcW` is free to send messages back at
/// the same window, so a borrow held across it would be a second reference to
/// the same state — and with a mutable one, undefined behaviour.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the system calls this with a live window for the whole call,
    // neither plain parameter is dereferenced, and the slot read below only
    // ever holds an address `run` put there — `run` outlives every message
    // this procedure can be called for.
    unsafe {
        // The window is going away. Leave no address behind for a later
        // message to find; the state belongs to `run`, so this detaches
        // rather than releases.
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            return DefWindowProcW(window, message, wparam, lparam);
        }

        let slot = GetWindowLongPtrW(window, GWLP_USERDATA);

        match message {
            WM_PAINT if slot != 0 => {
                let mut paint = PAINTSTRUCT::default();

                // SAFETY: `paint` is writable storage the system fills in and
                // `BeginPaint`/`EndPaint` are called as a pair on the same
                // window, which is the whole of their contract.
                let dc = BeginPaint(window, &mut paint);
                // BeginPaint can send WM_ERASEBKGND. Read the slot after it.
                let slot = GetWindowLongPtrW(window, GWLP_USERDATA);
                if slot != 0 {
                    render(&*(slot as *const ViewerState), dc, client_size(window));
                }
                let _ = EndPaint(window, &paint);

                LRESULT(0)
            }

            WM_ERASEBKGND if slot != 0 => LRESULT(1),

            WM_SIZE if slot != 0 => {
                let state = &mut *(slot as *mut ViewerState);
                resize_view(state, window);
                let _ = InvalidateRect(Some(window), None, false);
                LRESULT(0)
            }

            WM_MOUSEWHEEL if slot != 0 => {
                let state = &mut *(slot as *mut ViewerState);

                // The wheel's distance is the *high* word of `wparam` and it
                // is signed: read the low half instead, or read the word as
                // unsigned, and a scroll down becomes a scroll up.
                let wheel = (wparam.0 >> 16) as u16 as i16;

                // The pixel under the cursor stays put (§13.9 of IMAGE_VIEWER.md).
                let cursor = client_point_of(window, lparam);
                zoom_by(state, window, wheel, cursor);

                LRESULT(0)
            }

            WM_SETCURSOR if slot != 0 => {
                let dragging = (*(slot as *const ViewerState)).drag.is_some();
                if dragging {
                    // IDC_HAND is a shared system cursor handle (§13.9 of IMAGE_VIEWER.md).
                    if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(hand));
                        return LRESULT(1);
                    }
                }

                DefWindowProcW(window, message, wparam, lparam)
            }

            WM_LBUTTONDOWN if slot != 0 => {
                let state = &mut *(slot as *mut ViewerState);

                // Both halves are read now rather than at the first move: a
                // drag is measured from where the button went down, so a
                // queue that coalesces the first few moves cannot lose them.
                state.drag = Some(Drag {
                    at: point_of(lparam),
                    origin: state.origin,
                });

                // Switch cursor immediately to hand upon drag start.
                if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(hand));
                }

                // The mouse is captured so the moves — and the release —
                // keep arriving even when the cursor leaves the window. That
                // is the whole difference between a drag that follows the
                // picture past the edge and one that silently stops at it.
                //
                // SAFETY: `window` is the window this message was delivered
                // to, so it is live; the return is the window that held the
                // mouse before this call, which nothing here has a use for.
                let _ = SetCapture(window);

                LRESULT(0)
            }

            WM_MOUSEMOVE if slot != 0 => {
                let state = &mut *(slot as *mut ViewerState);

                // Not every move is a drag — the mouse also just travels
                // over the window — and a move without a button held has
                // nothing to add to the origin.
                let Some(drag) = state.drag else {
                    return LRESULT(0);
                };

                let cursor = point_of(lparam);
                let delta = (cursor.0 - drag.at.0, cursor.1 - drag.at.1);
                let content = drawn_size(&state.image, state.zoom);
                let next = pan::positioned(
                    pan::dragged(drag.origin, delta, content, client_size(window)),
                    content,
                    client_size(window),
                );

                if next != state.origin {
                    state.origin = next;

                    // SAFETY: the window is live and a null rectangle means
                    // the whole client area, which is what a drag can touch
                    // anywhere.
                    //
                    // Image and uncovered borders are painted together without
                    // blanking the client area before each mouse move.
                    let _ = InvalidateRect(Some(window), None, false);
                }

                LRESULT(0)
            }

            WM_LBUTTONUP if slot != 0 => {
                let state = &mut *(slot as *mut ViewerState);
                state.drag = None;

                // Restore arrow cursor when dragging ends.
                if let Ok(arrow) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(Some(arrow));
                }

                // SAFETY: this releases whatever the calling thread has
                // captured — the same thread the `SetCapture` above runs
                // on — and releasing a mouse nobody holds is a documented
                // no-op rather than an error.
                let _ = ReleaseCapture();

                LRESULT(0)
            }

            WM_CAPTURECHANGED if slot != 0 => {
                // The mouse was taken away — another window, a modal dialog,
                // the system on Alt+Tab. The drag is over whether or not a
                // button-up ever arrives, and leaving the state set would
                // make the *next* move over this window drag the picture
                // with no button held at all.
                let state = &mut *(slot as *mut ViewerState);
                state.drag = None;

                // Restore arrow cursor when capture is lost.
                if let Ok(arrow) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(Some(arrow));
                }

                LRESULT(0)
            }

            WM_KEYDOWN if slot != 0 => {
                // Supported shortcuts:
                // Left/Right: previous/next image
                // Esc: close viewer
                // + / -: zoom around the middle of the window
                // F: fit-to-window
                // 1: actual size (100%)
                let title = match u16::try_from(wparam.0) {
                    Ok(key) if key == VK_RIGHT.0 || key == VK_NEXT.0 => {
                        browse(&mut *(slot as *mut ViewerState), window, true)
                    }
                    Ok(key) if key == VK_LEFT.0 || key == VK_PRIOR.0 => {
                        browse(&mut *(slot as *mut ViewerState), window, false)
                    }
                    Ok(key) if key == VK_ESCAPE.0 => {
                        let _ = DestroyWindow(window);
                        None
                    }
                    Ok(key) if key == b'F' as u16 => {
                        fit_to_window(&mut *(slot as *mut ViewerState), window);
                        None
                    }
                    Ok(key) if key == b'1' as u16 => {
                        actual_size(&mut *(slot as *mut ViewerState), window);
                        None
                    }
                    Ok(key) if let Some(delta) = zoom_key(key) => {
                        let (width, height) = client_size(window);
                        let middle = (width / 2, height / 2);
                        zoom_by(&mut *(slot as *mut ViewerState), window, delta, middle);
                        None
                    }
                    _ => return DefWindowProcW(window, message, wparam, lparam),
                };
                if let Some(title) = title {
                    let _ = SetWindowTextW(window, &title);
                    let _ = InvalidateRect(Some(window), None, false);
                }

                LRESULT(0)
            }

            WM_DESTROY if slot != 0 => {
                PostQuitMessage(0);
                LRESULT(0)
            }

            // `WM_CLOSE` — the title-bar cross, Alt+F4 — is deliberately left
            // to `DefWindowProcW`, which turns it into a destroy, which posts
            // the `WM_DESTROY` handled above. Repeating that chain by hand
            // would be the same rule written twice.
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

/// Recompute automatic fit on resize; preserve manual zoom and bounded pan.
fn resize_view(state: &mut ViewerState, window: HWND) {
    let client = client_size(window);
    if client.0 <= 0 || client.1 <= 0 {
        return;
    }
    (state.zoom, state.origin) = zoom::resized(
        (state.image.width, state.image.height),
        client,
        state.zoom,
        state.origin,
        state.auto_fit,
    );
    state.drag = None;
}

/// The wheel movement a zoom key stands for: one detent in or out.
///
/// The main-row keys are matched by position, so `=` zooms in without Shift.
fn zoom_key(key: u16) -> Option<i16> {
    if key == VK_OEM_PLUS.0 || key == VK_ADD.0 {
        Some(120)
    } else if key == VK_OEM_MINUS.0 || key == VK_SUBTRACT.0 {
        Some(-120)
    } else {
        None
    }
}

/// Zoom by `delta` wheel units, keeping the image pixel at `anchor` (client
/// coordinates) in place as far as the pan limits allow.
fn zoom_by(state: &mut ViewerState, window: HWND, delta: i16, anchor: (i32, i32)) {
    let client = client_size(window);
    let fit = zoom::fit_factor((state.image.width, state.image.height), client);
    let next = zoom::wheel_factor(state.zoom, delta, fit);
    if next == state.zoom {
        return;
    }
    let target = zoom::anchor_origin(state.origin, anchor, state.zoom, next);
    state.origin = pan::positioned(target, drawn_size(&state.image, next), client);
    state.zoom = next;
    state.auto_fit = false;
    // Zooming ends any drag measured at the old scale.
    state.drag = None;
    // SAFETY: the window is live; a null rectangle means the whole client
    // area, which is what a zoom changes.
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

/// Restore automatic fit, including subsequent window resizes.
fn fit_to_window(state: &mut ViewerState, window: HWND) {
    state.auto_fit = true;
    resize_view(state, window);
    // SAFETY: the window is live; the paint handler covers the whole client area.
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

/// Reset zoom to 100% (actual size) at the top-left origin.
fn actual_size(state: &mut ViewerState, window: HWND) {
    state.auto_fit = false;
    if state.zoom != 1.0 || state.origin != (0, 0) || state.drag.is_some() {
        state.zoom = 1.0;
        state.origin = pan::positioned((0, 0), drawn_size(&state.image, 1.0), client_size(window));
        state.drag = None;
        // SAFETY: live window
        unsafe {
            let _ = InvalidateRect(Some(window), None, false);
        }
    }
}

/// Move the viewer to the image beside this one, in `forward`'s direction.
///
/// Everything that changes together changes here: the index, the pixels, the
/// zoom level, the pan origin and the title. They are one
/// step rather than six because they are one *change of subject* — a viewer
/// showing the previous picture with the current picture's zoom, origin and
/// title would be showing a mixture of two images.
///
/// The source owns navigation: directory images can skip unreadable entries;
/// PDF pages stop at document ends and report a failed adjacent page without
/// skipping it. Pixels, page number and title change only after success.
fn browse(state: &mut ViewerState, window: HWND, forward: bool) -> Option<HSTRING> {
    let (index, image) = match state
        .source
        .adjacent(state.index, forward, super::decode::decode)
    {
        Ok(Some(next)) => next,
        Ok(None) => return None,
        Err(err) => {
            // Keep the current page and its title when the requested page fails.
            state
                .console
                .navigation_error(&err, &state.source, state.index, &state.image);
            return None;
        }
    };
    state.index = index;
    state.image = image;
    state.zoom = 1.0;
    state.origin = (0, 0);
    state.drag = None;

    // Browsing keeps the user's viewport; the next image/page adapts to it.
    state.auto_fit = true;
    resize_view(state, window);

    state
        .console
        .update(&state.source, state.index, &state.image);
    Some(HSTRING::from(state.source.title(state.index)))
}

/// The client-space point a mouse message carries in `lparam`.
///
/// The coordinates travel in the low half as an x and the next half as a y,
/// each a *signed* 16-bit value: a drag to the left of the origin is
/// negative, and reading either word as unsigned turns it into a point tens
/// of thousands of pixels away — which is how a picture jumps off to the
/// right the first time someone drags it left.
fn point_of(lparam: LPARAM) -> (i32, i32) {
    (
        lparam.0 as u16 as i16 as i32,
        (lparam.0 >> 16) as u16 as i16 as i32,
    )
}

/// Convert screen coordinates in `lparam` (e.g. from `WM_MOUSEWHEEL`) into
/// client coordinates for the given window.
fn client_point_of(window: HWND, lparam: LPARAM) -> (i32, i32) {
    let mut pt = POINT {
        x: lparam.0 as u16 as i16 as i32,
        y: (lparam.0 >> 16) as u16 as i16 as i32,
    };

    // SAFETY: `pt` is valid stack storage and `window` is the live window.
    unsafe {
        let _ = ScreenToClient(window, &mut pt);
    }

    (pt.x, pt.y)
}

/// The window's client size, in pixels, as the picture's legal range needs
/// it.
///
/// Asked at the moment a drag or a zoom needs it rather than cached, because
/// the window can be resized between two events and a stale viewport would
/// settle the origin somewhere the current one does not allow. A failed call
/// leaves the rectangle at zero, which clamps the origin to nothing to pan —
/// the safe direction, rather than a panic (§23).
fn client_size(window: HWND) -> (i32, i32) {
    let mut rect = RECT::default();

    // SAFETY: `rect` is writable storage the call fills in, and `window` is
    // the live window the message this is being answered for arrived for.
    unsafe {
        let _ = GetClientRect(window, &mut rect);
    }

    (rect.right - rect.left, rect.bottom - rect.top)
}

#[cfg(test)]
mod tests;
