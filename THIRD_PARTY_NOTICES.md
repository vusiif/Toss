# Third-Party Software and License Policy

Toss is licensed **GPL-3.0-or-later** (see [LICENSE](LICENSE)). This file
is the inventory of third-party components Toss links or vendors, the
license policy for everything admitted in the future, and the build-level
license invariants that are not allowed to regress.

This is a project policy document, not legal advice. A bounded
engineering license/source audit of the actual static release closure was
performed 2026-10-11: findings, clause-level evidence, the remaining
owner decisions and the pack-time checklist live in
`docs/LICENSE_AUDIT_REPORT.md` (local) and §5 below. It does not
constitute a legal-compliance verdict; the sign-off decisions it lists
remain open with the project owner.

---

## 1. License policy

```text
Toss itself                GPL-3.0-or-later
Third-party components     upstream licenses preserved, unchanged
Combined work (toss.exe)   must be GPL-3.0-or-later compatible as a whole
--enable-nonfree           FORBIDDEN, forever
```

Why GPLv3+ rather than GPLv2-only:

- FFmpeg builds with `--enable-gpl --enable-version3` are GPLv3-compatible;
  Apache-2.0 material is compatible with GPLv3 but not with GPLv2-only.
- Future capabilities (PDF engines, DOCX layouts, codecs, image
  decoders) should not be locked out of the dependency pool by an
  artificially narrow license choice.

Rules:

1. **Never rewrite upstream license headers.** Vendored code keeps its
   own copyright notices and licenses. GPL applies to the combined
   work, not by relabeling someone else's source.
2. **Every new dependency must answer, before admission:**

   ```text
   License:
   GPL-3.0-or-later compatible: YES / NO / REVIEW
   Static linking implications:
   Redistribution requirements:
   ```

   `NO` does not enter Toss. `REVIEW` stops the task and goes to the
   user.
3. The permissive licenses already in the tree (BSD/zlib/0BSD/MIT/Apache)
   remain what they are; this file records them so nobody has to
   re-derive the license of a static library from `build.rs` archaeology.

---

## 2. Build invariants (license side)

These apply to any future FFmpeg (or other media stack) build wiring:

```text
GPL        off by default; may be enabled only when a specific required
           component needs it AND it passes the dependency gate (§1).
           Toss being GPL-3.0-or-later does not by itself widen a
           dependency's license surface.
version3   follows the GPL components — off while they are off
nonfree    FORBIDDEN — configure with --enable-nonfree fails the build
```

The default for the HEVC-only closure is therefore **no `--enable-gpl`,
no `--enable-version3`**: the spike built the exact needed capability as
LGPL 2.1+ with both off (Master Context §7.4/§7.5), and a smaller license
surface needs no justification. Turning GPL components on later is a
dependency-gate decision tied to a real capability need, made then —
not a side effect of Toss's own license.

Enforcement is implemented and runs on every build that compiles the
FFmpeg closure: after configure, `build_support/ffmpeg/mod.rs` (`assert_ffmpeg_license`)
reads the produced `config.h` — the artifact configure actually wrote,
not the flags we think we passed — and fails the build if `CONFIG_GPL 1`
or `CONFIG_NONFREE 1` is present, or if either is not declared `0`. The
`FFMPEG_CONFIGURATION` line recorded in that same `config.h` additionally
shows the exact configure invocation for audit. `--enable-nonfree`
produces binaries that are not redistributable at all (FFmpeg
LICENSE.md), which is categorically incompatible with Toss shipping as
one downloadable `toss.exe`.

Capability admission is **unaffected** by the license change: GPL
permission is not an invitation to widen the component set. The
HEVC-only minimal set stands until a real corpus need says otherwise:

```text
--disable-everything ... --enable-demuxer=matroska --enable-demuxer=mov
--enable-parser=hevc --enable-decoder=hevc --enable-protocol=file
(+ libswscale when the presentation path needs BGRA conversion)
--enable-gpl --enable-version3        NOT in the default build;
                                      only via the gate above
```

---

## 3. Inventory

### Toss first-party code

