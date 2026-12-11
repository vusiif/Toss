//! Media Foundation lifecycle, stream probing and capability-based fallback.
//! Pure audio uses console controls when stdin is a console and the original
//! blocking event pump otherwise. Video keeps its existing native window.
//! Session ownership and ordered closing remain shared by both paths.

mod source;

use std::path::Path;
use std::ptr;

use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaSession, IMFSimpleAudioVolume, IMFTopology, IMFVideoDisplayControl,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MEEndOfPresentation, MESessionClosed,
    MF_E_UNSUPPORTED_SERVICE, MF_EVENT_FLAG_NO_WAIT, MF_VERSION, MFCreateMediaSession,
    MFGetService, MFSTARTUP_FULL, MFShutdown, MFStartup, MR_POLICY_VOLUME_SERVICE,
    MR_VIDEO_RENDER_SERVICE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::VT_I8;
use windows::core::Interface;

use self::source::{PlannedStream, open_source, probe, topology};
use crate::core::error::TossError;

/// Play `path` to its end, then close everything down in MF's own order.
///
/// The sequence is the milestone (`MEDIA_PLAYBACK.md` §9): platform up,
/// file open, session created, topology resolved, playback started, the
/// event pump run to the end of the presentation, then close — waiting for
/// the session to agree it is closed — and finally the releases.
pub(super) fn play(path: &Path) -> Result<(), TossError> {
    let _foundation = MediaFoundation::new(path)?;

    // Open and probe. A capability refusal from either — "this machine has
    // no handler for those bytes" — is the *only* failure that earns the
    // bundled decoder's second opinion; a missing file, a permission wall, a
    // damaged file and a systemic failure are terminal verdicts and must not
    // be masked by trying again (design §3 decision table).
    let source = match open_source(path) {
        Ok(source) => source,
        Err(err) => return software_after(path, err, super::software::play),
    };
    let (descriptor, planned, duration) = match probe(path, &source) {
        Ok(probed) => probed,
        Err(err) => return software_after(path, err, super::software::play),
    };
    let duration = duration.min(i64::MAX as u64) as i64;

    if !carries_video(&planned) {
        // No video window for pure audio. Console input is optional and must
        // never be substituted for redirected stdin. There is no software
        // audio fallback; unsupported audio keeps its existing typed failure.
        let session = Session::new(path)?;
        let built = topology(path, &source, &descriptor, &planned, None)?;
        start(&session, path, &built)?;
        let playback =
            super::audio::run_if_interactive(&session.inner, path, duration).and_then(|handled| {
                if handled {
                    Ok(())
                } else {
                    session.wait_for(path, MEEndOfPresentation.0 as u32)
                }
            });
        // Close on both control-loop success and failure; retain the original
        // playback error if closing also fails.
        let closed = session.close(path);
        return playback.and(closed);
    }

    // Video, with the lesson of a real file: 10.8 GB of H.264 carrying a
    // DTS-HD MA track. Windows ships no DTS decoder, so the full topology
    // failed with MF_E_TOPO_CODEC_NOT_FOUND — condemning a picture that was
    // perfectly playable. Every stream first; if the machine cannot decode
    // one of them, drop to the video alone and play what is there. Only when
    // *that* fails does the bundled software decoder get its turn.
    let video_only: Vec<PlannedStream> = planned.iter().filter(|s| s.video).cloned().collect();
    let attempts: [&[PlannedStream]; 2] = [&planned, &video_only];
    let mut last: Option<TossError> = None;

    for (attempt, subset) in attempts.iter().enumerate() {
        if subset.is_empty() {
            continue;
        }

        // A fresh session each time: one that has already seen a failed
        // topology is not a clean slate for the next attempt, and the old
        // `Session`'s `Drop` closes whatever it was carrying.
        let session = Session::new(path)?;

        // A window per attempt: the previous attempt's window died with
        // its `run`, and a destroyed handle cannot host a message loop.
        let window = super::player::Window::new(path)?;

        let built = match topology(path, &source, &descriptor, subset, Some(window.handle())) {
            Ok(built) => built,
            Err(err) => {
                if is_capability_refusal(&err) {
                    last = Some(err);
                    continue;
                }
                return Err(err);
            }
        };

        if let Err(err) = start(&session, path, &built) {
            if is_capability_refusal(&err) {
                last = Some(err);
                continue;
            }
            return Err(err);
        }

        match super::player::run(&window, session.inner.clone(), path, duration) {
            Ok(()) => {
                session.close(path)?;
                return Ok(());
            }
            Err(err) => {
                // Only "this machine cannot play that" degrades — either to
                // the video-only retry or, once that is spent too, to the
                // software decoder. Anything else is the real verdict.
                if !is_capability_refusal(&err) {
                    return Err(err);
                }
                last = Some(err);
                if attempt + 1 < attempts.len() {
                    continue;
                }
                break;
            }
        }
    }

    // Media Foundation's two attempts are spent. The chain's third link is
    // the bundled decoder — reached only for a capability refusal, never as
    // a catch-all (design §2).
    after_attempts(path, last, super::software::play)
}

