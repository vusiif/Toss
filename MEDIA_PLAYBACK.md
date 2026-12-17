# Toss Media Playback — Architecture and Decisions (Phase 7)

> This file records decisions that have to stay true for as long as media
> playback exists: the backend choice, what the registry measurement does and
> does not prove, the interaction contract, the audio/video split, the
> dependency and unsafe boundaries, and the milestone that proves the
> lifecycle before anything else is built.
>
> It is not a development log. Commit history carries progress; this carries
> the architecture facts a later agent has to honour without re-litigating
> them. Same standing as `ARCHIVE_BACKEND.md` and `IMAGE_VIEWER.md`.

---

## 1. Scope, and why the backend came first

`Toss_AGENTS.md` Phase 7 says *"Integrate the selected mature media
backend"* — and until 2026-10-01 no backend had been selected. Phase 7 was
therefore scheduled as **verification and decision before code**: media is
v0.1's largest architectural risk, and the decision had to rest on measured
capability on the Windows floor rather than on preference.

```text
play    pause    seek    volume    fullscreen
```

Those five are the minimum, from §18.4. "Do not build codec
implementations" and "keep raw FFI behind a safe backend wrapper" come from
the phase definition itself. **Do not turn v0.1 into a full media-player
project.**

---

## 2. D1: Media Foundation — the selected backend

Adjudicated 2026-10-01 (the full record of that decision):

```text
Phase 7 / D1
  Windows backend
    Media Foundation                    ✓ ACCEPT

  FFmpeg                                ✗ not selected
  system default player                 ✗ not a Toss backend

  Windows 10 19045 registry measurement
    required extensions                 8 / 8 registered
    actual codec playback               not proven by registry
                                        → corpus must verify

  windows-rs
    required MF leaf features           ✓ ACCEPT
    new crates                          0 expected
    Cargo.lock delta                    0 expected
    API > Windows 10 19045 floor        STOP / re-review

  raw MF
    behind safe backend wrapper         required
```

Why Media Foundation wins is the order in `Toss_AGENTS.md` §15 itself:

```text
Windows OS capability
        ↓
Media Foundation
        ↓
0 new crates · 0 sidecar · 0 bundled codec/runtime
single EXE preserved
        ↓
satisfies Phase 7's playback control
```

**FFmpeg is not entering the project now, and not early for Phase 8's sake
either.** "Might be useful later" is not a reason to take on complexity
today, and it collides with §44 (single EXE), §16 (size) and a licence
review (LGPL/GPL against Toss's MIT/Apache) all at once. A system default
player was refused for the same reason it is tempting: it hands `pause`,
`seek` and `volume` to somebody else's program, and Phase 7's five minimum
goals are Toss's to meet.

> **Superseded in part (2026-10-02, Phase 7.6).** The user adjudicated a
> bundled software HEVC decoder because Windows ships none and a real HEVC
> file was unplayable. FFmpeg is now vendored and statically linked **only**
> as the capability chain's last link (§9, Phase 7.6-C): single-EXE and the
> no-sidecar rule (§44) are preserved, the build stays LGPL with GPL
> components off, and the default build changes nothing. The rest of this
> paragraph — no codec-name routing, no second pipeline, no system default
> player — stands.

### The measurement, with its limit stated

What was actually measured, on the machine that *is* the floor:

```text
Windows 10 22H2 (19045) measurement:
the eight v0.1 media extensions have registered
Media Foundation ByteStream handlers.

Actual playback compatibility remains subject to
the codecs present in each media file and must be
validated with the Phase 7 playback corpus.
```

Registered handlers under
`HKLM\SOFTWARE\Microsoft\Windows Media Foundation\ByteStreamHandlers`:
`.mp4 .mkv .webm .avi .mov .mp3 .flac .wav` — 8 of 8, plus thirty-odd more
extensions the system also claims. **This evidence was enough to choose the
backend; it does not replace the playback corpus** (§8). A container is not
a codec: `.mkv` and `.mp4` carry whatever somebody muxed into them, and
"the OS can open the container" says nothing about the elementary streams
inside.

---

## 3. D2: the keyboard-only player

```text
Phase 7 / D2
  Space                                 play / pause
  Left / Right                          fixed-step seek
  Up / Down                             volume
  F                                     fullscreen (video)
  Esc / close                           stop + exit

  progress bar                          not v0.1
  volume control UI                     not v0.1
  playlist                              not v0.1
  subtitles UI                          not v0.1
  OSD                                   not v0.1
```

The same strategy Phase 6 used: prove Toss owns a reliable playback
lifecycle and a minimal interaction before building a media player. The
controls that are absent here are absent on purpose, not deferred
mysteriously — §40.

**Seek step: ±5 seconds, fixed.** Recorded here before implementation, as
required by that adjudication. No acceleration curve, no percentage-of-
duration jump, no key-repeat policy — a step a script and a person can both
predict.

---

## 4. One backend for audio and video; the console carries audio

Settle this before code, not during it:

- **Audio and video share the same Media Foundation backend/session
  abstraction.** No `AudioBackend`, no second pipeline for MP3/FLAC/WAV —
  a separate backend for files that differ only in which stream they carry
  is the kind of split `Toss_AGENTS.md` §42 warns against.
- **Presentation follows the content:**

  ```text
  video        → session → Toss video window → picture in the client area
  audio-only   → same session → no dummy black window
  ```

  An audio file gets **no meaningless window** — the console is the textual
  companion, exactly the judgement §12 reached for the image viewer: a
  graphic window exists only when the content itself needs one (§3).

- **The console summary looks like the image viewer's** (§12's format), and
  it stays honest by the same rule:

  ```text
  Toss — Media

  File      song.mp3
  Format    MP3
  Duration  03:42

  Playing

  Controls
    Space       Play / pause
    Left/Right  Seek
    Up/Down     Volume
    Esc         Stop and close
  ```

- **No metadata subsystem.** Duration (or anything else) is printed only if
  the session provides it as an ordinary part of doing its job. Toss does
  not grow a metadata parser so a console line can be longer — capabilities
  arrive from real needs, not from what a backend happens to expose.

---

## 5. Platform boundary

The Phase 6 shape, unchanged in kind:

```text
CLI / detection / dispatch
          │
          ▼
    handlers/media.rs         portable: picks the file, builds the request
          │                   no cfg, no unsafe, no Windows types
          ▼
    platform/media.rs         portable capability facade
          │                   the only #[cfg(all(windows, feature = "..."))]
          ▼
    platform/windows/media/   raw MF behind the safe wrapper
```

Same hard rules as `IMAGE_VIEWER.md` §3: no `HWND`, `HRESULT`, `IMF*`,
`WM_*` or any other Windows type above `platform/media.rs`, and
`tests/platform_boundary.rs` reads the sources to enforce it — because
`cfg`'d-out code never compiles on Linux, where the compiler could catch a
leak.

