# Toss Image Viewer — Architecture and Decisions (Phase 6)

## Current interaction in graphical windows

The Windows and portable viewers open images and PDF pages in automatic fit
mode. They fit the content to the window on each resize, center it along
each axis where it fits, and leave small images at their original size.
Switching images or turning a page keeps the window size and restores fit.

Wheel zoom uses the cursor as its anchor within the pan limits. One wheel
step (120 units) multiplies the scale by 1.12 when zooming in or divides
it by 1.12 when zooming out. Partial steps use the same exponential curve.
The `+` and `-` keys zoom by one wheel step around the middle of the window.
Changing the zoom or pressing `1` (100%) leaves fit mode.
Resizing then preserves the scale and keeps panning within bounds. Press
`F` to restore automatic fit.

Both viewers interpolate when scaling and preserve source pixels at 100%.
Windows uses GDI and clears only the uncovered borders. The portable viewer
fills the framebuffer with the background color before drawing the image.

## Phase 6 historical record

The milestone notes below describe earlier behavior, including the fixed
zoom ladder that preceded continuous zoom.

> This file records decisions that have to stay true for as long as the image
> viewer exists: the Windows baseline, the capability choice, the platform
> boundary, the dependency decision and its measured cost, and what is
> explicitly not built.
>
> It is not a development log. Commit history carries progress; this carries
> the architecture facts a later agent has to honour without re-litigating
> them.

---

## 1. Scope and Windows baseline

Phase 6 delivers the first Toss operation that needs a graphical window:

```text
toss image.png  →  classify as Image  →  one native window  →  show it
```

Minimum behaviour (`Toss_AGENTS.md` §18.3 and Phase 6):

```text
open    zoom    pan    previous / next
```

Formats: `.jpg` `.jpeg` `.png` `.bmp` `.gif` — decoded by WIC, which Windows
already ships. **No image codec dependency is added.**

**Windows compatibility floor: Windows 10 22H2 / build 19045 and above.**

- No fallback design for older Windows; no dynamic API probing; no
  `legacy_windows` backend; no compatibility shims.
- 19045 is the ceiling on what may be used, not a reason to hunt for new
  APIs. A mature older Win32/WIC/GDI call that solves the problem wins.
- Every API actually used must have its minimum supported client recorded in
  `src/platform/windows/image/raw.rs` next to its declaration, with the
  Microsoft Learn reference. Any API whose floor exceeds 19045 stops the
  milestone and forces a re-choice.
- Confirmed at decision time:

  | API | Minimum supported client | vs build 19045 |
  |---|---|---|
  | `SetProcessDpiAwarenessContext` | Windows 10, version 1703 (15063) | under |
  | `GetDpiForWindow` | Windows 10, version 1607 (14393) | under |
  | `IWICImagingFactory` (WIC) | Windows XP with SP2 / Vista | under |

  The remaining calls (window class, message pump, GDI, COM) are Windows
  2000/NT era and are verified per declaration as they are written, not
  asserted from memory.

**Explicitly out of scope for Phase 6:** image editing, format conversion,
metadata editing, thumbnail databases, favourites/galleries, cross-platform
GUI frameworks, a Linux/macOS viewer, legacy-Windows support, and anything
belonging to Phase 7 media playback.

---

## 2. Capability choice: WIC to decode, GDI to render

```text
image decode    → WIC   (Windows Imaging Component, built in)
window / input  → Win32 (user32)
rendering       → GDI   (StretchDIBits)
```

**Direct2D is deliberately not used in Phase 6.**

The requirement is to show decoded pixels reliably, not to build a rendering
framework. GDI satisfies every Phase 6 acceptance criterion; Direct2D does not
buy anything that Phase 6 measures. If a *measured* capability gap appears —
scaling quality, performance, DPI behaviour — Direct2D is re-evaluated then,
against the same dependency gate as everything else.

Until that day: **no D2D-shaped abstraction is written "in case".** When and
if the renderer changes, the platform boundary (§3) is what protects the
layers above; nothing above `platform::image` may need to change.

Two decisions were made *inside* GDI once the viewer met real pictures.
Both answer to what a person sees, and both stay behind this same boundary:

- **Halftone stretching, when shrinking only.** GDI's default mode scales a
  picture down by *discarding* samples — every other row, every other column
  — and a large image shrunk that way grows a lattice of false detail over
  anything fine: the moire reported against M8. `SetStretchBltMode(HALFTONE)`
  averages instead, with the brush origin set beside it as that API
  requires. It is applied **only when the destination is smaller than the
  source**: enlarging and one-to-one have no samples to drop, and M4's
  enlargement is an assertion someone can read — its smoke checks that the
  corner colour survives two zooms, which halftoning would smear. Measured,
  one row of `panel.png` at the 0.25 level, summed adjacent-pixel
  differences: **1032** with the default mode, **254** with halftone.
- **A window is never larger than half the screen.** A picture bigger than
  the display used to ask for a window bigger than the display — the frame,
  its edges and most of the picture off-screen where no drag could reach
  them. Each axis is capped independently at half the primary screen, which
  is also what leaves room for the console of §12 on the same display, and
  everything past the cap is what panning (M5) exists for. Where the cap
  bites, M3's "client rectangle matches the picture" gives way
  deliberately. The viewer now scales the picture to fit the resulting
  client area on open and after browsing; `1` restores actual size and pan
  exposes any content beyond the window.