/// Whether a failure is the one thing that may degrade: a *capability*
/// refusal (`TossError::UnsupportedFormat`), never a damaged file, a missing
/// file, a permission wall or a systemic error. One predicate, so the retry
/// rule cannot drift between the three places that apply it. Note that
/// `NotImplemented` also maps to exit 3 but is *not* a capability refusal —
/// the rule is written on the typed variant, never on the exit number.
fn is_capability_refusal(err: &TossError) -> bool {
    matches!(err, TossError::UnsupportedFormat(_))
}

/// Whether the probe saw a video stream. Audio-only and stream-less files
/// have no software second opinion (v1 decodes no audio — design §3 row 7).
fn carries_video(planned: &[PlannedStream]) -> bool {
    planned.iter().any(|stream| stream.video)
}

/// The software decoder's second opinion on a failure from `open_source` or
/// `probe`. Only a capability refusal reaches `runner`; everything else keeps
/// its own terminal verdict unchanged.
///
/// `runner` is the seam the routing tests inject a recorder into. Production
/// always passes `super::software::play`; there is no CLI flag or environment
/// variable and no second backend registry — the seam exists so the decision
/// is observable without Media Foundation, and it runs the same path the
/// binary does.
fn software_after<R>(path: &Path, err: TossError, runner: R) -> Result<(), TossError>
where
    R: FnOnce(&Path) -> Result<(), TossError>,
{
    if is_capability_refusal(&err) {
        runner(path)
    } else {
        Err(err)
    }
}

/// What to do once Media Foundation's attempts are spent: a capability
/// refusal runs the bundled decoder, anything else keeps its verdict.
fn after_attempts<R>(path: &Path, last: Option<TossError>, runner: R) -> Result<(), TossError>
where
    R: FnOnce(&Path) -> Result<(), TossError>,
{
    match last {
        Some(TossError::UnsupportedFormat(_)) => runner(path),
        Some(err) => Err(err),
        None => Err(TossError::other(
            "no stream of this file could be prepared for playback",
        )),
    }
}

/// Hand over the topology, then start from the beginning.
///
/// The documented pairing: `SetTopology` resolves, `Start` begins with a
/// null time format (MF's default) and an empty `PROPVARIANT` — VT_EMPTY,
/// "from the current position", which for a fresh session is the start. A
/// *null* position is refused outright (`E_POINTER`, measured in P7-A).
fn start(session: &Session, path: &Path, topology: &IMFTopology) -> Result<(), TossError> {
    // SAFETY: the session outlives this call and the topology is borrowed
    // only for the hand-over MF takes a reference to; both return `Result`.
    unsafe {
        session
            .inner
            .SetTopology(0, topology)
            .map_err(|err| super::failed(path, "prepare playback", err))?;

        let position = PROPVARIANT::default();
        session
            .inner
            .Start(ptr::null(), &position)
            .map_err(|err| super::failed(path, "start playback", err))?;
    }

    Ok(())
}

/// Media Foundation, started once and shut down when this goes out of scope.
///
/// The same shape as `decode.rs`'s `Apartment`: tied to a value rather than
/// to a code path, so an early `?` cannot leave the platform initialised —
/// and whatever way `play` ends, MF's own pairing runs.
struct MediaFoundation;

