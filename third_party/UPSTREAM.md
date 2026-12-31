# Vendored dependencies

Unmodified upstream releases, committed so that release builds never depend
on whichever copy of a library happens to exist on the build machine
(ARCHIVE_BACKEND.md §25). Native C source trees remain unmodified: fixes belong in an adapter or upstream.
The specifically approved Rust adaptations below are explicit exceptions.

## What is here

| Library | Version | License | Role |
|---|---|---|---|
| [libarchive](https://www.libarchive.org/) | **3.8.12** | BSD-2-Clause-form primary notice (per-file exceptions listed in its COPYING) | archive reader and writer behind `ArchiveBackend` |
| [zlib](https://zlib.net/) | **1.4** | zlib license (permissive) | Deflate, so ZIP entries can be read |
| [xz / liblzma](https://tukaani.org/xz/) | **5.8.5** | **0BSD** for liblzma | LZMA / LZMA2, so 7z entries can be read and written |
| [unrarun](https://github.com/vusiif/unrarun) | **0.2.1** | **GPL-3.0-or-later** | RAR 1.5 to 7 decoder for encrypted archives, which libarchive cannot decrypt |
| [FFmpeg](https://ffmpeg.org/) | **9.1** | **LGPL-2.1-or-later** (GPL components *not* enabled, see below) | software HEVC decode + BGRA conversion behind the `media` feature |
| [calamine](https://github.com/tafia/calamine) | **0.40.0** | **MIT** | XLSX reader with worksheet path and cell line break fixes ([origin](calamine/ORIGIN.md)) |
| [doxx](https://github.com/bgreenwell/doxx) | **0.1.4** | **MIT** | Terminal Word viewer adapted as internal crate (WORD_VIEWER.md §2) |
| [rwml](https://github.com/HyunjoJung/rwml) | **0.1.5** | **MIT** | Legacy Word reader and DOCX writer, reduced and maintained here ([origin](rwml/ORIGIN.md)) |
| [toss-term-image](https://github.com/ratatui/ratatui-image) | **12.0.0** (derived) | **MIT** | Minimal terminal image widget (Halfblocks, Kitty, iTerm2, Sixel), reduced and maintained here ([origin](toss-term-image/ORIGIN.md)) |
| [pdf-assets](pdf-assets/ORIGIN.md) | Hayro 0.10.0 notices | **BSD-3-Clause / CC0-1.0** | Third-party notice texts for PDFium fonts, Adobe CMaps and CGATS profile shipped via Hayro ([origin](pdf-assets/ORIGIN.md)) |

The first three are permissive: static linking them into a single
executable carries no copyleft obligation, which matters because Toss
ships as one binary (ARCHIVE_BACKEND.md §44). FFmpeg is the exception —
LGPL 2.1+ — and its build keeps every GPL component **off**
(`THIRD_PARTY_NOTICES.md` §2), so the compiled closure stays LGPL while
Toss as a whole is GPL-3.0-or-later.

The xz tree also contains GPL-licensed command-line tools; `xz/COPYING` is
explicit that **liblzma itself is 0BSD** and that the GPL parts are the
tools, which Toss does not build.

## Provenance

| | Source | SHA-256 of release tarball | Extracted |
|---|---|---|---|
| libarchive | `https://github.com/libarchive/libarchive/releases/download/v3.8.12/libarchive-3.8.12.tar.xz` | `eee4c0cd98fd69ca77fa1d8aaca8fc5ecbb93551f3f577ab4fa81cee86faa950` | 28,889,416 B / 1,846 files |
| zlib | `https://zlib.net/zlib-1.4.tar.gz` | `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584` | 3,613,567 B / 263 files |
| xz | `https://github.com/tukaani-project/xz/releases/download/v5.8.5/xz-5.8.5.tar.gz` | `7393bd41ebac79c9817547f27b599a55db5574978f5902453f5a9e6665fec789` | 13,046,307 B / 688 files |
| FFmpeg | `https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz` | `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433` | 93,638,336 B / 11,025 files |
| calamine | `https://crates.io/api/v1/crates/calamine/0.40.0/download` | `553a225397137420dc7aac65d854e91063d61a311e642b5ab1ab65e4219418cb` | See `third_party/calamine/ORIGIN.md` |
| doxx | `https://crates.io/api/v1/crates/doxx/0.1.4/download` | `5eb8c750f34bb9a8756fea542618521e8cf0138681f50e9073abbd1a24f4ea6b` | See `third_party/doxx/ORIGIN.md` |
| rwml | `https://crates.io/api/v1/crates/rwml/0.1.5/download` | `620ee710f5ba70a6d7a8930961b11ca1623ceac0876ec7f910626fc6ba109aeb` | Reduced, see `third_party/rwml/ORIGIN.md` |
| toss-term-image | `https://crates.io/api/v1/crates/ratatui-image/12.0.0/download` | `0be0d5b279af3c6d1b269feeaa9a8faddb36a85944c6881b0b509a103e6953d7` | Reduced, see `third_party/toss-term-image/ORIGIN.md` |
| pdf-assets | Hayro 0.10.0 (`hayro-font 0.6.0`, `hayro-interpret 0.10.0`, `hayro-cmap 0.1.2`) | — (notice texts only) | See `third_party/pdf-assets/ORIGIN.md` |

unrarun has no release tarball. The copy holds 78 files of commit
`b24a8024287a5a494b897c46f42dc26813455f00`, byte for byte: `CMakeLists.txt`,
`LICENSE`, `NOTICE`, `include/` and `src/` without `src/cli/`. Its tests and the
reference projects in its own `third_party/` are left out. `build_support/rar`
builds it with `shim.cpp`, the interface Toss uses. Fixes belong upstream.

Every other tree is committed whole — the release tarball contents, not a pruned
subset. Pruning would save space and buy a build that only fails in ways
nobody can diff against upstream. Verbatim is the cheaper risk.

## Why these

Toss v0.1 needs ZIP, 7z and RAR/RAR5 on read, and 7z on write
(ARCHIVE_BACKEND.md §1, §18). One mature backend covers all of them, and
libarchive's archive-plus-filter model is the one that keeps room for the
tar/zstd/lz4 shaped inputs expected later (ARCHIVE_BACKEND.md §2).

zlib and liblzma are not optional extras: without them libarchive compiles
but refuses to inflate, so ZIP's Deflate entries and 7z's LZMA entries
cannot be read at all. RAR/RAR5 needs neither — libarchive carries its own
decoder and falls back to a bundled CRC32 when zlib is absent.

FFmpeg answers a different gap (TOSS_PROJECT_MASTER_CONTEXT §6.4): the
machine may have no HEVC decoder, and the corpus says that costs 366 of
3121 real files (~11.7%). Only the pieces that gap needs are compiled —
one decoder (hevc), two demuxers (matroska, mov), one protocol (file),
one pixel converter (swscale) — from `--disable-everything` up, exactly
as `build.rs` spells it. The spike that proved the capability lives in
the master context (§7.4–§7.6); this tree is that capability's source
of truth.

## What is deliberately not here

libarchive can be configured with bzip2, zstd, OpenSSL, expat, libxml2 and
more. None of them are vendored and none are enabled, because no current
milestone uses them (ARCHIVE_BACKEND.md §3, §37). A format or filter is
admitted when it has a use case, not because it is available.

FFmpeg is the same story told from the other end: everything except the
HEVC path is switched off at configure time, GPL components stay off
(`THIRD_PARTY_NOTICES.md` §2), and `--enable-nonfree` is forbidden
outright. Enabling a decoder because FFmpeg happens to ship it is what
the feature-admission test exists to stop (Toss_AGENTS.md §49).

## Approved Rust adaptations

The maintainer has authorized the existing doxx internal adapter. The xml-rs
adaptation of 2026-10-27 was removed when docx-rs 0.4.22 moved to quick-xml.
Since 2026-12-25 doxx carries its own Word reader derived from docx-rs 0.4.22,
so that crate is no longer a dependency.
On the same day the maintainer approved taking over rwml as a reduced copy.
`rwml/ORIGIN.md` lists what was kept and changed.
On 2026-12-26 the maintainer approved replacing `ratatui-image` 12.0.0 with the
reduced internal crate `third_party/toss-term-image` (including a self-contained
Sixel quantizer/encoder). `toss-term-image/ORIGIN.md` records what was kept and
what differs.
This is not permission to patch other vendored components or enable new codecs.

## Spreadsheet adaptations approved 2026-11-03

The maintainer explicitly authorized formal inclusion of toss-sheet and the
calamine two-file patch (originally approved on 0.34.0, now updated to 0.40.0). `toss-sheet/ORIGIN.md` records selective xleak
0.2.6 reuse, cell color rendering support, original MIT notices and GPL-3.0-or-later
Toss adaptations; it is an internal library maintained independently, not an
upstream CLI binary. `calamine/ORIGIN.md` records the published Calamine 0.40.0 crate hash
and the worksheet path and cell line break fixes. Style index capture
and cache handling now use the upstream implementation. Preserve `calamine/toss.patch`,
licenses, fixture provenance and regression contract; upgrades require re-review.
This approval does not permit unrelated patches, macros, new codecs or Office
layout/rendering claims. Only XLSX/XLSM/CSV/TSV are routed initially.

## Rules

- Do not edit files under `third_party/` except the specifically approved Rust adaptations above.
- Do not enable a format or filter without passing the admission test
  (ARCHIVE_BACKEND.md §37).
- Record the binary-size delta whenever the enabled set changes
  (ARCHIVE_BACKEND.md §26, §27). Measured deltas are in
  ARCHIVE_BACKEND.md, "Dependency decision record", and in
  TOSS_PROJECT_MASTER_CONTEXT §7.4–§7.6 for the FFmpeg closure.
- FFmpeg build flags live in `build_support/ffmpeg/windows.rs` and
  `build_support/ffmpeg/unix.rs`. Keep the upstream tree verbatim.