---

## 3. Platform boundary

```text
CLI / detection / dispatch
          │
          ▼
   handlers/image.rs          portable: picks the image set, builds the request
          │                   no cfg, no unsafe, no Windows types
          ▼
   platform/image.rs          portable capability facade
          │                   the only #[cfg(all(windows, feature = "image"))]
          ▼
   platform/windows/image/    raw.rs (declarations) + viewer.rs (window, decode, render)
```

Hard rules:

- `ViewRequest` and `platform::image::view` are the entire surface between the
  two halves. Their signature is `(&ViewRequest) -> Result<(), TossError>`.
- `HWND`, `HRESULT`, `GUID`, `IWIC*`, `ID2D*`, `WPARAM`, `LPARAM`, `WM_*` and
  any other Windows type or constant must not appear in `core/`, `handlers/`,
  `dispatch/`, `detection/`, or in `platform/image.rs`.
- This is enforced by `tests/platform_boundary.rs`, which reads the sources and
  fails the build. `cfg`'d-out code is never compiled on Linux, so the compiler
  alone cannot catch a leak — the guard test can.
- If Linux CI ever goes red because core depends on a Windows API, that is an
  architecture error to fix, not a reason to weaken the Linux leg.

`Cargo.toml` layout that makes this work (measured, see §6):

```toml
[target.'cfg(windows)'.dependencies]
windows = { version = "0.62", optional = true, features = [ ... ] }

[features]
image = ["dep:windows"]
```

`windows` does **not** compile on non-Windows targets, so a plain
`[dependencies]` entry breaks the Linux leg of CI. The target gate plus the
`cfg` in `platform/image.rs` is what keeps both platforms green.

---

## 4. Ownership: Toss owns rules, Windows owns interaction state

```text
Toss owns                                   Windows owns
──────────────────────────────────────      ─────────────────────────────────
the image set and its order                 HWND
prev/next, including the wrap rule          message loop
the zoom ladder and its limits              mouse and keyboard input
the legal bounds of panning                 the current interaction state
which image is open                         the current viewport / pan offset
product error semantics                     WM_* → calls into Toss's rules
                                            WIC decode
                                            GDI rendering
```

"Windows owns cursor/state" is **not** "Windows owns behaviour". A mouse-wheel
event belongs to Windows; *which zoom step comes next, and what the maximum
is*, belongs to Toss. That keeps the principle intact — **Toss owns behaviour;
the platform provides capabilities** — without inventing an
`ImageViewerDelegate` trait for a project that has exactly one implementation.

There is deliberately **no delegate/callback abstraction in Phase 6.** When a
second implementation exists and the need is real, the interaction state moves
up. A hypothetical future is not a reason to build it today (`Toss_AGENTS.md`
§42).

**The red line:** the Windows side holding interaction state must never become
a reason for `handlers/image.rs` to see `HWND`, `WPARAM`, `LPARAM`, WIC or GDI
types. The extension seam Phase 8 needs has to exist at the platform boundary
from the start, not be excavated later.

---

## 5. Navigation rule: previous / next wraps

```text
next(i, n)     = (i + 1) % n        previous(i, n) = (i + n - 1) % n
```

- Browsing past the last image continues at the first; backwards past the
  first continues at the last.
- One image → next and previous both stay on that image.
- Zero images is not a state that reaches navigation at all; it is refused
  before a window exists.

The rule is **Toss-owned**, expressed as a pure function at the capability
boundary, not as an emergent property of the Win32 message handler — so a
future Linux or macOS backend inherits the same behaviour for free.

Boundary cases **0 / 1 / N must have tests.**

Two implementation facts, both landed in M6 and both worth knowing before
touching this code:

- **The guard for `n = 0` is inside the rule, not at the call site.** The
  formula still reads `(i + n - 1) % n`, but the implementation steps an
  index that is first taken modulo `n`, which removes both the modulo-by-zero
  panic and any overflow in `i + n` without a branch at every caller — one
  forgotten `if` is all "guarded at the call site" needs to become a panic on
  something the user can influence (`Toss_AGENTS.md` §23).