| Item | Value |
|---|---|
| Copyright | Copyright (C) 2026 IceLolly |
| License | GPL-3.0-or-later |
| Scope | everything outside `third_party/` and future vendored trees |

### Rust crates (Cargo.toml / Cargo.lock)

- The `archive` feature uses flate2 1.1.11 (MIT OR Apache-2.0) to decode
  gzip streams and verify their trailers before publishing TAR results.
- unrarun 0.2.1 (GPL-3.0-or-later) decodes encrypted RAR archives behind the
  `archive` feature on 64-bit targets. It is C++ source vendored in
  `third_party/unrarun` from <https://github.com/vusiif/unrarun>. Its author
  states that it neither contains nor derives from RARLAB's UnRAR source. Its
  `NOTICE` lists the MIT, BSD-2-Clause and Apache-2.0 projects it was studied
  from and accompanies every binary release. On Linux the GCC C++ runtime is
  linked statically (GPL-3.0 with the GCC Runtime Library Exception).
- KindProbe 0.2.1 (GPL-3.0-or-later) is linked when `content-detection` is
  enabled. Source is pinned to commit `9ee799558f1f95fb25b299bd57b3257e40418a62`
  from <https://github.com/vusiif/KindProbe>.
- WorDF 1.1.0 (GPL-3.0-or-later) provides DOC and DOCX preview when
  `word-pdf` is enabled on Windows or Linux. The library and its patched
  docxide-pdf 0.19.0 renderer (Apache-2.0) are pinned to commit
  `64bc518559e8467c074d518df4df047fd79ce962` from
  <https://github.com/vusiif/WorDF>. Toss uses the system fonts and leaves
  WorDF's optional bundled CJK font disabled. The preview worker runs as
  a child of the Toss executable. Package checks use the direct `zip` 9.10.1
  dependency. Refresh the dependency inventory and notices for each release.

| Crate | License | Role | GPL-3.0-or-later compatible |
|---|---|---|---|
| `sevenz-rust2` | Apache-2.0 | Seekable 7z creation on 64-bit targets behind the `archive` feature | YES |
| `lzma-rust2` | Apache-2.0 | LZMA encoder used by `sevenz-rust2` | YES |
| `aes` (0.9.4), `hmac` (0.13.0), `pbkdf2` (0.13.0), `sha1` (0.11.0) (+ `cbc`, `cipher`, `cmov`, `ctutils`, `hybrid-array`) | MIT OR Apache-2.0 | WinZip AES decryption callbacks invoked by libarchive behind the `archive` feature | YES |
| `object` | Apache-2.0 OR MIT | Read-only PE headers and data structures behind the `inspect` feature | YES |
| `memchr` | Unlicense OR MIT | Byte searching used by `object` and other crates | YES |
| `windows` (+ its `windows-*` transitive crates) | MIT OR Apache-2.0 | Win32 bindings, behind the `image`/`media` features | YES |
| `image-webp` | MIT OR Apache-2.0 | WebP decoding on every platform, behind the `image`, `epub` and `word` features | YES |
| `tiff` | MIT | TIFF decoding in the portable image viewer, behind the `image` feature | YES |
| `fax`, `weezl`, `half` | MIT (`fax`), MIT OR Apache-2.0 (`weezl`, `half`) | CCITT Group 4, LZW and half-precision numbers for `tiff` | YES |
| `proc-macro2`, `quote`, `syn`, `unicode-ident` | MIT OR Apache-2.0 (`unicode-ident` **also** carries the Unicode License v3 for its derived identifier data) | build-time only (`windows` crate codegen) | YES |

The default Cargo feature set is empty. The full release build enables all
features explicitly.

### Word and document components

When the optional `word` feature is enabled (`--features word` or `--features full`), Toss links an adapted copy of `doxx` 0.1.4 and its pure-Rust document rendering dependencies (provenance: `third_party/UPSTREAM.md` and `third_party/doxx/ORIGIN.md`). All components are under permissive licenses compatible with GPL-3.0-or-later:

| Crate / Component | Version | Upstream License | Role | GPL-3.0-or-later compatible |
|---|---|---|---|---|
| `doxx` | 0.1.4 (adapted) | MIT | Terminal document viewer & document model (`third_party/doxx`) | YES |
| `docx-rs` (in-tree derived reader) | 0.4.22 (derived) | MIT | Word OpenXML reader embedded in `third_party/doxx/src/document/wordml.rs`, no longer a separate Cargo dependency ([license](third_party/doxx/LICENSE-docx-rs)) | YES |
| `rwml` | 0.1.5 (reduced) | MIT | Legacy Word reader and DOCX writer ([origin](third_party/rwml/ORIGIN.md), [license](third_party/rwml/LICENSE)) | YES |
| `cfb` | 0.17.0 | MIT | Compound file access for legacy Word documents | YES |
| `ratatui` | 0.30.2 | MIT | Terminal UI framework for document viewer | YES |
| `crossterm` | 0.29.0 | MIT | Terminal manipulation and event handling | YES |
| `quick-xml` | 0.42.0 (plus build-time 0.41.0 via `wayland-scanner` on Linux) | MIT | XML parser for OOXML relationships, spreadsheets and equations | YES |
| `image` | 0.25.10 | MIT OR Apache-2.0 | Pure-Rust image decoding (PNG, JPEG, WebP via `image-webp`) for document images | YES |
| `toss-term-image` (derived from `ratatui-image` 12.0.0) | 0.1.0 (reduced) | MIT | Minimal terminal image widget and protocol encoder ([origin](third_party/toss-term-image/ORIGIN.md), [license](third_party/toss-term-image/LICENSE)) | YES |
| `zip` | 9.10.1 | MIT | Bounded ZIP reader for docx packages | YES |
| `tempfile` | 3 | MIT OR Apache-2.0 | RAII per-session temporary directory for image extraction | YES |
| `regex`, `serde`, `serde_json`, `thiserror`, `anyhow`, `unicode-width`, `unicode-segmentation` | diverse | MIT OR Apache-2.0 | Support libraries for parsing, layout and error reporting | YES |

Keep the [legacy DOC fixture license](tests/fixtures/word-legacy/LICENSE-rwml)
and [origin record](tests/fixtures/word-legacy/ORIGIN.md) with the samples.

Toss also uses parts of the terminal and document stack through its EPUB,
spreadsheet, and portable image features.

### MSI inspection

The `inspect` feature reads MSI compound files with `cfb` 0.17.0 (MIT)
and decodes property strings with `codepage` 0.1.3 (Apache-2.0 OR MIT) and
`encoding_rs` 0.8.44 ((Apache-2.0 OR MIT) AND BSD-3-Clause). These versions
are shared with the spreadsheet dependency tree, and `cfb` with the legacy
Word reader, KindProbe and WorDF.

### Spreadsheet and PDF components

- The `spreadsheet` feature links the internal GPL-3.0-or-later
  `toss-sheet` library and the vendored MIT-licensed Calamine 0.40.0.
  Toss maintains selected code from [xleak 0.2.6](third_party/toss-sheet/ORIGIN.md)
  in `toss-sheet`. Preserve its [GPL license](third_party/toss-sheet/LICENSE)
  and the inherited MIT notices in
  [toss-sheet/LICENSE-MIT](third_party/toss-sheet/LICENSE-MIT) and
  [calamine/LICENSE-MIT.md](third_party/calamine/LICENSE-MIT.md).
  The local Calamine changes are recorded in
  [calamine/toss.patch](third_party/calamine/toss.patch).
  See [Calamine provenance](third_party/calamine/ORIGIN.md) for upgrade checks.
- The `pdf` feature links Hayro 0.10.0. Cargo records Hayro and its component
  crates as Apache-2.0 OR MIT. Toss uses the MIT option. Include
  [pdf-assets/LICENSE.txt](third_party/pdf-assets/LICENSE.txt) with binary
  distributions for the PDFium fonts and Adobe CMaps (BSD-3-Clause) and the
  CGATS colour profile (CC0-1.0). The [asset origins](third_party/pdf-assets/ORIGIN.md)
  identify the pinned packages containing those notices.

