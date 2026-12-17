use super::*;

/// A headless model of the window's promotion rule, built from the very
/// same `Clock` and `due` the window uses. It exists so
/// the pacing, pause and lookahead behaviour is proved without Win32.
struct Model {
    clock: Clock,
    upcoming: std::collections::VecDeque<(i64, i64)>,
    pending: Option<(i64, i64)>,
    visible_pts: Option<i64>,
    displayed: Vec<i64>,
}

impl Model {
    fn new(pictures: &[(i64, i64)]) -> Self {
        let mut model = Model {
            clock: Clock::default(),
            upcoming: pictures.iter().copied().collect(),
            pending: None,
            visible_pts: None,
            displayed: Vec::new(),
        };
        model.refill_pending();
        if let Some((pts, _)) = model.pending {
            model.clock.seek_to(units(pts));
        }
        model.promote();
        model
    }

    fn refill_pending(&mut self) {
        if self.pending.is_none() {
            self.pending = self.upcoming.pop_front();
        }
    }

    fn promote(&mut self) {
        while let Some((pts, _)) = self.pending {
            if !due(self.clock.media, pts) {
                break;
            }
            self.visible_pts = Some(pts);
            self.displayed.push(pts);
            self.pending = None;
            self.refill_pending();
        }
    }

    fn tick(&mut self, elapsed: Duration) {
        self.clock.advance(elapsed);
        self.promote();
    }
}

#[test]
fn units_are_one_hundred_nanoseconds() {
    assert_eq!(units(10_000_000), Duration::from_secs(1));
    assert_eq!(units(1_000_000), Duration::from_millis(100));
    assert_eq!(units(50_000_000), Duration::from_secs(5));
    assert_eq!(units(-5), Duration::ZERO);
}

#[test]
fn the_clock_freezes_while_paused_and_jumps_on_seek() {
    let mut clock = Clock::default();
    clock.advance(Duration::from_millis(30));
    assert_eq!(clock.media, Duration::from_millis(30));

    clock.paused = true;
    clock.advance(Duration::from_millis(70));
    assert_eq!(
        clock.media,
        Duration::from_millis(30),
        "a paused clock must not advance"
    );

    clock.paused = false;
    clock.advance(Duration::from_millis(5));
    assert_eq!(clock.media, Duration::from_millis(35));

    clock.seek_to(Duration::from_millis(1));
    assert_eq!(clock.media, Duration::from_millis(1));
}

#[test]
fn frame_wakeup_uses_the_remaining_time_to_the_next_picture() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    let delay = |state: &SoftwareState, ms| pacing::frame_delay(state, Duration::from_millis(ms));
    assert_eq!(delay(&state, 0), None);
    assert!(decode_pending(&mut state).unwrap());
    assert_eq!(delay(&state, 90), None, "10 fps uses the regular timer");

    state.pending.pts_100ns = 170_000;
    state.clock.media = Duration::from_millis(2);
    assert_eq!(delay(&state, 6), Some(Duration::from_millis(9)));
    assert_eq!(delay(&state, 16), Some(Duration::ZERO));
    state.pending.pts_100ns = 200_001;
    assert_eq!(delay(&state, 0), None);
    state.pending.pts_100ns = 200_000;
    assert_eq!(delay(&state, 0), Some(Duration::from_millis(18)));
    state.visible.pts_100ns = 200_000;
    assert_eq!(delay(&state, 0), None);

    state.visible.pts_100ns = 0;
    state.clock.paused = true;
    assert_eq!(delay(&state, 0), None);
    state.clock.paused = false;
    state.exhausted = true;
    assert_eq!(delay(&state, 0), None);
    state.exhausted = false;
    request_seek(&mut state, 5_000_000);
    assert_eq!(delay(&state, 0), None);
}

