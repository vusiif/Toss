//! Frame promotion, clock ticks and bounded seek preroll.

use std::time::Instant;

use windows::Win32::Foundation::HWND;

use super::{
    MAX_FRAMES_PER_TICK, MAX_PREROLL_PER_TICK, PendingSeek, SoftwareState, due, frame_before,
    present, units,
};
use crate::core::error::TossError;

/// Promote the decoded-ahead picture to visible, swapping the two buffers so
/// both allocations are reused rather than freed and remade.
pub(super) fn promote(state: &mut SoftwareState) {
    std::mem::swap(&mut state.visible, &mut state.pending);
    state.visible_valid = true;
    state.pending_valid = false;
}

/// Decode the next picture into the `pending` buffer.
///
/// `Ok(true)` means `pending` now holds a picture; `Ok(false)` is the clean
/// end of the file.
pub(super) fn decode_pending(state: &mut SoftwareState) -> Result<bool, TossError> {
    let Some(frame) = state.reader.next_frame()? else {
        return Ok(false);
    };
    state.pending.set_pixels(
        frame.data,
        frame.width,
        frame.height,
        frame.pts_100ns,
        frame.duration_100ns,
    )?;
    state.pending_valid = true;
    Ok(true)
}

/// Advance the clock, service any seek, then show every due picture within a
/// budget. Returns `true` when the window should close.
pub(super) fn on_tick(state: &mut SoftwareState, window: HWND) -> bool {
    let now = Instant::now();
    let elapsed = now.duration_since(state.last_tick);
    state.last_tick = now;
    state.clock.advance(elapsed);

    // A pending seek is serviced first, and even while paused, so the sought
    // picture appears without resuming and Esc stays responsive throughout.
    if state.seeking.is_some() {
        return service_seek(state, window);
    }

    if state.exhausted {
        let end = units(state.visible.pts.saturating_add(state.visible.dur.max(0)));
        return state.clock.media >= end;
    }
    if state.clock.paused {
        return false;
    }

    let mut budget = MAX_FRAMES_PER_TICK;
    while budget > 0 {
        if !state.pending_valid {
            match decode_pending(state) {
                Ok(true) => {}
                Ok(false) => {
                    state.exhausted = true;
                    break;
                }
                Err(err) => {
                    state.error = Some(err);
                    return true;
                }
            }
        }
        if !due(state.clock.media, state.pending.pts) {
            break;
        }
        promote(state);
        present(state, window);
        budget -= 1;
    }

    false
}

/// Do a bounded slice of a pending seek. Returns `true` only on a fatal error.
///
/// The key handler never decodes: it records the target and returns, and this
/// runs a few preroll pictures per tick until the first picture at or after
/// the target is shown. A long GOP therefore never blocks the queue.
fn service_seek(state: &mut SoftwareState, window: HWND) -> bool {
    let (target, started) = match &state.seeking {
        Some(seek) => (seek.target, seek.started),
        None => return false,
    };

    if !started {
        if let Err(err) = state.reader.seek(target) {
            state.error = Some(err);
            state.seeking = None;
            return true;
        }
        if let Some(seek) = state.seeking.as_mut() {
            seek.started = true;
        }
    }

    let mut budget = MAX_PREROLL_PER_TICK;
    while budget > 0 {
        budget -= 1;
        match decode_pending(state) {
            Ok(true) => {}
            Ok(false) => {
                // Landed past the end: quiet EOF. Leave the last visible
                // picture on screen and let the exhausted rule close us.
                state.pending_valid = false;
                state.exhausted = true;
                state.clock.seek_to(units(target));
                state.seeking = None;
                return false;
            }
            Err(err) => {
                state.error = Some(err);
                state.seeking = None;
                return true;
            }
        }
        let pts = state.pending.pts;
        let dur = state.pending.dur.max(0);
        if frame_before(pts, dur, target) {
            continue; // preroll: decoded only to reach the target
        }
        promote(state);
        state.exhausted = false;
        state.clock.seek_to(units(target.max(pts)));
        state.seeking = None;
        present(state, window);
        return false;
    }

    false // budget spent; carry on next tick
}

/// Record a seek the timer will service. No Win32 and no decoding here.
pub(super) fn request_seek(state: &mut SoftwareState, target: i64) {
    let ceiling = if state.duration > 0 {
        state.duration
    } else {
        i64::MAX
    };
    state.seeking = Some(PendingSeek {
        target: target.clamp(0, ceiling),
        started: false,
    });
}