### Vendored native libraries (`third_party/`, unmodified)

Provenance and tarball hashes: `third_party/UPSTREAM.md`.

| Library | Version | Upstream license | Role | Compatible |
|---|---|---|---|---|
| libarchive | 3.8.12 | **BSD-2-Clause-form primary notice** (2 conditions: retain / reproduce in docs) with per-file exceptions documented in its `COPYING` (3-clause UC Regents for two files, public domain for one, CC0/OpenSSL/Apache-2.0 for the BLAKE2 files) | archive read/write behind `ArchiveBackend` | YES |
| zlib | 1.4 | zlib license (permissive) | Deflate for ZIP entries | YES |
| xz / liblzma | 5.8.5 | 0BSD (liblzma only; the xz *tools* are GPL and are not built) | LZMA/LZMA2 for 7z entries and memory-limited XZ decoding for TAR | YES |

> Correction 2026-10-11 (bounded audit): the libarchive label used to
> read "BSD-3-Clause"; the tree's own `third_party/libarchive/COPYING`
> carries the two-condition form as its primary notice, so the table now
> says what the file says. The same one-line label correction was applied
> to `third_party/UPSTREAM.md`.

All three are permissive; static linking them under a GPL-3.0-or-later
whole carries no additional restriction.

### Native system APIs (no distribution)

Windows SDK / Media Foundation / WIC / GDI are used as OS capabilities
at runtime, not redistributed — no license artifact to track beyond the
platform floor (`Toss_AGENTS.md` §4).

### Microsoft C runtime (Windows MSVC)

Windows MSVC builds select a static C runtime in `.cargo/config.toml`.
`build.rs` gives the CMake libraries the same runtime choice and includes
that choice in their cache key. This removes the executable's dependency
on an independently installed Visual C++ Redistributable; Windows system
APIs remain dynamic. The C runtime was already a dependency of previous
builds; its linking and distribution mode has changed.

The pre-release audit read the exact 2026 Microsoft terms for the actual
toolchain (`docs/LICENSE_AUDIT_REPORT.md` §4; texts saved in
`docs/release-candidate/license-docs/`). Facts it established, stated
without overclaiming:

- No Microsoft redistributable *file* ships — `dumpbin /DEPENDENTS` shows
  only Windows system DLLs; the import-table check proves the absence of
  a runtime DLL dependency, not license compliance or successful
  execution on a clean Windows installation.
- The static CRT object code **is embedded** in `toss.exe`. The exact
  2026 "Distributable Code" grant is affirmative and scoped to "code
  listed on the Distributable List" (VC Runtime merge modules and
  `VC\redist` files); the static `.lib` is not on that list, and the
  build-tool use grant authorizes building, not distribution.
- The 2026-10-15 release assessment records a supported project
  interpretation: the normal compiler CRT is treated as a GPL-3 System
  Library, and static application deployment relies on Microsoft's
  documented deployment method under the applicable product license.
  The maintainer confirmed eligible Community personal/free use for the
  current build. A missing standalone `.lib` entry alone does not establish
  a deployment ban. This is not a blanket license grant or legal guarantee;
  the proprietary CRT is not GPL-relicensed by Toss. Reassess when the
  toolchain or license basis changes. References and scope: `RELEASING.md`.

### Vendored FFmpeg (enters with the HEVC decode core)