#[test]
fn the_lookahead_is_not_shown_before_its_pts_and_pause_freezes_it() {
    // Three pictures 100 ms apart: 0, 100 ms, 200 ms.
    let mut model = Model::new(&[
        (0, 1_000_000),
        (1_000_000, 1_000_000),
        (2_000_000, 1_000_000),
    ]);

    assert_eq!(
        model.displayed,
        vec![0],
        "only the first picture is due at 0"
    );
    assert_eq!(model.visible_pts, Some(0));

    // The second picture is decoded ahead (`pending`) but must stay
    // hidden until the clock reaches it.
    assert_eq!(model.pending, Some((1_000_000, 1_000_000)));
    model.tick(Duration::from_millis(10));
    assert_eq!(model.displayed, vec![0], "10 ms is before the 100 ms PTS");
    assert_eq!(
        model.visible_pts,
        Some(0),
        "repaint keeps the visible picture"
    );

    model.tick(Duration::from_millis(90));
    assert_eq!(model.displayed, vec![0, 1_000_000], "due at 100 ms");

    // Pausing must freeze promotion even if wall time passes.
    model.clock.paused = true;
    model.tick(Duration::from_millis(5_000));
    assert_eq!(
        model.displayed,
        vec![0, 1_000_000],
        "a paused clock promotes nothing"
    );
    assert_eq!(model.visible_pts, Some(1_000_000));

    model.clock.paused = false;
    model.tick(Duration::from_millis(100));
    assert_eq!(model.displayed, vec![0, 1_000_000, 2_000_000]);
}

/// Reference predicate for the fully converted frames used to check the shim.
fn frame_before(pts: i64, dur: i64, target: i64) -> bool {
    pts < target && pts.saturating_add(dur.max(0)) <= target
}

#[test]
fn preroll_preserves_the_landing_and_following_frames() {
    use super::super::libav::DecodeStep;
    let path = Path::new("tests/corpus/media/hevc.mkv");
    let mut full = HevcReader::open(path).unwrap();
    let mut fast = HevcReader::open(path).unwrap();
    let mut expected = BgraFrame::default();
    let mut actual = BgraFrame::default();
    let mut discarded = 0;
    for target in [5_000_000, 2_123_456, 7_000_000, 0] {
        full.seek(target).unwrap();
        fast.seek(target).unwrap();
        loop {
            let frame = full.next_frame(&mut expected).unwrap().unwrap();
            let step = loop {
                let step = fast.decode_step(&mut actual, target).unwrap();
                if step != DecodeStep::NeedInput {
                    break step;
                }
                assert!(actual.pixels().is_empty());
            };
            if frame_before(frame.pts_100ns, frame.duration_100ns, target) {
                assert_eq!(step, DecodeStep::Preroll);
                assert!(actual.pixels().is_empty());
                discarded += 1;
                continue;
            }
            assert_eq!(step, DecodeStep::Ready);
            assert_eq!(actual.pts_100ns, frame.pts_100ns);
            assert_eq!(actual.duration_100ns, frame.duration_100ns);
            assert_eq!(actual.index, frame.index);
            assert_eq!(actual.pixels(), frame.pixels());
            break;
        }
        let frame = full.next_frame(&mut expected).unwrap().unwrap();
        let next = fast.next_frame(&mut actual).unwrap().unwrap();
        assert_eq!(next.pts_100ns, frame.pts_100ns);
        assert_eq!(next.duration_100ns, frame.duration_100ns);
        assert_eq!(next.index, frame.index);
        assert_eq!(next.pixels(), frame.pixels());
    }
    assert!(discarded > 0);
}

#[test]
fn preroll_keeps_only_the_picture_covering_the_target() {
    // Wholly before the 500 ms target: discarded.
    assert!(frame_before(0, 1_000_000, 5_000_000));
    assert!(frame_before(4_500_000, 400_000, 5_000_000)); // ends at 4.9M
    assert!(frame_before(4_000_000, 1_000_000, 5_000_000)); // ends exactly at 5M
    // Covering the target, or landing on/after it: kept.
    assert!(!frame_before(4_500_000, 1_000_000, 5_000_000)); // 4.5M..5.5M covers 5M
    assert!(!frame_before(5_000_000, 1_000_000, 5_000_000)); // starts at 5M
    assert!(!frame_before(6_000_000, 1_000_000, 5_000_000)); // starts after it
}