- **A picture that will not decode is stepped over, not stopped at (M7).**
  `nav::attempts` gives the order — every other image in the set, once each,
  wrapping once, never back to where the step started — and the viewer takes
  the first one that decodes. The distinction that decides this: an image
  that fails **before any window exists** is the file the person asked for,
  so it is reported (§24's 6) and nothing opens; an image that fails **in the
  middle of a set they are browsing** is a detour, so the answer to "next
  picture" is the next picture that opens. A set where nothing else opens
  keeps showing what it already has. `nav::attempts` bounds itself by the
  set, so all-broken and set-of-one both end where they began instead of
  turning round forever — and the 0/1/N tests for that run everywhere.

---

## 6. Dependency decision: windows-rs

**Decision: use `windows-rs`, with only the features Phase 6 actually needs.**

The deciding factor was not size. It was ABI and COM correctness:

`IWICImagingFactory` has roughly thirty methods; with `IUnknown` that is about
thirty-three vtable slots. Writing those bindings by hand means placing
`CreateDecoderFromFilename` at slot 16 and `CreateFormatConverter` at slot 21
by counting. **An off-by-one compiles cleanly and crashes at run time** — the
one class of error Rust cannot help with. `windows-rs` generates those slots
from Microsoft's own metadata, so ABI correctness is not a thing this project
has to maintain by hand.

That matters because `Toss_AGENTS.md` §2 orders the trade as
**Reliability > Safety > Simplicity > startup > size > features > UI**, and
the requirement for the unsafe surface is that it stay *small, isolated and
auditable*. Forty hand-maintained declarations — thirty-three of them vtable
slots — is neither small nor auditable over time.

`+15 transitive crates` is recorded as a **cost**, not as a veto: Toss has
never been a zero-dependency project (it vendors libarchive, liblzma and
zlib). The rule is that a dependency proves its value, and here the value is
ABI correctness.

The constraint that comes with the decision: **only enable the `windows-rs`
features Phase 6 actually uses. Do not widen the Windows API surface for
convenience.** That makes this list part of the dependency closure (§11), so
each addition is a fresh decision rather than a line edit.

### Feature-set changes during Phase 6 — each one recorded

**M8 added `Win32_System_Console` — and then removed it. Both halves are
recorded, because each half is worth not repeating.**

The addition was for `GetConsoleProcessList` / `GetConsoleWindow`, hiding the
console Windows creates when an image is dropped on `toss.exe` — under the
condition *Toss is the only process attached to the console*, a fact about
the console rather than any claim about how Toss was started. Measured at
the time: **0 new crates, `Cargo.lock` unchanged, closure still 15 crates,
binary unchanged at 700,928 B.**

It was withdrawn after a real-machine sitting showed what that approach
could not fix: the console window exists before Rust's `main()` runs, so
hiding it afterwards is a **visible flash** — trading a console nobody
wanted for a black frame nobody wanted. The console has stopped being
something to suppress; §12 records what it became instead. The feature is
back out of `Cargo.toml` and so is every call site.

Two alternatives were rejected earlier in the same session, and both
rejections stand regardless of §12:

- **`#![windows_subsystem = "windows"]` was built and rejected.** A GUI
  subsystem *would* remove the console outright, but it changes what shells
  do with Toss: measured, PowerShell returned in **12 ms** with
  **`$LASTEXITCODE` never set**, where the CUI build waits and reports.
  `cmd` behaves the same way. §24 exists so scripts can rely on Toss's exit
  code, and that contract is worth more than a window that never appears.
  **Toss is a console application that enters a GUI on demand**, not a GUI
  application that happens to print — and that is why the subsystem is still
  CUI.
- **Hand-writing `extern "system"` for the console calls was rejected.** The
  ABI risk is near zero — no vtable slots, two plain functions — but the
  precedent is not: *"windows-rs is the raw declaration layer"* (§7) stops
  being a rule the moment *"except when the function is simple enough"* is
  allowed to carve out from it. Feature count is not a product metric;
  dependency closure, binary cost and one consistent rule are.

A third idea — hiding at start-up rather than on the viewer path — fell with
the approach itself, but the point it made survives: console presentation is
image-viewer policy, never process start-up policy, so a bad command line or
a corrupt image always still has the console to report on.

### Feature-set changes during Phase 6 — each one recorded

**M5 added `Win32_UI_Input_KeyboardAndMouse`, for `SetCapture` /
`ReleaseCapture`.** A drag must keep following the pointer once it leaves the
client area, and the button-up must arrive wherever it happens; polling
`MK_LBUTTON` instead would change behaviour at exactly that boundary, which
is a worse trade than the feature costs. Accepted with the evidence measured
at the time:

```text
new crates                 0
Cargo.lock delta           0
dependency closure         still 15 crates
build without `image`      +0 B   (206,848 B, unchanged)
--all-features             694,272 → 695,808 B  (+1,536 B for all of M5)
Windows floor              SetCapture/ReleaseCapture are Windows 2000/NT
                           era calls — far under the 19045 floor
capability bought          reliable drag with the pointer outside the window
```

The capture calls stay in the Windows backend; `platform::image::pan` is
given only numbers (origin, delta, content, viewport) and knows nothing about
a grab. A future backend uses its own pointer-grab mechanism to satisfy the
same rule. **Do not "clean up" this feature as unused-looking** — the only
callers are the `WM_LBUTTONDOWN` / `WM_LBUTTONUP` arms of the viewer, which
`cfg` hides from every build that has no viewer in it.


### Gates checked at decision time — all measured, none assumed

| Gate | Result |
|---|---|
| MSRV (`rust-version = 1.85`) | pass — every `windows*` crate declares `rust-version = 1.82` / 1.74 / 1.71 |
| License | pass — all eleven crates `MIT OR Apache-2.0`, same as Toss |
| Single EXE (§44) | pass — **no `build.rs`, no `links` key, package contains only `src/`**. Unlike libarchive there is no native configure step to cache |
| Runtime sidecar files | pass — links system DLLs only |
| Linux CI | **fails without the target gate** — `windows-future` does not compile on non-Windows. Passes with `[target.'cfg(windows)'.dependencies]` (see §3) |
| `Cargo.lock` | +15 entries (16 lines total including the package itself) |

### Measured cost

Two spikes doing identical work (`CoInitializeEx` + `GetSystemMetrics` +
`CoUninitialize`), same release profile (`strip`, `lto`, `panic = "abort"`,
`codegen-units = 1`):

| | transitive crates | cold `cargo build --release` | binary |
|---|---|---|---|
| hand-written FFI | 0 | 1.7 s | **109,056 B** |
| `windows` 0.62.2 (Phase 6 feature set) | 15 | 11.3 s | **113,152 B** |
| **delta** | **+15** | **+9.6 s** | **+4,096 B (+3.8%)** |

Feature gate means a build without `image` is byte-identical to the
hand-written baseline:

```text
Windows + --features image  → 113,152 B
Windows without the feature → 109,056 B   (windows-rs contributes nothing)
Linux + --features image    → cargo check passes
Linux without the feature   → cargo check passes
```

**This +4,096 B is a floor, not the Phase 6 delta.** The real viewer
instantiates more of the crate. `Toss_AGENTS.md` §16 requires the number to be
re-measured and recorded when it moves; §9 below holds the measurement.

---

## 7. unsafe and FFI policy

There is no `raw.rs`, and there will not be one. `windows-rs` **is** the raw
declaration layer — that is most of what the §6 decision bought.

```text
platform/windows/image/viewer.rs   every unsafe block in Phase 6
platform/windows/image/mod.rs      no unsafe; only the call into the viewer
platform/image.rs                  cfg only, no unsafe
handlers/ core/ dispatch/ detection/   zero unsafe, zero Windows types
```

- Layering is `windows-rs declarations → viewer → capability facade → handler`,
  so a raw pointer never reaches a handler (§32 of `Toss_AGENTS.md`).
- Two existing lints enforce the documentation half:
  `clippy::undocumented_unsafe_blocks` — M1 tripped it twice, and both were
  fixed rather than allowed out — and `rust::unsafe_op_in_unsafe_fn`.
- What remains unsafe is lifetime-bearing work: a window handle that must be
  live when it is used, a struct whose fields the system reads across the
  call. That is the part a human has to review; the ABI itself is generated.
- Handles the system owns — the module handle, the shared cursor, the stock
  brush — are never freed here. The viewer does not pretend to own what it
  does not own.

---

## 8. Verification

Every milestone is verified on **both platforms** before it is called done:

```text
cargo fmt --check
cargo clippy --all-targets -- -D warnings          (with and without features)
cargo test                                         (with and without features)
```

**Windows CI** covers compile, lint, unit tests, the release build, the
automated binary-size record, and the exit-code smoke test — all of which
already exist in `.github/workflows/ci.yml`.

The viewer is split so that CI can test the part a headless runner can
exercise:

- `decode(path) -> pixels + dimensions` — **no window**, runs against
  `tests/corpus/image/` in CI and proves WIC is wired correctly;
- the window itself — see below.

**The window is measured, not eyeballed.** A separate process that has set
its own DPI awareness can find the window by class and title, read its client
size, read pixels back out of its device context with `GetPixel`, and post
`WM_CLOSE` — so "is the picture actually on screen, in the right place, with
the right colours" is an assertion rather than an opinion. M3's smoke checked
three pixels of a gradient against the values the fixture was generated from,
and the client rectangle against the image's own dimensions.

Two traps that smoke run ran into, both worth remembering:

- a **DPI-unaware** probe reads a virtualised rectangle — a 320x200 client
  came back as 213x133 on a 150% display, which looks exactly like a sizing
  bug and is not one. The probe must set DPI awareness before it asks;
- `WM_CLOSE` posted from outside walks the same chain as the title-bar cross,
  so the exit code it produces is the one a person would get.

M5's drag smoke added two more, and they are the ones a later probe will hit
first:

- **`FindWindowW` returned NULL for a window `EnumWindows` could see** —
  same class, same session, visible, with `MainWindowHandle` populated. The
  probe now enumerates and matches on **pid + class name**, which also stops
  an older viewer still on screen from answering for this one;
- **`GetPixel` lives in `gdi32.dll`, not `user32.dll`** — declaring it
  against user32 compiles and then fails at run time with
  `EntryPointNotFoundException`.

M5's assertions, in the order they ran: the client rectangle is the image's
own size; the picture reads back at 1:1; **a drag at 1:1 moves nothing** (no
room to pan, so the rule refuses it); the anchor survives two zooms (M4
unchanged); a drag inside the range moves the picture — reading back
`(9, 8, 128)`, the gradient value `panel.png` has at the source pixel that
origin lands on; a drag far past the edge and a second one past it land in
the **same** place, which is the clamp; zooming out brings the picture home;
exit 0.

M6's walk, printed before *and* after each key so a divergence shows where it
happened rather than only at the end: open on `panel.png` (320x200), walk
backwards through `odd.png`, `odd.bmp`, `block.jpg`, **wrap off the front to
the last image**, wrap forward off the back to `block.jpg`, and forward all
the way home to an exact 320x200 again; then into `small.gif` and twice into
`truncated.png`, where the viewer holds still (§5 records why, and what M7
changes); then a key Toss does not own, which changes nothing; exit 0. The
small pictures come back at the system's minimum window size — 180 px wide
here, not 5 — so only `panel.png` is checked for an exact rectangle: that is
the OS enforcing `SM_CXMINTRACK`, not Toss getting a size wrong.

M7's walk is M6's plus the picture M6 stopped at: right from `small.gif`
lands on the **unicode-named file**, skipping `truncated.png`; the next right
wraps as before; coming back left skips it again. Sixteen checks, exit 0.

M7 is also where the exit codes became things a pipeline checks rather than
things a person reads: `tests/image.rs` runs the *real command* against five
inputs and asserts the number §24 tables for each — missing path **4**,
`view` on a directory **2**, `view` on a file that is not an image **3**
(decided from the classifier, §6, so it is never mistaken for a corrupt
picture), a broken image **6** where a viewer exists and **3** where one does
not, and — gated off on any platform that *has* a viewer — a good image **3**
with `not implemented yet: image viewing` on a platform that does not. None
of them can open a window, which is the property that keeps them in `cargo
test` instead of in the manual smoke (STATUS.md §3.12).

Measured by running the shipped binary, `--all-features`:

```text
toss tests/corpus/image/truncated.png   exit 6   input is corrupted or incomplete: ...
toss tests/corpus/image/nope.png        exit 4   input not found: ...
toss view tests/corpus/image            exit 2   ... is not an image file
toss view Cargo.toml                    exit 3   unsupported format: ...
toss Cargo.toml                         exit 0   (the info fallback, §7)
```

A real desktop session is still what M8 signs off: it catches what no probe
does — a window that opens behind others, a cursor that never changes, a
picture that is present but wrong in a way nobody thought to sample.

**M8's first sitting proved the point.** A person dragging the picture saw
it **flash**; every probe so far, including the one that reads pixels back
out of the device context, passed. The cause was one argument: the drag path
invalidated with `bErase = TRUE`, blanking the client area before every
single mouse move — while the picture, only ever moving on an axis it is
larger than the window, covers everything the old frame showed anyway. The
zoom path keeps its erase for a real reason (shrinking leaves pixels nobody
covers), so the fix is per-path, not global. A `GetPixel` probe cannot see
this: it reads the *result*, and the result was always correct.

**M8's second report: the terminal sometimes covering the picture.** Also
exactly what §8 predicts — a window that opens behind another one is a
person's observation, not a probe's. The fix is to ask for the foreground
explicitly after `ShowWindow`, which is also what puts the *focus* on the
viewer: arrow keys go to whichever window has focus, so a viewer that lost
both to its own terminal would be hidden **and** deaf.

An honest note on the evidence. Two state checks were written for it — the
viewer above its own console in Z-order, and the viewer holding the focus —
and both pass with the fix in place. **They also pass with the fix removed:**
on the machine that runs them, `SW_SHOW` alone already activates the new
window in the cmd-launches-toss shape the probe can build. So they guard the
*state* ("a viewer is never behind its terminal, and it holds focus") rather
than proving this call is what provides it. The report came from the
drop-an-image-on-the-exe path, which no probe in this repository can start;
whether the call settles that path is a person's next look.

**Also observed, and deliberately not chased this round: the picture
flashing between zoom levels.** When a notch changes the ladder, the zoom
path invalidates with `bErase = TRUE` — it has to, because shrinking really
does leave pixels nobody covers any more — and for as long as that clear
plus the redraw of a large picture (now halftoned, therefore slower) takes,
the window shows background. The person who reported it compared against
HoneyView and found it there too, and called it: *not worth chasing*. That
is recorded as a decision, not as a limitation.

For whoever picks it up later: the mechanism above is the whole of it, and
the known cure is **double buffering** — draw into a memory DC and blit the
finished frame once, so nobody ever sees the cleared state. It is not free
on the pictures this viewer exists for: a memory DC sized to an 8000×6000
image is ~183 MiB before a pixel is drawn, and a smaller blit-target changes
the arithmetic rather than deleting it. Untested here, therefore not claimed
— but "not solved" is not the same as "unsolvable".

**The console contract, checked with numbers** (three of the four checks run
on their own, the fourth is a person):

```text
PowerShell   & toss panel.png     waited 1,689 ms for the viewer to close,
                                  $LASTEXITCODE = 0
cmd          toss panel.png       waited 1,651 ms,
                                  %ERRORLEVEL% = 0 (AFTER=0)
CI replay    2>&1 >/dev/null      exit=2, stderr='Error: invalid arguments: ...'
Explorer     drag an image in     ← only a person: the summary of §12 appears
                                  above the viewer and nothing else does;
                                  judge the presentation (§6 records why
                                  the console is kept rather than hidden)
```

The first two are the point of keeping the CUI subsystem: a shell waits for
Toss and reads its exit code. They are also the two a `windows` subsystem
build fails (§6), so if either number ever comes back as "returned
immediately" or an empty exit code, the subsystem is no longer CUI and §24
has been broken.

The third is the CLI half of the contract; the §12 summary was checked
separately for its half — redirected to a file, its bytes are UTF-8
(`E2 80 94` for the dash in the heading, `C3 97` for the multiplication
sign), so a script reads plain text and a real console, which `windows-rs`
writes through `WriteConsoleW`, shows the same characters. A mojibake seen
in a tool that re-encodes along the way is the tool, not Toss.

**Linux CI** is the portability guard. It must stay green, and
`toss <image>` there must be *defined* behaviour — exit 3,
`not implemented yet: image viewing` — never a panic. Linux is not required to
view images (Phase 6); it is required to keep compiling and to prove the core
stayed clean.

**MSRV CI** runs `cargo check --all-features` on Ubuntu, where the target gate
hides `windows` entirely.

---

## 9. Measured data

Release `cargo build --release --locked`, both feature sets, measured at each
milestone rather than accumulated:

| Milestone | `--all-features` | without features | change |
|---|---|---|---|
| before Phase 6 (`973b910`) | 664,064 | 189,952 | — |
| M0, the boundary (`471cab1`) | 677,376 | 206,848 | +13,312 / +16,896 |
| M1, the window (`0d78668`) | 685,056 | 206,848 | +7,680 / 0 |
| M2, WIC decode (`0ea8620`) | 691,712 | 206,848 | +6,656 / 0 |
| M3, first render | 693,248 | 206,848 | +1,536 / 0 |
| M4, zoom | 694,272 | 206,848 | +1,024 / 0 |
| M5, pan | 695,808 | 206,848 | +1,536 / 0 |
| M6, previous / next | 698,880 | 206,848 | +3,072 / 0 |
| M7, error handling | 700,928 | 206,848 | +2,048 / 0 |
| M8, the console beside the window and its presentation | 709,120 | 206,848 | +8,192 / 0 |

M8's row is a sum, not a single change: the milestone ran on real-machine
reports and landed six times. Measured at the two ends rather than commit by
commit — **700,928 → 709,120, +8,192 in total**. Individually measured
within it: the §12 `summary` **+7,168** (the largest part), the foreground
request **+1,024**, while the drag-flicker fix, the console-hiding
experiment built and withdrawn inside this same milestone (§6), the
half-screen cap and halftone shrinking each came back **+0**. The remaining
commits between those measurements were not sized separately, so this table
does not attribute their share.

Plus, from the §6 spike: `windows-rs` floor **+4,096 B**, transitive crates
**+15**.

Two things this table is honest about:

- **M0 grew the small build more than the large one** (+16,896 against
  +13,312). The totals are measured; *why* the two moved by different amounts
  is not, and it is not decomposed here. `ARCHIVE_BACKEND.md` §56.4 set the
  standard: a composition that is reasoned rather than measured says so.
- **M1's window code costs 0 bytes without the feature**, which is what the
  target-gated optional dependency is for: a build that never asked for the
  viewer does not carry it.

Milestones M2 onward append rows here as they land, and the Phase 6 completion
report closes the table.

### Phase 6, closed out — M10

The whole milestone, measured at the end rather than argued from the rows:

| | before Phase 6 (`973b910`) | after M8 | change |
|---|---|---|---|
| `--all-features` | 664,064 | **709,120** | **+45,056 (+6.8%)** |
| without features | 189,952 | **206,848** | **+16,896 (+8.9%)** |

Two figures that make the second row worth its own line: every one of those
+16,896 bytes arrived in **M0** (the boundary, the dispatch arm, the refusal
that answers a platform with no viewer) and **no later milestone moved it
again** — the viewer, its window, its rules, its console and its fixes all
cost exactly nothing in a build that never asked for them. That is what the
target-gated optional dependency in §3 was for.

Dependency closure, counted at the end: **15 external crates**, every one of
them pulled by `windows` 0.62.2 — the crate itself, ten `windows-*` support
crates it splits its surface across, and the four (`syn`, `quote`,
`proc-macro2`, `unicode-ident`) that generate their bindings. `Cargo.lock`
was written once, in M0 (`471cab1`), and **no milestone since has touched
it**: every feature decision recorded in §6 — the two accepted and the two
refused — cost zero crates, which is exactly what those records claim and
now what the file proves.

CI, measured rather than predicted: the five pushes closing out M8 each ran
all three jobs (windows / ubuntu / MSRV) **green**, in **1m0s–1m17s** wall
time each — runs `36846171137` through `36854155085`, latest `success` on
`1a7e433`.

---

## 10. Non-goals

Repeated here because they are the things most likely to be added "while we
are in here":

- No editing, no conversion, no metadata editing, no thumbnails, no gallery.
- No homepage, no launcher, no tool picker (`Toss_AGENTS.md` §43).
- No second image backend, no Linux/macOS viewer, no legacy-Windows layer.
- No Direct2D until a measured gap demands it (§2).
- No delegate trait until a second implementation demands it (§4).
- No Phase 7 media work (§14 of the Phase 6 guide).

---

## 11. What forces a re-decision

Stop and re-approve before continuing if a milestone would change any of:

```text
the dependency closure      (adding or widening a crate)
the single-binary guarantee (any sidecar file, any build script, any native step)
the platform boundary       (a Windows type above platform/image.rs)
the unsafe model            (unsafe outside viewer.rs)
the Windows 19045 floor     (an API whose minimum supported client is higher)
```

Implementation detail inside those lines does not need another round of
discussion.

---

## 12. The console beside the window

**The terminal is not a side effect to suppress; it is the textual half of
the viewer.** The window carries the pixels, the console carries the facts
and the controls — each doing what it is good at. That is the settled answer
to "a dropped image opens a console nobody asked for": not hiding it (§6
records why that flashed), not becoming a GUI application (§6 records why
that broke §24), but giving the console something worth showing.

```text
Toss — Image Viewer

Controls
  Wheel       Zoom around cursor
  Left drag   Pan
  Left/Right  Previous / next image
  F           Restore automatic fit
  1           Actual size (100%)
  Esc         Close

→ panel.png (PNG, 320 × 200, 747 bytes)
```

Rules it follows, each one a constraint that already existed elsewhere:

- **One current row in an interactive terminal.** The viewer writes the controls
  once after decoding. Browsing replaces the current row with the displayed
  image's name, format, dimensions and size. The PDF viewer uses that row for
  the current page and page count. Closing a window moves the cursor to the
  next line.
- **Plain text when redirected.** Redirected stdout keeps the opening summary
  and one plain-text line per successful navigation (§25).
- **Only what Toss already knows.** The name from the path, the format from
  the extension that classified the file (§6.2: reporting a decision, not
  running a second detector), the dimensions from the decoder that just ran,
  the size from metadata. JPEG dimensions reflect EXIF orientation after
  decoding. Both backends apply all eight orientations in place and ignore
  missing or invalid orientation tags. The status line omits raw metadata.
- **Only implemented controls.** The controls list follows the keys handled
  by the viewer (§10). A failed step keeps the last successfully decoded
  image or page on screen.

On the dropped-file path the console closes with the process; on the shell
path it was the user's terminal all along. Neither case is special-cased,
which is the whole point.

---

## 13. Phase 6 completion report (M11)

**Declared complete 2026-10-01.** Milestones M0 through M10 have landed and
M8 was signed off by a person at a real machine — every group of its
checklist, twice. The field list follows the completion-report template
`ARCHIVE_BACKEND.md` step 10 set for Phase 4, adapted to a viewer. Nothing
below claims a capability that was not built and observed.

### 13.1 Formats actually enabled

`.jpg` `.jpeg` `.png` `.bmp` `.gif`, decoded by WIC — the decoder Windows
already ships, so **zero codec dependencies were added** (§2). Multi-frame
files are shown as their first frame (`GetFrame(0)`); animation is not a
Phase 6 feature. Verified against the committed corpus — seven samples from
7x5 up to 320x200, including one deliberately truncated PNG — plus
real-machine viewing of a picture larger than the display.

### 13.2 Operations actually supported

```text
open        drop on the exe, or any command line; console summary first
zoom        wheel, five rungs 0.25 / 0.5 / 1 / 2 / 4, halftone when shrinking
pan         left-drag, mouse captured, bounds decided by platform::image::pan
previous    left/right arrows, wrapping, stepping over pictures that will
next        not decode; the window, title and console follow each landing
close       title-bar cross, Alt+F4, an outside WM_CLOSE — exit 0
console     §12 controls and a current row in an interactive terminal
refusals    exit 2 / 3 / 4 / 6, measured as real processes on both platforms
sizing      a window never larger than half the screen, per axis
foreground  the viewer asks for the foreground, focus included
```

### 13.3 Native dependencies

One crate family: `windows` **0.62.2** and the fourteen crates its surface
splits into — **15 external crates, counted by `cargo tree`, and no other
dependency of any kind**. No native library is built, bundled or shipped
beyond what Windows itself provides (WIC, GDI, Win32); no `build.rs` step
belongs to this feature at all. `Cargo.lock` was written once in M0 and has
not been touched since — the two features accepted during Phase 6 each cost
zero crates, and the two alternatives refused are recorded in §6.

### 13.4 Binary-size delta

```text
--all-features    664,064  →  709,120    +45,056  (+6.8%)
without features  189,952  →  206,848    +16,896  (+8.9%)
```

Every byte of the second row arrived in M0 and no later milestone moved it:
the viewer costs a build that never asked for it **nothing** (§9 holds the
per-milestone table; §3 is what arranged that).

### 13.5 Tests executed

```text
Windows   150 all-features / 109 without features      fmt + clippy, both, green
Linux     133 all-features / 108 without features      same four commands, green
CI        three jobs (windows, ubuntu, MSRV) — five consecutive pushes green,
          1m0s–1m17s each, runs 36846171137..36854155085, latest on 1a7e433
```

Beyond `cargo test`: the source guard (`platform_boundary.rs`) that fails the
build if a Windows type reaches the portable layers, and the manual smokes —
M5 pan 8 checks, M6 browsing 15, M7 stepping-over 16, M8's console contract
3 (PowerShell waits 1,689 ms with `$LASTEXITCODE=0`; cmd 1,651 ms with
`%ERRORLEVEL%=0`; the CI redirect replay returns 2 with the `Error: ` prefix),
the Z-order/focus state checks, and the shrink comparison (adjacent-pixel
energy **1032 → 254**).

### 13.6 Safety cases covered

- **No panic on anything a user can choose (§23)**: a truncated PNG, a file
  that is not an image, a missing path, a directory, an empty command line,
  a zero-sized screen, an index outside its set, an `i32` size that would
  overflow, a path with an interior NUL — each is asserted to produce a
  number and a sentence, on both platforms.
- **Media treated as untrusted (§30)**: WIC sits behind the decode boundary;
  its failures are translated in one place (`decode.rs`) into §24's codes;
  a picture that will not decode before a window exists produces no window.
- **Exit-code stability (§24)**: asserted as *real processes* in
  `tests/image.rs`, not merely by calling `err.exit_code()` in-process.
- **The platform boundary**: enforced by reading the sources — `cfg`'d-out
  code is never compiled on Linux, so the compiler alone could not catch a
  leak (§3).
- **All `unsafe` of the milestone lives in `viewer.rs`**, documented per
  block under `clippy::undocumented_unsafe_blocks` (§7).

### 13.7 Decisions made, and decisions refused

Settled at the start (2026-09-29): windows-rs over hand-written bindings
for ABI correctness; WIC + GDI with Direct2D deliberately unused; previous/
next wraps as a Toss-owned rule with 0/1/N tests; no delegate trait; the
floor is Windows 10 22H2 / build 19045.

Accepted later, each with measurements: `Win32_UI_Input_KeyboardAndMouse`
for capture (M5, zero crates, zero lock change). Refused, each with
measurements: `#![windows_subsystem = "windows"]` (PowerShell returned in
12 ms with no `$LASTEXITCODE` — §24 would have broken); hand-written
`extern "system"` declarations (the precedent, not the ABI, was the problem);
hiding the console (`Win32_System_Console` was added, then withdrawn when
real hardware showed the flash it could not avoid — §6 carries both halves);
and the console stayed a companion instead (§12).

Observed and decided not to chase: the flash between zoom levels, which
HoneyView shows too — recorded as a decision with its known cure (§8).

### 13.8 Milestone ledger

```text
M0  471cab1  the boundary: ViewRequest, source guard, dispatch arm
M1  0d78668  the window: create, pump, WM_CLOSE, exit 0
M2  0ea8620  WIC decode before any window exists, corpus of 7 samples
M3  cd18c54  first render (StretchDIBits) + GWLP_USERDATA state binding
M4  57198da  zoom: the wheel over platform::image::zoom's five rungs
M5  ba2b530  pan: the drag, captured, over platform::image::pan's bounds
M6  1d1a9ac  previous/next: arrows, wrap, 0/1/N tested through nav
M7  15c06cf  errors: corrupt=6, unsupported=3, and stepping over in-browse
M8  8c35ae8..1a7e433   seven commits, all from real-machine reports:
    flicker, console companion, console follows the arrows, foreground,
    half-screen cap + halftone shrink, and the two records
M9  (no code)  Linux verification: the four commands, the exit-3 red line
M10 dd77603  this measurement, closed out in §9
```

### 13.9 Known limitations

- **Fit follows explicit actions**, not continuous window resizing: open,
  previous/next and `F` calculate against the current client area. Press `F`
  again after manually resizing. Fit never enlarges small images and may go
  below the wheel ladder's 25% rung for very large images.
- **Wheel zoom still uses coarse steps**. It anchors to the pointer, subject
  to the pan bounds; fitting on an axis pins that axis to the top-left edge.
- **Zooming flashes** — decided against for now (§8), with double buffering
  written down as the known cure and its ~183 MiB cost for an 8K image.
- **`StretchDIBits`' return is still swallowed** in `render` (M4's comment
  stands): a draw that fails reports nothing. M7 gave *decode* a real error
  path, not the blit.
