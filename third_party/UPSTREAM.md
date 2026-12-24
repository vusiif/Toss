# Vendored dependencies

Unmodified upstream releases, committed so that release builds never depend
on whichever copy of a library happens to exist on the build machine
(ARCHIVE_BACKEND.md §25). Native C source trees remain unmodified: fixes belong in an adapter or upstream.
The specifically approved Rust adaptations below are explicit exceptions.

## What is here

| Library | Version | License | Role |
|---|---|---|---|
| [libarchive](https://www.libarchive.org/) | **3.8.11** | BSD-2-Clause-form primary notice (per-file exceptions listed in its COPYING) | archive reader and writer behind `ArchiveBackend` |
| [zlib](https://zlib.net/) | **1.4** | zlib license (permissive) | Deflate, so ZIP entries can be read |
| [xz / liblzma](https://tukaani.org/xz/) | **5.8.4** | **0BSD** for liblzma | LZMA / LZMA2, so 7z entries can be read and written |
| [unrarun](https://github.com/vusiif/unrarun) | **0.2.1** | **GPL-3.0-or-later** | RAR 1.5 to 7 decoder for encrypted archives, which libarchive cannot decrypt |
| [FFmpeg](https://ffmpeg.org/) | **9.1** | **LGPL-2.1-or-later** (GPL components *not* enabled, see below) | software HEVC decode + BGRA conversion behind the `media` feature |
| [xml-rs](https://github.com/kornelski/xml-rs) | **0.8.29** | **MIT** | Existing Word XML reader; default-off namespace snapshot optimization (xml-rs/ORIGIN.md) |
| [calamine](https://github.com/tafia/calamine) | **0.39.0** | **MIT** | XLSX reader with worksheet path and cell line break fixes ([origin](calamine/ORIGIN.md)) |
| [doxx](https://github.com/bgreenwell/doxx) | **0.1.4** | **MIT** | Terminal Word viewer adapted as internal crate (WORD_VIEWER.md §2) |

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
| libarchive | `https://github.com/libarchive/libarchive/releases/download/v3.8.11/libarchive-3.8.11.tar.xz` | `a3dc0872b1b39da34dc18ef1b944f0f11ffd37425d70ae04be679279f1cf43d2` | 28,484,306 B / 1,796 files |
| zlib | `https://zlib.net/zlib-1.4.tar.gz` | `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584` | 3,613,567 B / 263 files |
| xz | `https://github.com/tukaani-project/xz/releases/download/v5.8.4/xz-5.8.4.tar.gz` | `0014c7886930454fe8bd4228665b51af55eeae560ea135c9c4cd33f55b2591d9` | 11,947,792 B / 655 files |
| FFmpeg | `https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz` | `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433` | 93,638,336 B / 11,025 files |
| doxx | `https://crates.io/api/v1/crates/doxx/0.1.4/download` | `5eb8c750f34bb9a8756fea542618521e8cf0138681f50e9073abbd1a24f4ea6b` | See `third_party/doxx/ORIGIN.md` |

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

The maintainer has authorized the existing doxx internal adapter and, on
2026-10-27, the narrow xml-rs optimization documented in `xml-rs/ORIGIN.md`.
xml-rs comes from the verified 0.8.29 published crate (archive SHA256
`e450f9b2ed1dff33c94c12589a87338689467b9c4f5d8a5710bd09a847d2c8a7`).
Its default behavior is unchanged; only the Word dependency activates omission
of the unused event namespace snapshot. Preserve QName validation, provenance,
original license, patch contract and tests for both feature states. This is
not permission to patch other vendored components or enable new codecs.

## Spreadsheet adaptations approved 2026-11-03

The maintainer explicitly authorized formal inclusion of toss-sheet and the
calamine 0.34.0 two-file patch. `toss-sheet/ORIGIN.md` records selective xleak
0.2.6 reuse, cell color rendering support, original MIT notices and GPL-3.0-or-later
Toss adaptations; it is an internal library maintained independently, not an
upstream CLI binary. `calamine/ORIGIN.md` records the published Calamine 0.39.0 crate hash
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
