//! Frame promotion, clock ticks and bounded seek preroll.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetQueueStatus, QS_KEY, QS_MOUSEBUTTON, QS_POSTMESSAGE,
};

use super::super::libav::DecodeStep;
use super::{
    DECODE_INTERVAL_MS, MAX_FRAMES_PER_TICK, PREROLL_BATCH, PendingSeek, SoftwareState, due,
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
    state.pending_valid = false;
    state.pending_valid = state.reader.next_frame(&mut state.pending)?.is_some();
    Ok(state.pending_valid)
}

/// Advance the clock and display the latest due picture within the budget.
/// Returns `true` when the window should close.
pub(super) fn on_tick(state: &mut SoftwareState, window: HWND) -> bool {
    let now = Instant::now();
    let elapsed = now.duration_since(state.last_tick);
    state.last_tick = now;
    state.clock.advance(elapsed);
    service_tick(state, |state| present(state, window))
}

fn visible_end(state: &SoftwareState) -> Duration {
    units(
        state
            .visible
            .pts_100ns
            .saturating_add(state.visible.duration_100ns.max(0)),
    )
}

pub(super) fn service_tick(state: &mut SoftwareState, show: impl FnOnce(&SoftwareState)) -> bool {
    // A pending seek is serviced first, and even while paused, so the sought
    // picture appears without resuming and Esc stays responsive throughout.
    if state.seeking.is_some() {
        return service_seek(state, show, input_pending);
    }

    if state.exhausted {
        return state.clock.media >= visible_end(state);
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
        if !due(state.clock.media, state.pending.pts_100ns) {
            break;
        }
        promote(state);
        budget -= 1;
        // While catching up, let queued input interrupt the batch before
        // another blocking decode. On-time lookahead needs no queue query.
        if budget > 0 && state.clock.media >= visible_end(state) && input_pending() {
            break;
        }
    }

    // A late tick can promote several pictures. Only the last one needs
    // a GDI stretch, including when decoding reached EOF in this tick.
    if budget < MAX_FRAMES_PER_TICK {
        show(state);
    }
    false
}

/// Only an optional extra picture needs a clock read. A single decode
/// cannot be interrupted, so the time budget is a soft limit.
pub(super) fn allow_preroll(
    decoded: u32,
    visible_pixels: u64,
    elapsed: impl FnOnce() -> Duration,
) -> bool {
    if decoded < PREROLL_BATCH {
        return true;
    }
    // UHD pictures can be expensive even when the first four were already
    // buffered. Give them a shorter window to start any additional work.
    const HD: u64 = 1920 * 1080;
    const UHD: u64 = 3840 * 2160;
    let (limit, start_before_ms) = match visible_pixels {
        0 => return false,
        1..=HD => (16, DECODE_INTERVAL_MS),
        _ if visible_pixels <= UHD => (8, 2),
        _ => return false,
    };
    decoded < limit && elapsed() < Duration::from_millis(start_before_ms.into())
}

fn input_pending() -> bool {
    // SAFETY: Query only the calling thread's queue. This dispatches no
    // messages while the window procedure holds the mutable state borrow.
    let status = unsafe { GetQueueStatus(QS_KEY | QS_MOUSEBUTTON | QS_POSTMESSAGE) };
    // The high word reports messages still queued, including older input.
    status >> 16 != 0
}

/// Do a bounded slice of a pending seek. Returns `true` only on a fatal error.
///
/// The key handler never decodes: it records the target and returns, and this
/// runs a few preroll pictures per tick until a picture covering or following
/// the target is shown. A long GOP therefore never blocks the queue.
pub(super) fn service_seek(
    state: &mut SoftwareState,
    show: impl FnOnce(&SoftwareState),
    mut should_yield: impl FnMut() -> bool,
) -> bool {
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

    // The visible picture estimates decode cost. A seek may cross a resolution
    // change, so the decoder still validates every picture independently.
    let pixels = u64::from(state.visible.width) * u64::from(state.visible.height);
    let mut decoded = 0;
    while allow_preroll(decoded, pixels, || state.last_tick.elapsed()) {
        state.pending_valid = false;
        match state.reader.decode_step(&mut state.pending, target) {
            Ok(step @ (DecodeStep::NeedInput | DecodeStep::Preroll)) => {
                if step == DecodeStep::Preroll {
                    decoded += 1;
                }
                if should_yield() {
                    break;
                }
                continue;
            }
            Ok(DecodeStep::Ready) => {}
            Ok(DecodeStep::End) => {
                // Landed past the end: quiet EOF. Leave the last visible
                // picture on screen and let the exhausted rule close us.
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
        let pts = state.pending.pts_100ns;
        promote(state);
        state.exhausted = false;
        state.clock.seek_to(units(target.max(pts)));
        state.seeking = None;
        show(state);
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
    let target = target.clamp(0, ceiling);
    // Key repeat uses the same visible PTS until landing. Restarting the
    // decoder on each repeat can keep a long GOP in preroll indefinitely.
    if state
        .seeking
        .as_ref()
        .is_some_and(|seek| seek.target == target)
    {
        return;
    }
    state.seeking = Some(PendingSeek {
        target,
        started: false,
    });
}