`Kind::Media` currently falls through to the info fallback with
`not_implemented` (exit 3). Wiring it to the media handler changes that on
Windows-with-the-feature only; everywhere else the answer stays exit 3 with
the same sentence (§8 of `IMAGE_VIEWER.md` records the equivalent red line
for images).

---

## 6. Dependency decision: windows-rs leaves for Media Foundation

Granted together with D1, under the rules Phase 6 established.

**The leaves P7-A actually needed — four, recorded as they landed:**

| leaf | why it is needed |
|---|---|
| `Win32_Media_MediaFoundation` | the capability itself |
| `Win32_System_Com_StructuredStorage` | `PROPVARIANT`, in `IMFMediaSession::Start` and `IMFMediaEvent::GetValue` |
| `Win32_System_Variant` | `IMFMediaSession::Start` is **not even emitted** without it — the method carries `#[cfg(all(StructuredStorage, Variant))]`, so its absence presents as "no such method", not as a missing type |
| `Win32_UI_Shell_PropertiesSystem` | `IPropertyStore`, in `IMFSourceResolver::CreateObjectFromURL`'s signature |

**Minimum supported client, verified from Microsoft Learn (2026-10-01), not
from memory** — the D1 condition, checked per declaration:

```text
MFStartup                                Windows Vista
IMFMediaSession::Start                   Windows Vista
IMFSourceResolver::CreateObjectFromURL   Windows Vista
MFCreateTopologyNode                     Windows Vista
MFCreateAudioRendererActivate            no separate Learn page (two candidate
                                         URLs 404) — the MF audio renderer is
                                         Vista-era; recorded as a gap rather
                                         than asserted
```

Every documented one is Vista — far under the 19045 floor — **so no API in
this milestone forced a re-choice.** The undocumentable one stays a noted
gap: if a later machine ever rejects it, the floor rule stops the milestone
rather than raising the floor.

Two facts Learn settled while the code was being written, both worth keeping
next to the calls they bless:

- `IMFMediaSession::Start`: `pguidTimeFormat` **may be NULL**;
  `pvarStartPosition` is a `PROPVARIANT` where **VT_EMPTY** means "start from
  the current position" — a *null* position is refused (`E_POINTER`,
  measured). The code passes an empty `PROPVARIANT`, which is that clause.
- `CreateObjectFromURL`: `dwFlags` **must contain** `MF_RESOLUTION_MEDIASOURCE`
  or `MF_RESOLUTION_BYTESTREAM`. Zero worked for five containers and the
  documented example passes the former, so the flag is what the contract
  says, not what happened to work.

- **Only the leaf features actually called** to reach the MF APIs used.
  Nothing widened for convenience.
- **0 new crates expected, `Cargo.lock` delta 0 expected.** The `windows`
  crate is already in the closure; this is more of its surface, and that is
  exactly what "widening" means — which is why it was decided rather than
  edited.
- **Every API's minimum supported client is recorded next to its use.**
  Any API above Windows 10 build 19045 **stops the milestone and forces a
  re-choice** — the floor is not raised quietly to make an API fit.

---

## 7. unsafe and FFI policy

Phase 7's own instruction: *keep raw FFI behind a safe backend wrapper*.

```text
platform/windows/media/...    every unsafe block of Phase 7
platform/media.rs             cfg only, no unsafe
handlers/ core/ dispatch/     zero unsafe, zero Windows types
```

The layering is `windows-rs declarations → backend wrapper → capability
facade → handler` (§32 of `Toss_AGENTS.md`), so a raw pointer never reaches
a handler. The documentation lints that guard this
(`clippy::undocumented_unsafe_blocks`, `rust::unsafe_op_in_unsafe_fn`)
apply unchanged.

The dangerous parts of this phase are not the key handling. They are
**MF's asynchronous lifetime**: COM ownership across `GetEvent`, session
shutdown ordering, and an event pump that must not outlive what it reads.
That is what the first milestone exists to prove (§9).

---

## 8. The playback corpus

The registry measurement (§2) chose the backend. **The corpus proves
playback.** Committed bytes are the fixture — the same rule
`tests/corpus/image/generate.py` states: generation may use whatever tools
are at hand, `cargo test` uses nothing but the committed files.

Nine committed samples, one per format §18.4 lists plus the one that must
fail:

```text
tone.wav      176,478 B   44100 Hz 16-bit stereo PCM   audio only
tone.mp3       16,970 B   LAME                         audio only
tone.flac      23,834 B   FLAC                         audio only
tone.mp4       18,016 B   H.264 + AAC                  video
tone.mkv       17,302 B   H.264 + AAC                  video
tone.webm      20,453 B   VP9 + Opus                   video
tone.avi       70,530 B   MPEG-4 + MP3                 video
tone.mov       18,067 B   H.264 + AAC                  video
truncated.mp4   6,005 B   mp4 cut inside its header — must not decode
```

All synthesised from the same one-second 440 Hz tone and the same 160x120
test picture, so format is the only variable between samples. Regeneration
is `generate.sh` (needs ffmpeg, **generation only** — `cargo test` uses the
committed bytes and nothing else, the rule `image/generate.py` already
states); ffprobe confirms all eight parse and that `truncated.mp4` fails
with `moov atom not found`.

---


### First playback pass (P7-A, measured on the floor machine)

This is the second layer of evidence the D1 limitation asked for — the
registry said the handlers exist; this says what an actual session does:

```text
tone.wav    exit 0   played to MEEndOfPresentation
tone.mp3    exit 0   played
tone.flac   exit 0   played
tone.mp4    exit 0   played
tone.mov    exit 0   played
tone.mkv    exit 3   MF_E_INVALIDMEDIATYPE, in the event pump
tone.webm   exit 3   MF_E_INVALIDMEDIATYPE, in the event pump
tone.avi    exit 3   MF_E_INVALIDMEDIATYPE, in the event pump
truncated   exit 6   MF_E_INVALID_POSITION, while opening
```

**8 of 8 containers open** — the bytestream handlers the registry listed
really do create sources. **5 of 8 play to the end on P7-A's topology**,
which is deliberately audio-only (§9): the three that fail do so *after* a
session exists and playback has started, with a media type the audio
renderer will not take — the video-sink boundary this milestone said it
would not cross. Those three are the video milestone's input, not a defect
in the lifecycle. Whether a container-specific splitter detail also
participates (mp4 and mov are video files too, and they pass) is exactly
what the next milestone measures rather than assumes.

## 9. Milestones

**P7-A — the lifecycle, and nothing else.** Deliberately not "the player":
before a window, before a key, the phase must prove the part that is
actually dangerous.

```text
Media Foundation startup/shutdown
        ↓
safe MediaBackend lifetime
        ↓
open a real corpus media file
        ↓
establish a playback session
        ↓
receive / translate asynchronous events
        ↓
clean teardown
```