impl MediaFoundation {
    fn new(path: &Path) -> Result<Self, TossError> {
        // SAFETY: the documented argument pair for a full startup, on the
        // calling thread; the failure path returns before `Self` exists, so
        // `Drop` only ever balances a startup that happened.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(|err| super::failed(path, "start Media Foundation", err))?;

        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: pairs the `MFStartup` above on this same thread, which is
        // MF's requirement. The result is ignored because drop cannot report
        // and the OS reclaims whatever a failed shutdown leaves; every path
        // out of `play` still gets here exactly once.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// A playback session with the teardown order it owes MF written down once.
///
/// `MFCreateMediaSession` hands over a session that must be *closed* before
/// it is released — that is MF's rule, not a preference — so [`Self::close`]
/// is the orderly path and `Drop` is the safety net for the error paths that
/// never reach it.
struct Session {
    inner: IMFMediaSession,
}

impl Session {
    fn new(path: &Path) -> Result<Self, TossError> {
        // SAFETY: no configuration object means MF's defaults, which is what
        // a first milestone should be running against.
        let inner = unsafe { MFCreateMediaSession(None) }
            .map_err(|err| super::failed(path, "create a playback session", err))?;

        Ok(Self { inner })
    }

    /// Pump events until one of `kinds` arrives, reporting any event that
    /// carries a failure instead of waiting on.
    ///
    /// This is the whole of "receive / translate asynchronous events" for
    /// P7-A: `GetEvent` with a zero flag blocks — the documented way to wait
    /// — and MF guarantees a terminal event for every session it starts, so
    /// the loop ends at `MEEndOfPresentation` on success or on the first
    /// event whose *status* is a failure (which is how `MEError` carries its
    /// reason). Events that are merely progress — geometry updated, streams
    /// created, session started — pass through without being acted on.
    ///
    /// The failure mode this *cannot* have is a silent hang: an event pump
    /// that waits forever would need MF to break its own guarantee. The
    /// failure mode it *can* have is returning an error the caller maps
    /// through `from_hresult`, which is where §24's number comes from.
    fn wait_for(&self, path: &Path, kind: u32) -> Result<(), TossError> {
        loop {
            // SAFETY: the session is alive for the whole of `play`, and the
            // three calls only read its state and the event it hands back —
            // an event owned by this loop, released when it drops.
            let (arrived, status) = unsafe {
                let event = self
                    .inner
                    .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))
                    .map_err(|err| super::failed(path, "wait for a media event", err))?;

                let arrived = event
                    .GetType()
                    .map_err(|err| super::failed(path, "read a media event", err))?;

                // `GetStatus` answers two different questions: whether the
                // call worked (the `Result`), and what the event itself
                // reports (the `HRESULT` inside). The second one is where
                // MEError hides its reason, and it is the only place a
                // playback failure surfaces.
                let status = event
                    .GetStatus()
                    .map_err(|err| super::failed(path, "read an event's status", err))?;

                (arrived, status)
            };

            if status.is_err() {
                return Err(super::from_hresult(path, "play the file", status));
            }

            if arrived == kind {
                return Ok(());
            }
        }
    }