- **A set of one picture is silent**: arrows land and nothing moves, which
  §5 requires and a person has already mistaken for a bug once.
- **Linux shows no pictures**: `toss <image>` there is exit 3 by design
  (§8), which is the portability guard rather than a viewer.

### 13.10 Future capability gaps

A zoom slider; continuous fitting during window resizing; double buffering if the flash is ever judged worth its
memory; frame-by-frame animation; and — when Phase 8 says so — a second
backend implementing this same boundary for another platform. Phase 7 media
work remains outside this viewer's scope (§10).

### 13.11 Selective interaction improvements (2026-10-16)

Selected from `experimental-dev` (`0fe9c88`), without its archive/media
progress code or unused indicatif vendor tree:

- Open and browse fit the whole image, with no upscaling; browsing measures
  the client area after changing the window size.
- Wheel zoom anchors to the pointer. Dragging shows the system hand cursor.
- `F` fits to the current window, `1` restores 100%, and `Esc` closes.
  Previous/next and the system's Alt+F4 behavior remain available.
- Fit scale is independent of the fixed wheel ladder, including below 25%.
  Wheel zoom can return to a fit below the smallest fixed rung.

The change adds no dependencies or sidecar assets. Automated logic and native
compilation checks do not establish visual or interactive acceptance; manual
GUI/VM validation remains deferred by the maintainer.