MF ownership, COM lifetime, the async event pump and error mapping — proven
correct first. Video window, keyboard controls and the console companion
come in later milestones, and **P7-A does not grow into them sideways**.

**P7-A complete (2026-10-01).** Each of the six steps, measured on the
floor machine:

```text
MF startup / shutdown           RAII pair, balanced on every path out
safe MediaBackend lifetime      MediaFoundation + Session, Drop as the net
open a real corpus file         tone.wav through the source resolver
playback session                MFCreateMediaSession → SetTopology → Start
asynchronous events             GetEvent loop to MEEndOfPresentation,
                                then to MESessionClosed after Close
clean teardown                  exit 0 in ~1.1 s for a 1.0 s file
```

The error mapping was pinned by running the failures through it — the
three numbers §24 tables, from the real binary:

```text
toss <truncated.mp4>      exit 6   corrupt, while opening
toss play Cargo.toml      exit 3   unsupported, MF found no format it knows
toss play <directory>     exit 2   not a media file, before any media code
toss <tone.wav>           exit 0
```

Three wrong turns are recorded because each taught something the code now
says out loud: a source node missing its presentation descriptor
(`MF_E_TOPO_MISSING_PRESENTATION_DESCRIPTOR`), then missing its stream
descriptor (`..._STREAM_DESCRIPTOR`), then a null start position
(`E_POINTER`). The fix for each is a comment at the call it fixed.

An `#[ignore]`d test — `plays_a_tone_all_the_way_to_its_end` — carries the
lifecycle into `cargo test -- --ignored` on any machine with a sound card;
CI runs the four failure paths instead, because a runner has no audio
endpoint and a red build there would say more about the runner than about
Toss.

---


**P7-B complete (2026-10-01).** The video path, measured on the floor
machine:

```text
8 of 8 corpus formats play to the end, exit 0    (wav mp3 flac mp4 mkv webm avi mov)
truncated.mp4                                    exit 6, while opening
video window appears, EVR paints                  6/6 sampled pixels non-black
audio-only files                                  still windowless (D2) — P7-A's
                                                  blocking pump, unchanged
```

### The lesson: three numbering domains, one attribute name

P7-B spent most of its experiments on a bug that presented as *two*
independent failures — `MF_E_STREAMSINKS_FIXED` on one container,
`MF_E_TOPO_CODEC_NOT_FOUND` on another — and was neither:

```text
MF_TOPONODE_STREAMID on a SOURCE node
    = which stream of the source this node stands for (a PD index)
MF_TOPONODE_STREAMID on an OUTPUT node
    = which stream sink of the *renderer* — default 0 when omitted
source stream identifier (IMFStreamDescriptor::GetStreamIdentifier)
    = something else again, and belongs to nobody's node
```

The code set the **PD index on both node kinds**. Renderers here (EVR, the
audio renderer) are fixed-sink devices with **sink 0 only**, so any branch
whose stream happened to sit at PD index 1 — which for MP4 on this machine
means the *video* stream, because MF enumerates MP4 as audio-first while
ffprobe reports container order — asked for a sink that does not exist. The
two "modes" were the two containers' different stream orders hitting the same
mistake.

Verified against Microsoft's own sample
(`Windows-classic-samples/.../protectedplayback/Player.cpp`) and the
"Creating Source Nodes" / "Creating Output Nodes" pages: the official
source node sets **exactly three** attributes (SOURCE, PD, SD), and the
official output node **never writes a stream id at all** — its
`GetStreamIdentifier` call exists *"just for debugging"*, and the omitted
attribute means sink 0. After deleting both writes, every format above went
green at once.