#[test]
fn catch_up_draws_once_per_tick_and_keeps_the_last_frame_at_eof() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    let mut shown = Vec::new();
    state.clock.seek_to(units(3_500_000));
    assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    assert_eq!(shown, [3_000_000]);
    assert!(state.pending_valid);
    assert_eq!(state.pending.pts_100ns, 4_000_000);
    assert!(!playback::service_tick(&mut state, |_| panic!(
        "early frame"
    )));

    state.clock.seek_to(units(9_500_000));
    assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    assert_eq!(shown, [3_000_000, 7_000_000]);
    assert!(!state.exhausted);
    assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    assert_eq!(shown, [3_000_000, 7_000_000, 9_000_000]);
    assert!(state.exhausted);
    assert!(!playback::service_tick(&mut state, |_| panic!("redraw")));
    state.clock.seek_to(units(10_000_000));
    assert!(playback::service_tick(&mut state, |_| panic!("redraw")));
}

#[test]
fn hd_preroll_can_use_the_full_timer_interval() {
    use playback::allow_preroll;
    let interval = Duration::from_millis(DECODE_INTERVAL_MS.into());
    let hd = 1920 * 1080;
    assert!(allow_preroll(4, hd, || interval - Duration::from_nanos(1)));
    assert!(allow_preroll(15, hd, || Duration::ZERO));
    assert!(!allow_preroll(4, hd, || interval));
    assert!(!allow_preroll(5, hd, || interval * 2));
}

#[test]
fn larger_frames_through_uhd_have_a_shorter_preroll_window() {
    use playback::allow_preroll;
    let deadline = Duration::from_millis(2);
    for pixels in [1920 * 1080 + 1, 2560 * 1440, 3840 * 2160] {
        assert!(allow_preroll(4, pixels, || Duration::ZERO));
        assert!(allow_preroll(7, pixels, || deadline - Duration::from_nanos(1)));
        assert!(!allow_preroll(4, pixels, || deadline));
        assert!(!allow_preroll(5, pixels, || deadline * 2));
        assert!(!allow_preroll(8, pixels, || Duration::ZERO));
    }
}

#[test]
fn fixed_preroll_decisions_do_not_read_the_clock() {
    use playback::allow_preroll;
    let unexpected = || -> Duration { panic!("unnecessary clock read") };
    let hd = 1920 * 1080;
    let uhd = 3840 * 2160;
    for pixels in [0, uhd + 1, 7680 * 4320] {
        for decoded in 0..4 {
            assert!(allow_preroll(decoded, pixels, unexpected));
        }
        assert!(!allow_preroll(4, pixels, unexpected));
    }
    assert!(allow_preroll(3, hd, unexpected));
    assert!(!allow_preroll(16, hd, unexpected));
    assert!(allow_preroll(3, uhd, unexpected));
    assert!(!allow_preroll(8, uhd, unexpected));
}

#[test]
fn yielding_for_input_preserves_the_seek_and_visible_picture() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    state.clock.paused = true;
    assert!(decode_pending(&mut state).unwrap());
    let first = state.visible.pixels().to_vec();
    let mut shown = Vec::new();
    let mut yields = 0;
    // Yield at every packet or discarded picture. Repeating the target
    // must still finish even when the decoder needs several packets.
    for _ in 0..32 {
        request_seek(&mut state, 5_500_000);
        assert!(!playback::service_seek(
            &mut state,
            |s| shown.push(s.visible.pts_100ns),
            || true,
        ));
        if state.seeking.is_none() {
            break;
        }
        yields += 1;
        assert!(state.seeking.as_ref().unwrap().started);
        assert!(!state.pending_valid);
        assert!(state.pending.pixels().is_empty());
        assert_eq!(state.visible.pixels(), first);
        assert!(shown.is_empty());
    }
    // The fixture has reordered pictures, so there are more yield points
    // than the five pictures preceding the target.
    assert!(yields > 5);
    assert_eq!(shown, [5_000_000]);
    assert!(state.clock.paused);
    assert_eq!(state.clock.media, units(5_500_000));
    assert!(decode_pending(&mut state).unwrap());
    assert_eq!(state.pending.pts_100ns, 6_000_000);
}