| Item | Value |
|---|---|
| Version | 9.1 (verbatim release tarball, `third_party/ffmpeg/`) |
| Upstream | FFmpeg project — licenses preserved upstream, tree never edited |
| License of the built closure | **LGPL-2.1-or-later** — GPL components off, nonfree off (§2) |
| Configure line (Windows) | `FFMPEG_OPTIONS` in `build_support/ffmpeg/windows.rs`; enables the HEVC decoder, Matroska and MOV demuxers, file protocol and swscale from `--disable-everything` |
| Configure line (Linux and other Unix) | `FFMPEG_UNIX_OPTIONS` in `build_support/ffmpeg/unix.rs`; FFmpeg provides h264/hevc/vp8/vp9/mpeg4 video, aac/mp3/flac/opus/vorbis/ac3/dca/pcm audio, mov/matroska/avi/mp3/flac/wav demuxers, file protocol, swscale + swresample, from `--disable-everything --disable-autodetect` up. No AV1. Patent-encumbered decoders (H.264, HEVC, AAC, AC-3, DTS) are included by decision; patent licensing is separate from copyright licensing and is the distributor's to assess |
| Build mode | Windows: MSVC static (`--toolchain=msvc`). Unix: `configure` + `make`, static `.a` with `-fPIC`, plus Toss's own `media_shim.c`. Both ASM on (NASM required), driven by `build.rs` into `.native-cache`, only with the `media` feature; the same `config.h` license assertion runs on both |
| Distribution | LGPL source obligations apply at release time; re-checked in the pre-release audit (§1) |

---

## 4. What this file is not

- Not a copy of every upstream license text — upstream trees carry
  their own (`third_party/libarchive/COPYING`, `third_party/zlib/README`,
  `third_party/xz/COPYING`, `third_party/ffmpeg/COPYING.LGPLv2.1`,
  `LICENSE` for GPLv3), and the crate texts are staged under
  `scripts/release-licenses/` for packing.
- Not the audit itself, and not a legal verdict — the bounded engineering
  audit (clause-level evidence and the open decisions) is
  `docs/LICENSE_AUDIT_REPORT.md`; the notices file intended to ship with
  the exe is `docs/RELEASE_NOTICES_DRAFT.md`.

---

## 5. Release license/source checklist (from the 2026-10-11 audit)

Run against the actual release artifact before publishing. Evidence and
wording for each item: `docs/LICENSE_AUDIT_REPORT.md` §6–§7.

1. **Decide the source-conveyance route** for GPL-3 §6 / LGPL-2.1 §6 —
   **decided for the reviewable candidate: source published alongside the
   exe** (LGPL §6(a)+(d), GPL §6); draft packaging decision recorded in
   `docs/release-candidate/PACKAGE.md`. Not used: written offer. Nothing
   published yet; hosting happens only at the publishing step.
2. **Confirm the exact toolchain's Distributable Code clauses** — **read
   2026-10-11** (second pass): the exact VS2026 BuildTools MSLT, VC++ V14
   runtime terms, the product MSLT Distributable-Code section and the
   exact 2026 Distributable List page were read (texts saved under
   `docs/release-candidate/license-docs/`); toolchain verified stable
   (not preview); zero Distributable-List files ship, but the static CRT
   object code is embedded. Two scoped residuals are itemized in
   `docs/LICENSE_AUDIT_REPORT.md`: **R1** (§4.3 — whether the static CRT
   qualifies as a GPL-3 §1 System Library; the carve-out text itself
   exists) and **M1** (§4.2 — distribution authorization of the embedded
   CRT). The 2026-10-15 documented interpretation in `RELEASING.md`
   supersedes their historical unresolved status; no absolute verdict is claimed.
3. **Ship with the exe**: `LICENSE`, this file, the notices file built
   from `docs/RELEASE_NOTICES_DRAFT.md`, and
   `third_party/ffmpeg/COPYING.LGPLv2.1`.
4. **Include the staged crate texts** from `scripts/release-licenses/`
   (windows-rs + proc-macro2 family MIT/Apache-2.0, unicode-ident
   Unicode License v3).
5. **Notices must reproduce** the libarchive `COPYING` block, the zlib
   README notice, and `xz/COPYING.0BSD` (draft has all three).
6. **State prominently** that FFmpeg is used, LGPL-2.1-or-later, built
   with GPL/nonfree off (`config.h` invariants), and where its source
   lives.
7. **Tie source to the binary**: record the release tag/commit next to
   the exe's SHA-256 (`docs/logs/release-candidate.sha256`).
8. **Re-run** the license invariant (automatic in `build_support/ffmpeg/mod.rs`), the
   `avcodec.lib` symbol grep for GPL/IJG-sensitive objects, and items 3–5
   if any build input changed.
