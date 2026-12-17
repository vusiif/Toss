//! Supplement the regular window timer when a frame interval is close to
//! the system timer granularity. Keep all decoding in the WM_TIMER handler.

use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SYNCHRONIZATION_SYNCHRONIZE,
    SetWaitableTimer, TIMER_MODIFY_STATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PostMessageW, QS_ALLINPUT, WM_TIMER,
};
use windows::core::Owned;

use super::{SoftwareState, TIMER_DECODE, units};

/// Only arm for adjacent pictures at 50 fps or faster. The media clock
/// was sampled at tick entry, before decoding and drawing the last picture.
pub(super) fn frame_delay(state: &SoftwareState, elapsed: Duration) -> Option<Duration> {
    if state.clock.paused || state.exhausted || state.seeking.is_some() || !state.pending_valid {
        return None;
    }
    let pts = state.pending.pts_100ns;
    let interval = pts.saturating_sub(state.visible.pts_100ns);
    if !(1..=200_000).contains(&interval) {
        return None;
    }
    let delay = units(pts)
        .saturating_sub(state.clock.media)
        .saturating_sub(elapsed);
    (delay <= Duration::from_millis(20)).then_some(delay)
}

pub(super) fn frame_timer() -> Option<Owned<HANDLE>> {
    // SAFETY: Unnamed, non-inheritable timer. Transfer the fresh handle
    // to its sole owner so every exit from the message loop closes it.
    unsafe {
        let timer = CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            (SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE).0,
        )
        .ok()?;
        Some(Owned::new(timer))
    }
}

pub(super) fn wait_for_frame(timer: &HANDLE, delay: Duration, window: HWND) {
    // Negative values are relative deadlines in 100 ns units. Round up
    // and keep an overdue picture relative, too.
    let due = -(delay.as_nanos().div_ceil(100).max(1) as i64);
    // SAFETY: The timer remains open throughout the wait. No completion
    // callback or pointer is retained. A message wakes the ordinary pump.
    // On failure or timeout the regular decode timer still drives playback.
    unsafe {
        if SetWaitableTimer(*timer, &due, 0, None, None, false).is_ok()
            && MsgWaitForMultipleObjectsEx(
                Some(std::slice::from_ref(timer)),
                25,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            ) == WAIT_OBJECT_0
        {
            // The handler rechecks the clock, so even a stale tick cannot
            // promote a future picture.
            let _ = PostMessageW(Some(window), WM_TIMER, WPARAM(TIMER_DECODE), LPARAM(0));
        }
    }
}