    /// Orderly shutdown: ask, then wait until the session confirms — for a
    /// while.
    ///
    /// `MFMediaSession::Close` is asynchronous and the confirmation is
    /// *supposed* to arrive, but "supposed to" is not a guarantee this
    /// process should bet its lifetime on: a session that never confirms
    /// would leave Toss alive for ever with nothing on screen. The official
    /// Microsoft sample waits five seconds and then moves on; so does this,
    /// for the same reason. Events that arrive during the wait with a
    /// failing status are the noise of closing (the P7-C rule) and are
    /// ignored here.
    fn wait_for_closed(&self, path: &Path) -> Result<(), TossError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);

        loop {
            // SAFETY: the session is alive and owned by this wrapper; a
            // non-blocking read either hands over an event we own or says
            // there is none.
            if let Ok(event) = unsafe { self.inner.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                // SAFETY: both calls only read the event.
                let status = unsafe { event.GetStatus() }
                    .map_err(|err| super::failed(path, "read an event's status", err))?;
                // SAFETY: as above — reading the event, which this
                // loop owns until it drops.
                let kind = unsafe { event.GetType() }
                    .map_err(|err| super::failed(path, "read a media event", err))?;

                if status.is_ok() && kind == MESessionClosed.0 as u32 {
                    return Ok(());
                }
            }

            if std::time::Instant::now() >= deadline {
                return Ok(());
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    /// Orderly shutdown: ask, then wait until the session confirms.
    fn close(&self, path: &Path) -> Result<(), TossError> {
        // SAFETY: the session is alive, and closing it is the operation its
        // contract asks for before the release `Drop` will perform.
        unsafe {
            self.inner
                .Close()
                .map_err(|err| super::failed(path, "close the playback session", err))?;
        }

        self.wait_for_closed(path)
    }
}

/// The audio renderer's master-volume interface, through MF's service
/// lookup.
///
/// `MR_POLICY_VOLUME_SERVICE` is the master-volume service an audio
/// renderer exposes (Microsoft Learn, "Service Interfaces"), and
/// `IMFSimpleAudioVolume` rather than the per-channel
/// `IMFAudioStreamVolume` because D2's volume keys are one up/down control,
/// not a mixer.
pub(super) fn simple_audio_volume(
    path: &Path,
    session: &IMFMediaSession,
) -> Result<IMFSimpleAudioVolume, TossError> {
    let mut raw = std::ptr::null_mut();

    // SAFETY: `raw` is local out-storage; the IID is the interface being
    // asked for, so the pointer that comes back *is* that interface, and
    // `from_raw` takes over the single reference MF handed us — dropped,
    // and released, when the returned value goes out of scope.
    unsafe {
        MFGetService(
            session,
            &MR_POLICY_VOLUME_SERVICE,
            &IMFSimpleAudioVolume::IID,
            &mut raw,
        )
        .map_err(|err| super::failed(path, "reach the volume control", err))?;

        Ok(IMFSimpleAudioVolume::from_raw(raw))
    }
}

/// The video display control, through MF's service lookup — the object that
/// owns how and where the picture is drawn, and the only sanctioned way to
/// make it full screen.
fn video_display(
    path: &Path,
    session: &IMFMediaSession,
) -> Result<Option<IMFVideoDisplayControl>, TossError> {
    let mut raw = std::ptr::null_mut();

    // SAFETY: `raw` is local out-storage; the IID is the interface asked
    // for, so the pointer that comes back is that interface, and `from_raw`
    // takes over the single reference — released when the value drops.
    unsafe {
        match MFGetService(
            session,
            &MR_VIDEO_RENDER_SERVICE,
            &IMFVideoDisplayControl::IID,
            &mut raw,
        ) {
            Ok(()) => Ok(Some(IMFVideoDisplayControl::from_raw(raw))),
            // "There is no video display here" is the documented answer for
            // a source without video — Microsoft Learn's own note on this
            // call. On such a file F does nothing, which is D2: fullscreen
            // is listed against *video*.
            Err(err) if err.code() == MF_E_UNSUPPORTED_SERVICE || err.code() == E_NOINTERFACE => {
                Ok(None)
            }
            // Anything else on a file that *does* have video is a real
            // failure and is not swallowed: an earlier version returned a
            // silent no-op here, which turned "F does nothing" into an
            // unfindable bug.
            Err(err) => Err(super::failed(path, "reach the video display", err)),
        }
    }
}

/// Whether full screen is on, as the renderer itself sees it.
///
/// The transition is asynchronous (Microsoft Learn), so this asks rather
/// than remembers: the renderer is the truth about its own mode.
pub(super) fn fullscreen_active(session: &IMFMediaSession, path: &Path) -> Result<bool, TossError> {
    let display = match video_display(path, session)? {
        Some(display) => display,
        // No video, so no full screen to ask about.
        None => return Ok(false),
    };

    // SAFETY: the control is owned for this call.
    let active = unsafe { display.GetFullscreen() }
        .map_err(|err| super::failed(path, "read the full-screen state", err))?;

    Ok(active.as_bool())
}

/// Hand full screen to the renderer, or take it back.
///
/// The renderer's half of the operation only: it switches its own
/// presentation into D3D exclusive mode and back (and, per the same
/// document, the *application* must then cover the monitor with its window,
/// go topmost and take the focus — which is the player's job, where window
/// management belongs). A source with no video has no display control to
/// ask: Microsoft Learn says this call "is expected to fail if the source
/// does not have video", so on an audio file this is a no-op, matching D2 —
/// fullscreen is listed against *video*.
pub(super) fn set_fullscreen(
    session: &IMFMediaSession,
    path: &Path,
    on: bool,
) -> Result<bool, TossError> {
    let display = match video_display(path, session)? {
        Some(display) => display,
        None => return Ok(false),
    };

    // SAFETY: the control is owned for this call; `on` is the documented
    // argument.
    unsafe { display.SetFullscreen(on) }
        .map_err(|err| super::failed(path, "set full screen", err))?;

    // True: the renderer took the switch. False: there was no video
    // to switch, and the caller must not move a window on its behalf.
    Ok(true)
}
/// A `PROPVARIANT` carrying one absolute position (VT_I8, 100-ns units).
///
/// The constructed value uses the same layout as the VT_EMPTY default used
/// by `resume`, with the variant type and the absolute position filled in.
fn position_at(target: i64) -> PROPVARIANT {
    let mut position = PROPVARIANT::default();

    // SAFETY: reading a union field is the unsafe step — the field behind
    // `Anonymous` is a `ManuallyDrop` wrapper, so reading it runs no
    // destructor and hands out a plain `&mut` the header can be filled
    // through. What is written afterwards (the variant type, then the value
    // union) needs no further ceremony: the reference above already made the
    // access exclusive.
    let header = unsafe { &mut *position.Anonymous.Anonymous };
    header.vt = VT_I8;
    header.Anonymous.hVal = target;

    position
}
impl Drop for Session {
    fn drop(&mut self) {
        // The safety net: an error path skips `close`, and MF requires a
        // closed session before the release that `Drop` then performs. Close
        // on an already-closed session is refused rather than harmful, so
        // the double-close an orderly run produces costs nothing.
        //
        // SAFETY: the session is alive until this call, and closing it is
        // exactly the operation its contract asks for before release.
        unsafe {
            let _ = self.inner.Close();
        }
    }
}

/// Begin or resume playing from wherever the clock is.
///
/// An empty `PROPVARIANT` means "the current position" — for a paused
/// session that is the pause point, which is what makes this the other
/// half of D2's play/pause (§18.4).
pub(super) fn resume(session: &IMFMediaSession, path: &Path) -> Result<(), TossError> {
    // SAFETY: a null time format is GUID_NULL (presentation time, which
    // every source supports) and the position is an owned local.
    unsafe {
        let position = PROPVARIANT::default();
        session
            .Start(ptr::null(), &position)
            .map_err(|err| super::failed(path, "resume playback", err))
    }
}

/// Stop handing out samples until the next `resume`.
pub(super) fn pause(session: &IMFMediaSession, path: &Path) -> Result<(), TossError> {
    // SAFETY: the session is alive and owned by this wrapper.
    unsafe { session.Pause() }.map_err(|err| super::failed(path, "pause playback", err))
}

/// Where the media clock is right now, in 100-nanosecond units.
///
/// `GetCorrelatedTime` rather than a wall clock: seeking speaks the same
/// units, so a step is arithmetic on this number.
pub(super) fn current_time(session: &IMFMediaSession, path: &Path) -> Result<i64, TossError> {
    let mut now = 0_i64;
    let mut system = 0_i64;

    // SAFETY: the session is alive and owned by this wrapper; both
    // out-parameters point at local storage; the reserved flag is zero
    // as the contract requires.
    unsafe {
        let clock = session
            .GetClock()
            .map_err(|err| super::failed(path, "read the media clock", err))?;
        clock
            .GetCorrelatedTime(0, &mut now, &mut system)
            .map_err(|err| super::failed(path, "read the media clock", err))?;
    }

    Ok(now)
}

/// Jump to an absolute position in the presentation (100-ns units).
///
/// Negative targets are clamped to zero here: an arrow key held at the
/// start of a file must not ask for a position before it exists.
/// Running past the end is left to MF — its answer (stop there, or
/// refuse) is something to measure on a real machine, not to guess.
pub(super) fn seek_to(
    session: &IMFMediaSession,
    path: &Path,
    target: i64,
) -> Result<(), TossError> {
    // SAFETY: a null time format is GUID_NULL, and the position is an
    // owned local this call reads.
    unsafe {
        let position = position_at(target.max(0));
        session
            .Start(ptr::null(), &position)
            .map_err(|err| super::failed(path, "seek", err))
    }
}

/// The renderer's master volume, 0.0..=1.0.
pub(super) fn volume(session: &IMFMediaSession, path: &Path) -> Result<f32, TossError> {
    let volume = simple_audio_volume(path, session)?;

    // SAFETY: the interface was just created for this call and drops
    // after it.
    unsafe { volume.GetMasterVolume() }.map_err(|err| super::failed(path, "read the volume", err))
}

/// Set the renderer's master volume, clamped into 0.0..=1.0 — a held
/// arrow key must not be able to ask for a level the system rejects.
pub(super) fn set_volume(
    session: &IMFMediaSession,
    path: &Path,
    level: f32,
) -> Result<(), TossError> {
    let volume = simple_audio_volume(path, session)?;

    // SAFETY: as `volume` above; the level is clamped to the documented
    // range before it crosses the FFI boundary.
    unsafe { volume.SetMasterVolume(level.clamp(0.0, 1.0)) }
        .map_err(|err| super::failed(path, "set the volume", err))
}

#[cfg(test)]
mod tests;