fn with_posted_message(run: impl FnOnce()) {
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetQueueStatus, PostMessageW, QS_POSTMESSAGE, WM_APP,
    };

    let mut msg = MSG::default();
    // SAFETY: Create the calling thread's queue and post a private message
    // to it with no pointers. Reading the status clears the "new" bit but
    // leaves the message queued. No window or interactive desktop is needed.
    unsafe {
        assert!(!PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_REMOVE).as_bool());
        PostMessageW(None, WM_APP, WPARAM(0), LPARAM(0)).unwrap();
        let _ = GetQueueStatus(QS_POSTMESSAGE);
    }
    run();
    // SAFETY: Remove only the private message posted above on this thread.
    assert!(unsafe { PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_REMOVE) }.as_bool());
}

#[test]
fn queued_input_preserves_on_time_lookahead_until_the_picture_ends() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    let mut shown = Vec::new();
    with_posted_message(|| {
        state.clock.seek_to(units(1_999_999));
        assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
        assert!(state.pending_valid);
        assert_eq!(state.pending.pts_100ns, 2_000_000);

        state.clock.seek_to(units(3_000_000));
        assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
        assert!(!state.pending_valid);
    });
    assert_eq!(shown, [1_000_000, 2_000_000]);
}

#[test]
fn catch_up_yields_before_decoding_another_picture_for_queued_input() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    assert!(decode_pending(&mut state).unwrap());
    state.clock.seek_to(units(3_500_000));
    let mut shown = Vec::new();
    with_posted_message(|| {
        assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    });
    assert_eq!(shown, [1_000_000]);
    assert!(!state.pending_valid);
    assert!(!state.exhausted);

    // Resume from the next picture without resetting the presentation clock.
    assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    assert_eq!(shown, [1_000_000, 3_000_000]);
    assert!(state.pending_valid);
    assert_eq!(state.pending.pts_100ns, 4_000_000);
}

#[test]
fn a_posted_message_keeps_interrupting_preroll_until_removed() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    state.clock.paused = true;
    request_seek(&mut state, 8_500_000);

    // Three uninterrupted ticks suffice to land. With a pending message,
    // each tick may only advance one packet or preroll picture.
    let mut shown = Vec::new();
    with_posted_message(|| {
        for _ in 0..3 {
            assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
        }
    });
    assert!(shown.is_empty());
    assert!(state.seeking.as_ref().unwrap().started);

    for _ in 0..3 {
        assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    }
    assert_eq!(shown, [8_000_000]);
    assert!(state.seeking.is_none());
    assert!(state.clock.paused);
}

#[test]
fn repeated_seek_keeps_each_ticks_progress_while_paused() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    state.clock.paused = true;
    let first = state.visible.pixels().to_vec();
    let mut shown = Vec::new();
    // Simulate ticks with no spare time. Eight preroll pictures take two batches.
    state.last_tick = Instant::now() - Duration::from_millis(DECODE_INTERVAL_MS.into());
    for _ in 0..2 {
        request_seek(&mut state, 8_500_000);
        assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
        assert!(shown.is_empty());
        assert_eq!(state.visible.pixels(), first);
        assert!(!state.pending_valid);
        assert!(state.seeking.as_ref().unwrap().started);
    }
    request_seek(&mut state, 8_500_000);
    assert!(!playback::service_tick(&mut state, |s| shown.push(s.visible.pts_100ns)));
    assert_eq!(shown, [8_000_000]);
    assert_eq!(state.clock.media, units(8_500_000));
    assert!(state.clock.paused);
    assert!(state.seeking.is_none());
}

#[test]
fn a_different_target_replaces_preroll_and_eof_keeps_the_visible_picture() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    state.last_tick = Instant::now() - Duration::from_millis(DECODE_INTERVAL_MS.into());
    request_seek(&mut state, 8_500_000);
    assert!(!playback::service_tick(&mut state, |_| panic!(
        "still in preroll"
    )));
    request_seek(&mut state, 1_500_000);
    assert!(!playback::service_tick(&mut state, |_| {}));
    assert_eq!(state.visible.pts_100ns, 1_000_000);
    assert!(state.seeking.is_none());
    let displayed = state.visible.pixels().to_vec();
    request_seek(&mut state, i64::MAX);
    assert_eq!(state.seeking.as_ref().unwrap().target, state.duration);
    assert!(!playback::service_tick(&mut state, |_| panic!("EOF")));
    assert!(state.exhausted);
    assert!(state.seeking.is_none());
    assert_eq!(state.visible.pixels(), displayed);
}