Also worth keeping: **`MF_E_STREAMSINKS_FIXED` (0xC00D4A3B)** is the
sink-side complaint ("these stream sinks are fixed, do not add or remove
them") — when a topology asks a fixed sink for a stream it does not have,
this is what it says.


### Unresolved compatibility case: `E:\Movie\教室别恋...mkv` (6.92 GB)

Kept as the user's real-world sample and **not** worked around
(`MEDIA_PLAYBACK.md` is also where the "no more MF special cases" ruling
lives):

```text
the file is HEVC (ffprobe: hevc, level 4.1, yuv420p) + DTS/AC3 audio
both the full topology and the video-only retry answer
    MF_E_TOPO_CODEC_NOT_FOUND  ->  exit 3 "unsupported format"
C:\Windows\System32 ships no *hevc* decoder file
a video-only remux (-c copy, no re-encode) fails identically
    -> the container, the multi-track layout and the retry are exonerated
```

So the verdict is what §2's limitation already says: **the machine has no
software HEVC decoder**, and Toss reports that as §24's 3 rather than as a
damaged file. What would change it — a bundled software decoder, hardware
MFTs — is exactly the Phase 7 capability investigation, and is not a reason
to add a branch here.
### Measured data (release, `--locked`, both feature sets)

| milestone | `--all-features` | without features | change |
|---|---|---|---|
| end of Phase 6 | 700,928 | 206,848 | — |
| P7-A, the lifecycle (`e6010eb`) | 724,480 | 206,848 | +23,952 / 0 |
| P7-B, video path (`6e79763`) | 741,376 | 206,848 | +16,896 / 0 |

The Phase 7.6-C software fallback measures **3,589,632 B** `--all-features`
(dynamic CRT, worker worktree) against **206,848 B** with no features. The
jump is the FFmpeg decode core finally being *linked*: Slice 1 left the
vendored library reachable only from tests, so the linker dropped it; Slice
3 calls it from production, and the decoder is now in the binary. See
`docs/HEVC_PLAYBACK_WORK_REPORT.md` §5 for the full command record.

`Cargo.lock` untouched across Phase 7 so far — the four console leaves
accepted with D1 are still the whole dependency change, and a build that
never asked for `media` still does not carry any of it (206,848 B, byte for
byte Phase 6's).
### Choices inside P7-B, stated once

- **The event pump is a timer + `GetEvent(MF_EVENT_FLAG_NO_WAIT)`** on the
  window's thread, not the `BeginGetEvent` callback the Microsoft sample
  uses: video needs a message pump to repaint at all, and a pump that blocks
  on MF events cannot repaint. One thread, no cross-thread marshalling, and
  every event still consumed — at worst 50 ms late, which no one can see.
- **The window is 640x480 and the frame is letterboxed into it.** Reading
  `MF_MT_FRAME_SIZE` is a packed two-value attribute this milestone chose not
  to risk; fitting the window to the frame (and fullscreen) is P7-C/D work.
  Observed: the client rect came back 412x282 on one run rather than the
  requested size — recorded here rather than explained, to be looked at when
  window sizing becomes a real concern.
- **Audio stays on P7-A's blocking pump with no window** — D2 by
  *construction*, not by hiding a window that exists.
---

**P7-C complete (2026-10-01).** D2's five keys, on the real machine — an
8-check probe, four of the five key behaviours automatable (volume's *effect*
is a person's ears; what is asserted for it is that the keys disturb
nothing, while the level clamp itself lives in the backend):

```text
Space              pauses a 1s file (it is still there 1.5s later), and
                   resumes to a clean exit 0
Left / Right       seeks by the fixed 5s step; past the end of a 1s file it
                   ends rather than hangs (see the boundary below)
Up / Down          volume 10% a step, clamped 0.0..=1.0 in the backend;
                   playback undisturbed, clean exit afterwards
F                  fullscreen covers the screen exactly (1707x960 measured
                   against GetSystemMetrics), F restores the saved style and
                   rectangle, Esc stops and exits 0
```

Two things this milestone had to fix to be honest:

- **Closing mid-play used to report a corrupt file.** `IMFMediaSession`
  emits events *during* shutdown whose status is a failure — measured,
  `MF_E_CANNOT_CREATE_SINK` — and the close-wait read them as playback
  errors, so pressing Esc on a healthy file answered exit 6. The wait now
  distinguishes "waiting for playback" (failures are the report) from
  "waiting for the close itself" (failures are the noise of closing), which
  is a semantic difference rather than a swallowed error.
- **Seeking past the end used to hang.** The session accepted a position
  beyond the presentation and then had nothing to play, so the window just
  sat there. The presentation's length is read once from the presentation
  descriptor (`MF_PD_DURATION`) and every seek is clamped into it: asking
  for the end lands on the end.

**Known boundary, recorded rather than papered over:** on a file whose
length *is* the step (every corpus sample is one second long), a seek to the
very end can surface as exit 6 — "corrupt" is the wrong word for "you asked
for the last frame". Real files are minutes long and never meet the edge
this way; when they do, the right answer is a quiet stop at the end, which
is a small change to `seek_to` and belongs with whoever next touches
seeking.

**No new windows-rs feature was needed for P7-C**: the virtual keys live in
`Win32_UI_Input_KeyboardAndMouse` (accepted with M5), fullscreen uses
`GetWindowLongPtrW`/`SetWindowPos`/`GetSystemMetrics` (already present), and
the volume interface sits inside `MediaFoundation` itself — the Audio-module
`IAudioStreamVolume` was never required, because MF exposes
`MR_POLICY_VOLUME_SERVICE` as a service.
---

### P7-B closure round (2026-10-01)

The follow-up after the three-bug fix landed, driven by the real-machine
report and finished before any codec investigation began:

```text
temp event logging removed          the diagnostics earned their keep and left
8-format regression                 wav mp3 flac mp4 mkv webm avi mov = exit 0,
                                    truncated.mp4 = exit 6
p7c smoke (three runs)              8/8: pause/resume, fullscreen, seek-past-end,
                                    volume keys, Esc
audio-only files                    no window for the whole playback (D2), exit 0
F = fullscreen                      window covers the monitor exactly
                                    (2560x1440 measured), restores its previous
                                    geometry on the second press, Esc exits 0
fmt + clippy (both) + tests         Windows and Linux, both feature sets, green
```

**Full screen, done the way the API prescribes.** `SetFullscreen` switches
the *renderer* into D3D exclusive mode; the application, by the same
document's words, must "resize the video window to cover the entire area of
the monitor", make it topmost and give it the focus — restoring the geometry
on the way out. That split is now what the code does: the backend owns the
switch, the player owns the geometry, and **the window style is never
touched** — driving it to `WS_POPUP` was what made the first attempt's edges
look like another operating system's. The renderer's transition is
asynchronous (measured: settled between 0.3s and 1.2s), so anything reading
the rectangle has to wait for it.

**Volume is best-effort.** `MR_POLICY_VOLUME_SERVICE` answered
`E_NOINTERFACE` in one measured state, and a level Toss cannot adjust is not
a reason to stop someone's playback: the key now does nothing rather than
ending the session. The console companion will have a place to say so when
it exists.

**One observation, recorded not fixed:** after a fullscreen round trip
(EVR in and out of exclusive mode), a *subsequent* instance's clean close
took longer than the usual ~1.3s — within a 12-second budget, but past the
8-second one a probe first allowed. Slow, not stuck; worth noticing if a
future probe starts timing closes.

**EVR is legacy, and Microsoft says so.** Every page touched in this work
carries the banner recommending `IMFMediaEngine` or `MediaPlayer` for new
code. The Media Session + EVR path Toss is on remains functional and is what
D1 chose, but the recommendation belongs on the record before Phase 8 or a
renderer change reopens the question — it is a *documented* migration path,
not a surprise for later.
---

**Phase 7.6-C complete (2026-10-02).** The software HEVC fallback — the
capability chain's third link, after Media Foundation's `all → video-only`
retry both refuse an HEVC file with `MF_E_TOPO_CODEC_NOT_FOUND`. Native
first, capability-driven, no codec-name routing (`docs/Phase76_Fallback_
Boundary_Design.md` §4): Media Foundation still plays every file it can, and
the bundled decoder is reached **only** through a typed
`TossError::UnsupportedFormat` from the open, the probe or a spent MF
attempt — never a missing file, a permission wall, a damaged file or a
systemic failure, each of which stays its own terminal verdict (design §3).

```text
toss <hevc.mkv>  (machine without an HEVC MFT)
    MF all streams        -> UnsupportedFormat (MF_E_TOPO_CODEC_NOT_FOUND)
    MF video-only         -> UnsupportedFormat
    software (FFmpeg)     -> decodes, GDI letterbox into 640x480, exit 0
toss <tone.wav>..<tone.mov>  unchanged: MF plays them, software never runs
truncated.mp4 -> 6   Cargo.toml -> 3   missing -> 4   directory -> 2
```

Only a capability refusal allows a retry. The software player drives
decoding and painting from the window thread. FFmpeg chooses its internal
decoder worker count. Playback is **silent video only**. The console
reports this when playback starts. `Up` and `Down` have no effect.
`Space` pauses, `F` toggles fullscreen, and `Esc`, `X` or closing the window
exits with code 0.

The clock follows presentation timestamps using `std::time::Instant`.
The first decoded picture sets the initial media timestamp. Elapsed
time starts when the initial `UpdateWindow` returns, so window creation
and the first paint cannot consume the start of the clip.
The visible picture and one picture of lookahead occupy two reusable
BGRA buffers. When playback falls behind, one timer tick can promote up
to four due pictures. After promoting a picture whose display interval
has already ended, the player checks for queued keys, mouse buttons or
posted messages before starting another decode. If any are waiting,
it draws the latest picture promoted so far and returns to the message
loop. An on-time picture still gets its usual lookahead. Only the last
picture promoted in the tick is drawn, including at EOF.

For adjacent timestamps up to 20 ms apart (50 fps or faster), the
message loop can also wait for the next picture's presentation time.
It subtracts time spent decoding and drawing since the last clock sample.
An unnamed high-resolution waitable timer wakes the loop for one
additional `WM_TIMER` message. Input interrupts the wait. The handler
checks the clock again before promoting a picture.

The regular window timer stays active if the extra timer is unavailable
or a wait fails. Pausing, seeking and reaching EOF disable the extra
wait. The `media` feature enables `Win32_System_Threading` for the timer
and `Win32_Security` for its creation signature in the existing `windows`
crate. The player makes no system timer resolution request.

The software path limits each side to 16,384 pixels and each packed
BGRA picture to 144 MiB. An output slot can briefly hold both its old
allocation and a replacement when dimensions change. The decoder also
holds reference pictures and worker state. The per-picture limit does
not bound total process memory or establish 8K playback performance.

`Left` and `Right` seek five seconds from the visible picture, clamped to
the file. Repeating a pending target keeps the decoder's progress. A
different target replaces it. Each seek tick allows four pictures,
including while paused. The visible frame's area determines whether
the player can start more pictures during that tick.

| Visible area in pixels | Maximum pictures per tick | Start extra pictures while elapsed time is |
| --- | ---: | --- |
| 1 through 1920 × 1080 | 16 | Under 10 ms |
| Above 1920 × 1080 through 3840 × 2160 | 8 | Under 2 ms |
| Larger or unknown | 4 | No extra pictures |

The player rechecks the time before each extra picture. A single decode
can exceed the time limit. The visible picture estimates cost even when
the seek crosses a resolution change. Pictures ending at or before the target
still count toward that budget and pass the size checks. They
advance decoder state, timestamps and frame numbers without allocating
or filling a BGRA buffer. The picture covering the target or the first
one after it replaces the visible picture.

The FFmpeg boundary keeps all `av*` types in the C shim and silences
`av_log`. The build checks `config.h` for `CONFIG_GPL 0` and
`CONFIG_NONFREE 0`. The local report `docs/HEVC_PLAYBACK_WORK_REPORT.md`
records the original commands, exit codes and measured sizes.

#### Windows software seek measurements (2026-12-15)

A local probe used two BGRA buffers and compared the decoder shims at
`dfcbef5d` and `790fda15`, linked to the same FFmpeg libraries.
Each eight-second clip had one keyframe. After one warm-up per version,
five runs per version in alternating order measured a seek to 5 s and a
return to 2.0123456 s. Times are medians from the seek call through the first
retained picture. They exclude timer waits and GDI drawing.

| Clip | Preroll pictures at 5 s | To 5 s, before → after | Return, before → after | Peak working set, before → after |
| --- | ---: | ---: | ---: | ---: |
| 1080p60 | 300 | 282.7 → 152.4 ms | 137.6 → 89.3 ms | 136.4 → 136.6 MiB |
| 4K30 10-bit | 150 | 1300.7 → 737.6 ms | 694.0 → 280.8 ms | 769.7 → 770.1 MiB |

Peak working set covers the whole probe process and stayed roughly
flat. Across six clips, including one with a resolution change, the
landing and following pictures matched in timestamp, duration, index
and pixel hash. The tests also cover repeated seeks while paused,
changing targets, catch-up and the final picture at EOF.

#### Windows software playback in a 640 × 480 window (2026-12-15)

The window probe ran the software player on an inactive Win32 desktop.
It paused on the first picture, posted Right and timed the interval from
posting `WM_KEYDOWN` until `StretchDIBits` returned for the picture at
5 s. For the repeat case, a 33 ms timer posted additional Right messages
after 100 ms. The measurement includes message dispatch, timer waits,
decoding and GDI submission. Physical keyboard latency, desktop
composition and display scanout are outside the measurement.

Five runs per build and mode alternated the order of the two builds.
Both eight-second clips landed at exactly 5 s in every run.

| Clip | Single press, 4989dcef → 16eef8ab | Repeated press, 4989dcef → 16eef8ab |
| --- | ---: | ---: |
| 1080p60 | 1176.4 → 317.7 ms | 1189.8 → 335.1 ms |
| 4K30 10-bit | 823.8 → 968.4 ms | 842.9 → 848.2 ms |

These are medians. The 1080p60 seek took 20–23 ticks, down from 76.
More work per tick can delay input within that tick. The longest 1080p60
seek tick in the updated build took 37.6 ms.

Extending the batch to 4K gave inconsistent results in a separate
ten-pair trial, so both builds in the table keep the four-picture limit
at 4K. Both took 38 ticks. The higher single-press median remains
unexplained. The individual 4K single-press times ranged from 748 to
1134 ms before the change and 785 to 1052 ms after it.

In three paired runs of uninterrupted 4K playback, each build drew
239–240 distinct timestamps out of 240 and always drew the last frame.
The updated build's median interval between draws was 31.5–32.1 ms
across runs, with a 95th percentile of 46.1–48.6 ms and a maximum of
66.0 ms. Both versions sometimes skipped intermediate pictures while
catching up.

#### Where the 4K seek time went (2026-12-15)

A follow-up probe timed calls on the window thread for 12 alternating
pairs of single presses on the same 4K30 clip. Each seek landed at 5 s
after 38 ticks and 168 video packet submissions with 16 decoder threads.
These are **means in milliseconds** so the rows can be added. The gap
includes the wait for the first timer tick and time between ticks after
the key message reached the window.

| Window-thread interval | 4989dcef | a421154b |
| --- | ---: | ---: |
| Key dispatch | 0.68 | 0.61 |
| Gaps outside timer callbacks | 336.23 | 213.25 |
| Seek and decoder flush | 3.78 | 4.86 |
| Packet reads | 16.46 | 20.99 |
| Decoder send and receive | 334.89 | 537.37 |
| Convert and publish the landing picture | 9.65 | 11.75 |
| GDI stretch | 22.02 | 25.98 |
| Other time inside ticks | 5.06 | 4.55 |
| **Key post to GDI return** | **728.78** | **819.36** |

Most of the difference occurred inside `avcodec_send_packet`. FFmpeg
can retrieve a decoded picture there and wait for a frame worker
(`third_party/ffmpeg/libavcodec/decode.c` and `pthread_frame.c`).
Workers also run between ticks. These times measure how long the window
thread spent in each call and cannot separate CPU work from worker waits.

Two copies of the same executable differed by up to 184 ms within a pair
over ten rounds. Fixed counts of 6, 8 and 12 workers showed no consistent
advantage over automatic selection on this machine. The cause of the
run-to-run variation remains open.

`6e1e7c88` checks elapsed time only when an extra picture is eligible.
This removes 188 clock reads for this 4K seek without changing the
four-picture limit. In a separate 12-pair check against `a421154b`,
single-press medians went from 742.0 to 763.6 ms and repeat medians from
719.4 to 727.3 ms. The change did not demonstrate a latency improvement.

#### 4K seek latency and decoder CPU time (2026-12-15)

A separate instrumented build tracked the 16 FFmpeg frame workers from
the end of the seek flush through the landing draw. It summed kernel
and user time from `GetThreadTimes` and timed condition waits for reference
frame progress. On the original long-GOP clip at `db9d9f8c`, the workers
used a median 4.60 CPU seconds and spent 0.75 aggregate seconds waiting
for reference progress. Tasks overlap across cores. Neither sum can be
added to wall time. The 12 measurements include a second container with
identical video packet hashes, timestamps and keyframe flags.

In those runs, waits for decoder setup and completed output accounted
for 95% of the window thread's total time inside send and receive calls.
Median time outside timer callbacks was 503 ms per seek. Median total
latency was 660 ms.
The probe helps locate waits in these runs. It cannot explain all of
the variation seen in the earlier trials.

The table compares `db9d9f8c` with `f5640c8d` on eight-second 3840 × 2160
clips at 30 fps. Each window latency is the median of six alternating
pairs from posting Right to GDI return at 5 s, using the original FFmpeg
libraries. CPU figures come from five separate pairs with instrumentation.
The long-GOP clips have a single keyframe. The short-GOP variant has a
keyframe every two seconds, so it starts decoding at 4 s.

| Clip | Single press (ms) | Repeated press (ms) | Frame worker CPU (s) |
| --- | ---: | ---: | ---: |
| 10-bit motion, long GOP | 668 → 558 | 644 → 597 | 5.59 → 5.91 |
| 8-bit motion, long GOP | 621 → 371 | 620 → 387 | 2.39 → 3.42 |
| 10-bit static bars, long GOP | 650 → 486 | 648 → 505 | 3.56 → 4.77 |
| 10-bit motion, short GOP | 193 → 184 | 189 → 184 | 1.80 → 1.81 |

The two-millisecond rule reduced latency in all 36 long-GOP pairs.
For 8-bit motion, decoder CPU time increased by 43%. On 10-bit motion
with key repeat, the median longest tick rose from 64 to 69 ms. The
short-GOP repeat case improved in only three of six pairs. Regular
playback and decoder thread selection are unchanged.

#### Cancelling a Windows software seek (2026-12-17)

During a seek, the player checks the window thread's queue after
skipping a non-video packet, receiving a request for more decoder input
or discarding a preroll picture. A pending key, mouse button or posted
message ends the tick. The message loop handles it after the player
releases its mutable borrow of the playback state. A repeated target
resumes the seek at the current reader position. Only decoded pictures
count against the picture budget. A single FFmpeg call can still delay
cancellation.

The probe compared `3a827cec` and `9bbb163d` on one eight-core Windows
host. It used one logical processor on each of two or four distinct
cores, or all 16 logical processors. It verified the process affinity
mask and FFmpeg's CPU count before opening the file. These limits model
available parallelism on this host. They cannot reproduce the clocks,
cache or power limits of a smaller machine.

On an inactive desktop, the probe paused the 4K30 10-bit long-GOP motion
clip and posted Right to seek from the first picture to 5 s. Another
thread posted Esc after a requested delay of 5 ms (early) or 125 or
251 ms (later) from the first seek tick. Scheduling delayed some posts,
especially with two processors. The table gives median milliseconds
from the actual Esc post, before → after, across five early and ten
later trials per build and processor count.

| Logical processors | Early Esc to WM_DESTROY | Later Esc to WM_DESTROY | Early Esc to playback return |
| ---: | ---: | ---: | ---: |
| 2 | 60.30 → 17.70 | 22.67 → 8.40 | 109.85 → 60.46 |
| 4 | 56.63 → 30.49 | 7.65 → 5.02 | 107.77 → 72.43 |
| 16 | 64.15 → 2.11 | 2.99 → 3.16 | 142.41 → 107.29 |

All 90 cancellations kept the initial picture until window destruction.
The longest early interval to `WM_DESTROY` on the updated build was
45.2 ms. Playback returns later because it also cleans up the decoder.

Without cancellation, all 96 trials drew the 5 s picture. Each cell
below gives medians from eight alternating pairs in two batches of four.
The repeat trial used a 33 ms timer to post more Right messages starting
after 100 ms. Latency runs from the first Right post to GDI return,
excluding physical key input and desktop composition. CPU seconds sum
kernel and user time for the whole process from just before the pause
request through the landing draw (`GetProcessTimes`). This includes
more threads than the worker-only measurements above.

| Logical processors | Single press (ms) | Process CPU (s) | Repeated press (ms) | Process CPU (s) |
| ---: | ---: | ---: | ---: | ---: |
| 2 | 1491 → 1570 | 2.68 → 2.75 | 1500 → 1501 | 2.73 → 2.70 |
| 4 | 858 → 878 | 3.23 → 3.20 | 944 → 968 | 3.37 → 3.39 |
| 16 | 597 → 621 | 6.54 → 6.22 | 655 → 597 | 6.30 → 6.33 |

Early cancellation improved at all three processor counts. Single-press
latency medians rose by 2–5%. Repeat latency and process CPU time varied
in both directions across the three configurations.

#### Message queue and decoder shutdown costs (2026-12-17)

To isolate the queue check, one instrumented build of `65d57d1f` ran
eight alternating pairs per processor count with the check enabled and
bypassed. Both modes kept the same packet boundaries and picture limits.
The clip, affinity masks and single Right press were the same as above.
All 48 seeks landed at 5 s. None yielded to a message.

| Logical processors | Checks per seek | Total check time (ms) | Landing with checks (ms) | Landing without checks (ms) | Pairs faster with checks |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 154 | 2.34 | 1473 | 1513 | 6/8 |
| 4 | 156 | 1.15 | 801 | 835 | 4/8 |
| 16 | 167 | 2.25 | 565 | 567 | 3/8 |

Times are medians. The check timer includes the status query and
instrumentation overhead. Bypassing the check gave no consistent gain
within pairs. This comparison cannot explain the full 2–5% difference
between revisions above. The player keeps checking the queue when it
skips a packet, needs more input or discards a picture.

A second probe timed shutdown in five trials per row. A helper posted
Esc after a requested delay of 5 or 251 ms from the first seek tick.
All 30 cancellations kept the initial picture. Another 15 trials posted
Esc after drawing the target. The table gives independent medians in
milliseconds. The last three columns measure work inside
`avcodec_free_context` and overlap the first two timing columns.

| Logical processors | Esc timing | WM_DESTROY to playback return | Free codec context | Wait for idle workers | Join threads | Release main frame pool |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 2 | 5 ms | 24.1 | 9.2 | <0.01 | 0.16 | 5.5 |
| 2 | 251 ms | 26.1 | 15.9 | <0.01 | 0.17 | 12.0 |
| 2 | After draw | 30.0 | 16.2 | <0.01 | 0.15 | 12.4 |
| 4 | 5 ms | 20.2 | 12.2 | <0.01 | 0.31 | 7.1 |
| 4 | 251 ms | 36.5 | 22.0 | 1.52 | 0.29 | 12.1 |
| 4 | After draw | 34.1 | 21.4 | <0.01 | 0.25 | 13.2 |
| 16 | 5 ms | 53.0 | 39.0 | <0.01 | 1.08 | 26.0 |
| 16 | 251 ms | 80.8 | 61.3 | 9.24 | 1.10 | 33.3 |
| 16 | After draw | 56.3 | 45.1 | <0.01 | 0.85 | 29.9 |

FFmpeg created 3, 5 and 16 frame workers respectively. In the 16-worker
late cancellation trials, releasing the main frame pool in
`ff_codec_close` took 33.3 ms. The workers' individual codec close
callbacks took another 15.9 ms in aggregate. Waiting for workers to
finish decoding and joining their threads were separate operations in
`ff_frame_thread_free`. Joining alone accounted for only 1.1 ms.
Playback still releases the decoder and its buffers before returning.

#### Frame pool memory and worker count (2026-12-17)

An instrumented build of `4e135f04` counted outstanding bytes requested
for video planes in FFmpeg's default frame pools, including padding and
idle buffers retained for reuse. Each trial started a fresh process.
The peak working set (`GetProcessMemoryInfo`) covers the whole process,
including resident decoder buffers, worker state and BGRA output.
The two peaks can occur at different times and must not be added.

The same Windows host used all 16 logical processors. Automatic selection
created 16 frame workers. The probe also tried 12 and 8 workers in all six
possible orders across six rounds per clip. Each row gives medians for
a single Right press on a paused 4K30 clip. Pool release measures the
main frame pool in `ff_codec_close`. Shutdown runs from `WM_DESTROY` to
playback return after drawing the target and includes pool release.

| Clip | Workers | Peak pool (MiB) | Peak working set (MiB) | Seek (ms) | Pool release (ms) | Shutdown (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 10-bit, long GOP | 16 | 502 | 783 | 648 | 40.5 | 77.0 |
| 10-bit, long GOP | 12 | 406 | 640 | 633 | 29.7 | 54.4 |
| 10-bit, long GOP | 8 | 311 | 497 | 692 | 22.3 | 42.9 |
| 8-bit, long GOP | 16 | 251 | 530 | 389 | 17.7 | 46.2 |
| 8-bit, long GOP | 12 | 203 | 435 | 473 | 14.6 | 39.1 |
| 8-bit, long GOP | 8 | 155 | 340 | 558 | 11.7 | 32.9 |
| 10-bit, short GOP | 16 | 490 | 770 | 195 | 40.7 | 75.4 |
| 10-bit, short GOP | 12 | 406 | 640 | 215 | 28.0 | 53.1 |
| 10-bit, short GOP | 8 | 311 | 497 | 191 | 20.4 | 41.0 |

All 54 seeks and a separate 36 trials comparing 14 workers with automatic
selection landed at 5 s. On the 8-bit clip, each lower worker count took
longer in all six pairs. With 14 workers the median rose from 390 to
414 ms. On the long-GOP 10-bit clip, 12 workers reduced median shutdown
after cancellation from 81.9 to 63.4 ms in six trials per setting with
Esc requested after 251 ms. All 18 cancellations across 12, 14 and 16
workers preserved the initial picture.

In three uninterrupted runs per setting on that 10-bit clip, automatic
selection drew all 240 pictures each time. The 14-worker runs drew
239–240 and the 12-worker runs drew 235–240. All drew the final picture.
The lower memory use and faster shutdown came with some slower seeks
and missed draws. Production keeps FFmpeg's automatic worker selection.

With automatic selection, three 1080p60 8-bit playback trials peaked at
a median 62.8 MiB in frame pools and 148.9 MiB in the working set. They
drew 455–477 of 480 pictures, including the last. Three separate seeks
landed at 5 s. A 36-picture clip switching from 320 × 180 to 480 × 272
and back drew every picture in three runs, with median peaks of 7.7 and
32.6 MiB respectively. Every trial released all tracked plane allocations.

The small [Main10 regression fixture](tests/corpus/media/hevc-resize.mkv)
also changes from 192 × 128 to 256 × 96. The pixel count stays constant
while the row stride changes. The test checks both output slots and
verifies that decoding ahead leaves the displayed pixels intact.

#### Windows 1080p60 presentation timing (2026-12-17)

Four initial runs of `bb7d3c33` decoded all 1,920 pictures. The player
skipped drawing 48 while catching up. Before each skip, consecutive
timer callbacks started more than 17 ms apart (median 30.0 ms). None
of those preceding callbacks took more than 16.7 ms. Moving the start
of the clock past the first paint or requesting 1 or 5 ms timer
resolution still left missed draws on this host.

Eight alternating pairs compared `bb7d3c33` and `259b6252` on an
eight-second 1080p60 8-bit HEVC clip. Each instrumented process ran
the software player in a 640 × 480 window on an inactive Windows desktop.
Draw times mark GDI return for distinct presentation timestamps. They
exclude composition and physical display refresh. Each value below is
the median of the eight per-run measurements, including the slowest run.

| Metric | Regular timer | With frame deadlines |
| --- | ---: | ---: |
| Distinct pictures drawn out of 480 | 470 | 480 |
| 95th percentile of draw intervals (ms) | 30.8 | 18.5 |
| Timer callbacks per run | 510.5 | 971 |
| Probe process CPU time (s) | 4.49 | 4.77 |
| Read and decode calls on the window thread (ms) | 31 | 28 |
| Convert and publish BGRA (ms) | 302 | 279 |
| GDI stretch (ms) | 2995 | 3067 |
| Time between timer callbacks (ms) | 4619 | 4591 |

The last four rows sum intervals during timer-driven playback within
each run. Decoder workers also run outside the window thread's decode
calls. Process CPU time includes their work, startup, shutdown and
writing the timing events. More callbacks generate more events.

Frame deadlines improved the draw count in seven pairs. Six runs drew
all 480 pictures, one drew 476 and one drew 396. In the 396-picture
run, the longest callback took 201 ms, including 180 ms in read and
decode calls and 18 ms in GDI. The cause of that stall remains open.
Across all eight runs the regular timer drew 3,753 pictures and the
new version drew 3,752. The improvement in typical spacing costs more
wakeups and about 6% more median process CPU time on this clip.

Five separate trials posted pause, resume and Esc from another thread.
No new picture appeared during the pause and all five resumed drawing
before Esc closed the window. A forced fallback run drew 470 pictures
and reached the last timestamp. In one 4K30 comparison both versions
drew all 240 pictures.

#### CPU time, stalls and input during catch-up (2026-12-17)

On the same 1080p60 clip, six alternating pairs sampled process and
window-thread CPU time only at entry to and return from software playback.
With no per-frame tracing, median process CPU time rose from 4.67 s at
`bb7d3c33` to 4.84 s at `f99af78d`. Four pairs showed an increase.
Window-thread CPU time rose from 3.01 to 3.22 s. Playback took about
8.07 s in both versions.

The earlier 201 ms callback spent 178 ms in the fourth decode before
BGRA conversion. That trace cannot distinguish reading from waiting for
the decoder. Further runs at `f99af78d` timed packet reads, decoder
calls, worker waits and GDI separately with 16, 4 or 2 logical processors
available. One read took 328 ms. In another run, 123 of 124 ms inside
a packet send went to waiting for worker setup. A 256 ms GDI stretch
used about 31 ms of window-thread CPU time. These stalls occurred in
different calls. Their underlying causes remain open.

To simulate a late callback, the probe moved the previous tick's
timestamp back by 100 ms, then posted Esc as the first decode of the
tick completed. Across eight alternating pairs, `f99af78d`
decoded three more pictures each time. `cd05cd27` drew the ready picture
and handled Esc without decoding another one. Median time from post to
key handling fell from 15.0 to 8.9 ms. This change cannot interrupt a
decoder or GDI call already in progress.

An initial experiment checked the queue after every promotion with
budget left. Process CPU time increased in all four pairs. The shipped
check runs only during catch-up. In four fresh pairs without per-frame
tracing, median process CPU time was 6.29 s before and 6.06 s after.
The runs varied too much to establish a CPU saving.

In six further pairs without input, two per processor count, both
versions decoded all 480 pictures per run. The updated build drew fewer
pictures in five pairs (2,071 versus 2,199 draws in total). No tick
ended early for queued input in those traces. The change improves
responsiveness in the controlled Esc test. Smooth playback under these
conditions remains unresolved.

#### Window setup and GDI timing (2026-12-17)

Eight alternating pairs at `1280eed5` compared the usual `HALFTONE`
downscaling with a diagnostic `COLORONCOLOR` build on the same 1080p60
clip and inactive desktop. Four pairs used 16 logical processors, two
used four and two used two. A second thread sampled system and process
CPU counters after each 5 ms sleep. All runs decoded all 480 pictures.

| Measurement | HALFTONE | COLORONCOLOR |
| --- | ---: | ---: |
| Median total time in StretchDIBits per run (ms) | 3,096 | 301 |
| Median process CPU time per run (s) | 4.70 | 2.12 |
| Distinct pictures drawn across eight runs (out of 3,840) | 3,837 | 3,829 |

The faster mode drops samples when shrinking and did not improve draw
counts. The player keeps `HALFTONE`. Average system CPU use ranged from
11% to 41% across runs. The longest stretch took 21.1 ms. In the three
intervals with missed draws under `HALFTONE`, the gap from callback exit
to the next entry was 25–30 ms. The sampling thread still ran at least
every 6.1 ms in two of those intervals. This leaves the window thread's
wait and scheduling time unresolved. The earlier stalls over 100 ms
did not recur in these runs.

The traces also showed that the first callback could count time spent
creating the window. Four more pairs added a 100 ms delay between
priming the decoder and creating the window, using `HALFTONE` throughout.
Before `c0607226`, the first tick reported 115–128 ms of media time and
each run skipped five or six early pictures. Starting the clock after
the initial paint brought the first tick down to 0.07–10.53 ms. All
four runs drew pictures 0 through 8 in sequence. One later picture
(index 222) was still skipped across the four runs.

The desktop regression test simulates two seconds of setup on a
one-second clip and checks that playback lasts at least one second.
Run it without interacting with the window.

```powershell
cargo test --locked --all-features --bin toss slow_window_setup_does_not_consume_the_first_second -- --ignored
```

#### GDI scaling and keyboard latency (2026-12-17)

At `62b9d05b`, the software player decoded the same eight-second 1080p60
clip on a 2560 × 1440 inactive desktop with 16 logical processors. Each
of two passes used the same pseudorandom F13 schedule across five sizes.
The second pass reversed the size order. Each row pools 785 posted keys
and two runs. Latency starts just before posting and ends on entry to the
window procedure. Draw counts measure distinct frames returned by GDI.
These timings exclude the physical keyboard and display.

| Draw size | Median StretchDIBits (ms) | Key latency p95 (ms) | Drawn / 960 |
| --- | ---: | ---: | ---: |
| 618 × 348 (default window) | 5.80 | 5.94 | 960 |
| 640 × 360 | 6.00 | 6.34 | 960 |
| 960 × 540 | 8.07 | 8.31 | 959 |
| 1280 × 720 | 11.65 | 12.00 | 958 |
| 1920 × 1080 (native size) | 0.61 | 1.15 | 959 |

With `HALFTONE` downscaling, 1,351 of 1,354 key delays of at least 2 ms
spent more than half their time overlapping `StretchDIBits`. At native
size only seven keys took that long. Synchronous scaling on the window
thread accounts for much of the ordinary input delay. The longest GDI
call took 23.28 ms, leaving the earlier stalls over 100 ms unexplained.

A separate memory DC comparison alternated direct `StretchDIBits` with
copying the decoded frame into a reusable DIB section and calling
`StretchBlt`. Both paths used `HALFTONE` and waited for `GdiFlush`.
All 48 BGRA outputs matched byte for byte across 12 frames and four
downscaled sizes. Including the copy, the alternative cost an extra
0.27–0.53 ms at the median across sizes. Keep direct `StretchDIBits`.

## 10. Non-goals

Repeated because they are what gets added "while we are in here":

- No FFmpeg, no bundled codecs, no sidecar runtime (§44). *(Amended
  2026-10-02: FFmpeg is vendored as the capability fallback's decoder only
  — statically linked, LGPL, no sidecar; see §9, Phase 7.6-C.)*
- No progress bar, volume slider, playlist, OSD, subtitle UI, media library.
- No `AudioBackend`; no second pipeline for audio files.
- No metadata subsystem.
- No mouse-driven seeking in v0.1.
- No Phase 8 portability work pulled forward "while MF is open".

---

## 11. What forces a re-decision

Stop and re-approve before continuing if a milestone would change any of:

```text
the dependency closure      (a new crate, or a lockfile change)
the single-binary guarantee (any sidecar file, any bundled runtime)
the platform boundary       (a Windows type above platform/media.rs)
the unsafe model            (unsafe outside the media backend wrapper)
the Windows 19045 floor     (an API whose minimum supported client is higher)
```

Implementation detail inside those lines does not need another round of
discussion.