#[test]
fn both_bgra_slots_follow_resolution_and_stride_changes() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc-resize.mkv")).unwrap();
    // The middle segments have equal byte counts but different row strides.
    // Each segment lasts four pictures so both slots have to adapt.
    let segments = [
        (160, 120, [0, 0, 255]),
        (192, 128, [0, 255, 0]),
        (256, 96, [255, 0, 0]),
        (160, 120, [255, 255, 255]),
    ];
    for index in 0..16 {
        let (width, height, bgr) = segments[index / 4];
        let frame = &state.visible;
        assert_eq!(frame.pts_100ns, index as i64 * 1_000_000);
        assert_eq!((frame.width, frame.height), (width, height));
        assert_eq!(frame.stride, width * 4);
        let pixels = frame.pixels();
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        for pixel in [
            pixels.first_chunk::<4>().unwrap(),
            pixels.last_chunk::<4>().unwrap(),
        ] {
            for (actual, expected) in pixel.iter().zip(bgr) {
                assert!(actual.abs_diff(expected) <= 4, "frame {index}: {pixel:?}");
            }
        }

        let displayed = pixels.to_vec();
        let more = decode_pending(&mut state).unwrap();
        assert_eq!(state.visible.pixels(), displayed);
        assert_eq!(more, index < 15);
        if more {
            promote(&mut state);
        }
    }
}

#[test]
fn visible_pixels_survive_lookahead_seek_and_reader_close() {
    let mut state = open_state(Path::new("tests/corpus/media/hevc.mkv")).unwrap();
    assert!(state.visible_valid);
    let first = state.visible.pixels().to_vec();
    let address = state.visible.pixels().as_ptr();
    assert!(decode_pending(&mut state).unwrap());
    assert_ne!(state.pending.pixels().as_ptr(), address);
    assert_eq!(state.visible.pixels(), first);

    promote(&mut state);
    let displayed = state.visible.pixels().to_vec();
    state.reader.seek(0).unwrap();
    assert!(decode_pending(&mut state).unwrap());
    assert_eq!(state.pending.pixels().as_ptr(), address);
    assert_eq!(state.pending.pixels(), first);
    while decode_pending(&mut state).unwrap() {
        assert_eq!(state.pending.pixels().as_ptr(), address);
        assert_eq!(state.visible.pixels(), displayed);
    }
    assert!(!state.pending_valid);
    assert!(state.pending.pixels().is_empty());
    let visible = std::mem::take(&mut state.visible);
    drop(state);
    assert_eq!(visible.pixels(), displayed);
}

/// The direct software path, on a real desktop.
///
/// Ignored rather than run by default: it opens a window and pumps a
/// message loop until the one-second fixture ends, which no headless CI
/// runner can do (the same reason the MF lifecycle test is ignored).
/// There is no env var or CLI flag that selects software playback in
/// production — this entry calls the function the fallback chain calls,
/// so what it proves is the real path with no override.
#[test]
#[ignore = "opens a real window: run on a desktop with `cargo test -- --ignored`"]
fn software_path_plays_the_hevc_fixture_to_its_end() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join("media")
        .join("hevc.mkv");

    let outcome = play(&fixture);
    assert!(outcome.is_ok(), "software playback failed: {outcome:?}");
}

#[test]
#[ignore = "opens a real window: run on a desktop without interrupting playback"]
fn slow_window_setup_does_not_consume_the_first_second() {
    let path = Path::new("tests/corpus/media/hevc.mkv");
    let mut state = open_state(path).unwrap();
    let instance = super::super::module(path).unwrap();
    register_class(path, instance).unwrap();
    let window = Window::new(path, instance).unwrap();

    // Simulate setup taking longer than the entire one-second fixture.
    // Only check a lower bound: late timer delivery can extend playback.
    let start = Instant::now();
    state.last_tick = start - Duration::from_secs(2);
    run(state, window).unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
}
