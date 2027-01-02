# Toss

**Drop a file on it. Read, view, play or unpack it with one executable.**

Toss is an offline emergency file utility. On Windows, drag a file or directory
onto `toss.exe`. On Windows and Linux, you can also pass its path on the command
line. There is no home screen, installer, adjacent DLL directory or required
Office installation.

It aims to handle common tasks with minimal setup, while keeping the original
input unchanged. It complements specialised applications rather than replacing
their editing tools, format coverage or layout fidelity.

## What it does

The table describes the current development source. An older release executable
may support fewer features.

| Input | Default action |
|---|---|
| ZIP, 7z, RAR, TAR, TAR.GZ, TGZ, TAR.XZ, TXZ | Extract beside the archive into a new directory |
| Standalone GZ, XZ | Decompress beside the input into a new file |
| Directory | Create a 7z archive |
| JPEG, PNG, BMP, GIF, WebP, TIFF, ICO | Open the image viewer |
| MP4, MKV, WebM, AVI, MOV, MP3, FLAC, WAV | Attempt playback on the platform's media backend |
| DOCX | Read text, paragraphs and tables in the terminal, with supported picture previews |
| Word 97–2003 DOC | Read supported text, tables and pictures in the terminal |
| EPUB 2 and 3 | Read chapters, search text and view supported embedded images |
| PDF | View rasterized pages in the PDF viewer |
| XLSX, XLSM, CSV, TSV | Read tables in the terminal or export CSV and JSON |
| Unrecognised input | Show basic file information |

| Platform | Images and PDFs | Media | Word F5 preview |
|---|---|---|---|
| Windows x64 | Native viewer window | Media Foundation, with video-only HEVC software fallback for supported MP4/MKV files | DOC and DOCX to PDF |
| Linux x86-64, glibc 2.28 or newer | X11 or Wayland window, or a terminal fallback when input and output are terminals | Bundled FFmpeg and ALSA output | DOC and DOCX to PDF |

Playback depends on the streams and codecs in the file and on the available
display and sound device. On Linux, a video with audio can fall back to audio
playback when no display is available.

## Get started

Get the full-featured executable for your platform from
[GitHub Releases](https://github.com/vusiif/Toss/releases/latest). Use the accompanying
`SHA256SUMS.txt` to verify your download.

### Windows x64

Download `toss.exe` and drag a file onto it in Explorer. To use the command line,
open PowerShell in the directory containing `toss.exe`.

```powershell
.\toss.exe --help
.\toss.exe info .\photo.png
.\toss.exe .\archive.zip
.\toss.exe .\report.docx
```

### Linux x86-64

Download `toss-linux-x86_64` and run the following from the download directory.

```sh
chmod +x toss-linux-x86_64
./toss-linux-x86_64 --help
./toss-linux-x86_64 info ./photo.png
./toss-linux-x86_64 ./archive.zip
./toss-linux-x86_64 ./report.docx
```

Replace the example filenames with paths to your own files. Run the DOCX
command in a terminal to read the document interactively. Press `q` to quit.

Run `toss --version` (or `-V`) to print the version, for example when reporting a
problem.

### Open or process a file

Pass a file path to choose the action automatically. Extraction creates a new
directory beside the archive, and passing a directory creates a 7z beside it.
Use `info` to inspect the path without launching it or creating output files.

```powershell
.\toss.exe photo.png
.\toss.exe movie.mp4
.\toss.exe archive.7z
.\toss.exe .\Documents\
.\toss.exe report.docx
.\toss.exe report.doc
.\toss.exe paper.pdf
```

Explicit commands are available when you want to choose the action:

Check that `toss --help` lists `test` before using it. Older builds treat
unknown verbs as paths and may automatically extract the following archive.

```powershell
.\toss.exe extract archive.zip
.\toss.exe list archive.zip
.\toss.exe list --json --filter report archive.zip
.\toss.exe test archive.zip
.\toss.exe pack .\Documents\
.\toss.exe view report.docx
.\toss.exe view server.log
.\toss.exe play music.flac
.\toss.exe info unknown.bin
.\toss.exe info --json .\photo.png .\paper.pdf
.\toss.exe info .\program.exe .\library.dll
.\toss.exe info --verify-signature .\program.exe
.\toss.exe info .\package.msi
.\toss.exe info --verify-signature .\package.msi
.\toss.exe hash file.iso
.\toss.exe hash --sha256 --sha1 --crc32 file.iso
.\toss.exe --help
```

Quote paths containing spaces. Use a path such as `.\-report.docx` for a filename
beginning with a hyphen. In full builds, `hash` reads each regular file in chunks
and writes one lowercase SHA-256 digest per line, in input order. Passing any
explicit algorithm flag (`--sha256`, `--sha1`, `--crc32`) computes the selected
digests in a single pass and prints labelled `<alg>:<hex>` values per file.

For common formats, explicit `toss info` also reads bounded headers (without
opening a viewer or decompressing archives) to add a compact summary such as
image format and dimensions (plus ICO image count and TIFF page count), PDF
version and page/encryption status, WAV/FLAC sample rate and channels, and
archive container format (plus ZIP entry count). Pass `toss info --json <path> ...`
to print one JSON object per input line with the metadata fields and `details`.

With the `inspect` feature (included in `full`), `toss info` recognises Windows
PE images by their headers on Windows and Linux. It reports PE32 or PE32+,
EXE or DLL, machine type, subsystem, embedded file version, product and
company when available. `Imports` and `Delay imports` list ordinary and
delay-loaded libraries separately (up to 128 names per table). Toss reads
the names from the file without loading libraries or resolving dependencies.
Libraries loaded dynamically at runtime may be absent from both lists.

For PE files, plain `info` reads metadata on demand with a 2 MiB data cache limit. Its
`Certificate table` field describes the embedded directory only. A table
marked `present (not verified)` may contain unusable data. Invalid optional
directories or inspection limits can leave individual fields unavailable.
Unrecognised headers fall back to the usual file report. Automatic mode
and drag-and-drop keep their existing behaviour.

On Windows, `info --verify-signature` reports two independent checks for each
PE file. `Embedded signature` checks Authenticode data in the file. `Catalog
signature` checks membership in a signed catalog installed on this computer.
For example, a Windows component can have no embedded certificate table and
still pass catalog verification.

Toss searches by SHA-256 member hash first, then tries SHA-1 for older catalogs
if needed. It checks up to 16 matching catalogs per algorithm and stops at
the first member accepted by WinVerifyTrust. The reported algorithm identifies
the member hash, not the catalog signer's signature algorithm. This opt-in
check can read the entire file multiple times. Toss disables the verification
UI, restricts URL retrieval to the local cache and skips revocation checks.
It does not launch the input. Opening a network path can itself require network
access.

- `verified` means the local Windows policy accepted the signature. It does
  not guarantee that the program is safe or that the certificate is still valid
  against current revocation data.
- `failed` reports a specific failure such as a digest mismatch. `not verified`
  can indicate a missing trust chain or an unrecognised signature. Nonzero
  Windows verification results include the native status code.
- `not found` refers to the individual check. A missing local catalog match
  does not rule out a signature on a different system. `not checked` can
  indicate an unreadable table, a lookup error or unavailable Windows APIs.
  A catalog inspection limit is reported as `not verified`.

The exit status describes whether Toss produced the report. A failed signature
check can appear in a successful report. Do not use exit code 0 as a trust check.

On Windows and Linux, `info` with `inspect` also recognises Windows Installer
packages by content. It reads the MSI Property table for the product name,
version, manufacturer, language ID, product code and upgrade code. The
optional summary adds the platform and language template (such as `x64;1033`)
and the package code. These values come from the package. They do not establish
publisher identity or describe the installed state of this computer.

Toss reads the compound file directly. It does not run the installer, apply
transforms or unpack cabinets. Automatic mode is unchanged. The MSI reader
accepts files up to 512 MiB, limits compound file reads to 16 MiB and checks
at most 4,096 property rows.
Unrecognised databases, unreadable required streams and packages outside these
limits fall back to the basic report. Missing or invalid summary fields are
omitted independently.

On Windows, `info --verify-signature` checks a recognised MSI package's
embedded signature using the Windows Installer trust provider. The
`MSI signature` field reports the result under the same local, cache-only
policy as PE verification, with revocation checks disabled. This applies to
the package itself. Toss does not verify external cabinets, transforms or
installed files, or search catalogs for MSI packages. Windows may read the
whole package during verification, outside the metadata budget.

A missing signature stream is reported as `not found`. An empty stream or
an extended signature stream without the primary stream is reported as
`not checked`. Other platforms can report stream absence but require Windows
to verify a signature. A successful report can contain a failed check.

Use `list` to inspect archive headers without creating files. Each archive
heading is followed by tab-separated rows with a type (`file`, `dir`
or `other`), declared bytes (`-` when unknown) and a quoted name. Control
characters are escaped. Use `--filter <text>` to keep only members whose path
contains `<text>`, and `--json` to write one JSON object per archive with
`archive` and `entries` (`type`, `size`, `path`). Listing stops at 100,000 members or 16 MiB of retained
member names per archive. A successful listing does not certify individual
files or extraction paths. To open a path literally named `list`, use
`toss -- list`.

For 7z and RAR archives with encrypted contents, `list` shows member names
without a password unless the names are encrypted too (see [Passwords](#passwords)).

Use `toss test backup.tar.xz` to stream the contents without writing files.
Toss reports the entry count only after reading the archive and checking
the sizes and checksums available to the decoder. The default limits are
100,000 entries, 32 GiB per member and 64 GiB in total. Encrypted ZIP, 7z
and RAR members need their password (see below). Sparse TAR members are
unsupported. Plain TAR has header checksums only,
so same-length changes to file data can go undetected. A successful test
does not establish that paths are safe to extract or that the files are
authentic. Use `toss -- test` for a path literally named `test`.

Toss reads nonempty ustar, PAX and GNU archives as `.tar`, `.tar.gz`, `.tgz`,
`.tar.xz` or `.txz`. Use `toss list backup.tar.xz` to inspect the members
or `toss backup.tar.xz`
to extract them into `backup/`. Links appear as `other` and are skipped.
On Windows, Toss interprets untagged TAR names as UTF-8. Archives using
legacy local encodings may fail to open.
You can list sparse members and see their logical sizes, but extraction stops
if it encounters a sparse map. Empty or legacy TAR files without a recognizable
header are unsupported.

For compressed TAR, listing and extraction verify the entire stream before
publishing results. Toss accepts one gzip member or one XZ stream containing
TAR. It rejects concatenated streams and unexpected trailing data.
The expanded stream, including skipped entries and headers,
is limited to the total output budget plus 128 MiB per pass. Listing uses the
default 64 GiB budget. Up to 1 MiB of zero padding may follow the TAR end blocks.

Gzip verification covers the CRC and original length. XZ verification covers
the blocks, index and footer. XZ files must include a supported data check
(CRC32, CRC64 or SHA-256). The XZ decoder has a 96 MiB memory limit, including
its dictionary. This limit applies only to the decoder. XZ stream padding
may contain up to 1 MiB of zeros in groups of four bytes.

Standalone `.gz` and `.xz` files (such as `server.log.gz` or `dump.sql.xz`)
decompress to a single file beside the input (`server.log`, `dump.sql`) under
the same output-size caps, 96 MiB XZ memory limit, trailer checks and
no-overwrite staging rules. Use `toss test server.log.gz` to verify a
standalone compressed file without writing output. A file made by joining
several `.gz` or `.xz` files decompresses to their joined contents, and the
output-size caps cover all of them together.

When passing multiple paths without an explicit command, Toss processes them in
order and continues after an individual error. Per-file results and a final
success/failure/skipped summary go to standard error; standard output keeps the
normal file content. Unsupported operations count as skipped. Any failed or
skipped item makes the process return the first such item's nonzero exit code,
even if later files succeed. Existing output is never overwritten. Single-file
behaviour and explicit commands such as `view`, `info` and `extract` retain their
existing stop-on-error behaviour.

### Passwords

Toss opens password-protected ZIP archives (WinZip AES and the older ZIP
encryption), 7z and RAR archives and PDF files. When it runs in a terminal with a
single file, it asks for the password without showing it and allows three
tries. Dropping one file on `toss.exe` works the same way.

Toss does not ask when it is given several files, or when standard input,
output or error is redirected. Scripts can pass the password on the first line
of standard input, for one file at a time:

```powershell
Get-Content password.txt | toss extract --password-stdin backup.zip
```

`extract`, `list`, `test` and `view` accept `--password-stdin`; `view` only for
PDF.
Toss never takes a password as an argument, because other programs can read
arguments and shells keep them in their history.

- `list` needs a password only for 7z and RAR archives with encrypted names. ZIP does
  not hide member names.
- 7z and RAR 4 or older have no separate password check. Until a first file or the encrypted names
  have been read correctly, Toss reports damaged data as a wrong password.
- Encrypted 7z archives can use LZMA, LZMA2, PPMd or no compression, with the
  usual filters. Toss does not support other methods such as BZip2, nor
  encrypted self-extracting archives. Reading one takes at most 1 GiB of memory
  for each dictionary.
- Encrypted RAR archives of versions 1.5 to 7 can be read, with dictionaries
  up to 1 GiB. Toss does not join archives split into volumes and does not read
  encrypted self-extracting archives.
- The older ZIP encryption is weak, and checks a password against a single
  byte. Occasionally a wrong password is therefore reported as damaged data.
- For PDF files with RC4 or AES-128 encryption, Toss accepts the password for
  opening the file but not the separate owner password.
- A PDF password with characters outside ASCII may be refused in those older
  PDF files.

A missing or wrong password exits with code 3 (unsupported). So do encrypted
Word and Excel files and encrypted or DRM-protected EPUBs, which Toss
cannot open even with a password. In automatic mode with multiple paths they
count as skipped. Code 6 is for damaged input.

## Split and rejoin files

`split` takes the part size in decimal bytes and creates a new output directory
with numbered parts and a `manifest.json` file. Keep the manifest and all parts
together. `join` checks each part's size and SHA-256 before publishing the
reconstructed file. Both commands refuse to replace existing output and handle
up to 10,000 parts.

```powershell
.\toss.exe split file.iso 100000000 file-parts
.\toss.exe join file-parts\manifest.json restored.iso
```

## Interactive text and log reading

Run `toss view server.log` or `toss view config.json` with both standard input
and standard output attached to a terminal. The `text-reader` feature ships in
`full`. It accepts one regular, non-symlink file with a known text suffix
(case-insensitive) after the existing format checks leave the type unknown.
Known suffixes cover logs and plain text, rotated logs (such as `.log.1` or
`.log.20261231`), common extensionless text names (`README`, `LICENSE`,
`Makefile`, `Dockerfile`, etc.), Markdown, JSON, XML, HTML, YAML, TOML,
INI and similar configuration files, subtitles, patches, and common script and
source files. The [full list](src/backend/text_reader/sample.rs) is in the
source. Files are shown as plain text, without formatting or highlighting.
CSV and TSV open in the table viewer.
Opening the path directly or using `toss info` still prints metadata. Redirecting
either stream or supplying multiple text files leaves `view` unsupported
(exit 3).

The reader samples the first 64 KiB. It accepts nonblank UTF-8 text and
BOM-marked UTF-16 LE/BE. An unmarked sample that is not valid UTF-8 opens as
GB18030, which covers GBK and GB2312, if it decodes without errors and mostly
contains common Chinese characters. The title bar shows the encoding in use.
This is an inference: Japanese or Korean text in EUC encodings can be mistaken
for Chinese, and very short text made up of rare characters can be refused. If
the first 64 KiB are plain ASCII, the file is read as UTF-8 and GBK characters
further on are a decoding error. Binary-looking samples are rejected. A later
decoding error restores the terminal and reports an invalid input (exit 6). The
reader treats LF and CRLF as line endings, expands tabs to four-column stops and
displays control characters as inert text. Reading starts before indexing
finishes.

| Key | Action |
| --- | --- |
| Up / Down, Page Up / Page Down | Scroll by line or page |
| Home / End | Return to the start or request the last page |
| Left / Right, Shift + Left / Right | Scroll by eight columns or one screen width |
| `g` or `c`, number, Enter | Jump to a line or display column, starting at 1 |
| `/`, text, Enter | Start a case-sensitive literal search |
| `n` / `N` | Cycle through matching lines, moving the first match into view |
| `p` | Pause or resume indexing and search |
| Esc | Close the prompt, clear search or stop indexing until resumed |
| `r` | Reopen the file from the start |
| `q` or Ctrl+C | Quit outside a prompt, or use Ctrl+C at any time |

Search counts matching lines and retains the first 4096 for navigation.
On file replacement, a change in size or a new modification time, the reader
pauses and prompts for a reload. Press `r` to check the new file and start over.
In-place edits preserving both size and modification time can go undetected.
A jump within a very long line may need to decode the line again from the start.

The standalone development example skips the sample checks and can be told to
read a file without a BOM as GB18030.

```text
cargo run --locked --release --example text_reader -- --gb18030 legacy.log
```

## EPUB reading

Drop an `.epub` file onto Toss or run `toss view book.epub`. Press `o` for
the chapter outline in the book's reading order, `s` to search, and `q` to
quit. Use `<` and `>` to select an embedded JPEG, PNG, GIF, BMP or WebP, then
Enter to open it in builds with an image viewer. Redirect stdout to export
plain text in reading order.

This reader supports UTF-8 XHTML chapters and uses simplified paragraph layout.
It ignores styles, scripts and remote resources. Encrypted or font-obfuscated
packages and non-XHTML spine entries are unsupported. The EPUB size limit is
128 MiB, with up to 1,024 spine entries, 16 MiB of expanded chapter markup and
65,536 content blocks.

## Word terminal reading

Terminal reading remains a core feature. It provides a lightweight view of a
document's content, rather than reproducing Word's paper layout.

| Key | Action in document reading mode |
|---|---|
| Up / Down | Scroll |
| Left / Right | Previous / next screen page |
| `<` / `>` | Select the previous / next picture |
| Enter | Open the selected supported original picture in the native viewer |
| `s` | Search |
| `n` / `p` | Next / previous search result |
| `h` / F1 | Help |
| `q` | Quit |
| F5 | On Windows and Linux builds with `word-pdf`, preview the entire DOC or DOCX as PDF |

On Linux, F5 opens a PDF window when an X11 or Wayland display is reachable.
In WSL, that window can appear on the Windows desktop. Focus the preview window
and press Esc or close it to return to the document. When the PDF is drawn in
the terminal, press `q` or Esc to return.

F5 conversion is on demand, runs locally in a subprocess of the same executable,
and requires no Office installation. It does not save a PDF beside your document.

WorDF converts both legacy DOC and DOCX. Legacy DOC preview may simplify
the original layout.

For plain text, redirect standard output:

```powershell
.\toss.exe report.docx > report.txt
.\toss.exe report.doc > report.txt
```

Redirected Word output contains text and image placeholders, without the
interactive interface or ANSI styling. This is not OCR, and does not extract
text drawn inside pictures. Structured Word/PDF JSON export is not implemented.

The current literal case-insensitive search finds all non-overlapping matches,
using original UTF-8 byte positions. It uses Unicode simple case folding, without
locale-specific or normalization equivalence. Search retains up to 4096 results
and 16 MiB of shared source text, and reports a reached limit. Paragraph hits
navigate to their wrapped line; table hits navigate to their row. Per-cell table
highlighting is not implemented.

## Image and PDF windows

The native image decoder limits output to 32,768 pixels per side, 64 Mi pixels
and 256 MiB of BGRA storage, with recoverable buffer allocation errors. This
does not cap all allocations inside Windows image codecs.

WebP uses a bundled decoder on every platform, so Windows needs no WebP
extension. Lossy, lossless and transparent images are supported. Animated WebP
shows its first frame. Embedded colour profiles are not applied.

Multi-page TIFF files open in page mode (up to 1,024 pages, turning pages with
Left / Right or PgUp / PgDn); single-page TIFF files browse neighbouring images
in the same folder. Windows reads them with its own codec and
Linux with a bundled one, which does not cover CCITT Group 3 fax compression.
A TIFF that uses a compression method Toss cannot read ends with exit code 3.
Icons show their largest picture. A TIFF or ICO file is recognised by its
suffix, or by its contents when it has no suffix.

The Windows and portable image viewers apply JPEG, WebP and TIFF orientation, including
mirrored photos. Missing or invalid tags leave the stored orientation unchanged.
Axis swaps reuse the pixel buffer and need at most 8 MiB of visited bits.
Portable decoding converts pixels in place. A 16-bit RGBA source can temporarily
require up to 512 MiB for its pixel buffer, plus codec working memory.

Images fit the window on opening and follow window resizing until manually
zoomed. Use the mouse wheel to zoom and drag to pan; `F` returns to fit mode.
`+` and `-` also zoom, around the middle of the window.
Left / Right browse neighbouring supported images, or turn PDF pages. PDF
navigation stops at the first and last pages.

PDF pages use a fixed 144 dpi raster. Window zoom enlarges that raster, rather
than rendering new detail at every zoom level. Complex pages can take time to
render. Toss asks for the password of a protected PDF.

Pages are drawn by a second Toss process that may use up to 2 GiB of memory and
60 seconds for a page. A damaged or hostile page that needs more is reported as
an error, and the other pages stay readable.

## Media controls

For video, Space pauses/resumes, Left / Right seek by five seconds, Up / Down
change volume, `F` toggles fullscreen, and Escape closes playback. Volume does
not apply to the silent HEVC software fallback.

The Windows HEVC software fallback accepts up to 16,384 pixels per side
and 36 Mi pixels per frame (144 MiB of packed BGRA). Reference frames,
playback buffers and decoder working memory are additional.

Pure audio uses the existing console, without opening a video window:

| Key | Audio action |
|---|---|
| Space | Pause / resume |
| Left / Right | Seek backward / forward five seconds |
| Up / Down | Change renderer volume by ten percentage points, clamped to 0–100% |
| Esc, `q`, Ctrl+C | Stop and exit |

A seek while paused returns to paused playback. Seeking to/past a known end
finishes playback. Volume is best-effort when the system renderer does not expose
its control service. Commands wait for asynchronous session acknowledgements;
held Space does not repeatedly toggle pause, and input processing is bounded.
Normal exit restores the previous console input mode. Playback status goes to
stderr, with no progress-bar TUI or playlist.

Keyboard input is enabled only when standard input is a real console. With a
pipe, file, null stdin or no console, audio plays to completion and does not read
stdin or allocate a replacement console. Source files are opened read-only.

## Limits and file handling

- With `content-detection` (included in `full`), automatic classification uses
  bounded KindProbe checks for supported binary formats. Confirmed Word and
  Excel containers go to their readers even with a misleading extension.
  A ZIP-like container with unresolved content is kept out of automatic
  extraction. Unconfirmed inputs can still use the existing extension and
  header fallback where appropriate, including extension-based CSV/TSV input.
  Builds without the feature retain extension-first classification.
- Word reading simplifies layout. Complex charts, drawings, floating objects,
  merged tables and legacy picture formats may be omitted or represented by
  placeholders. Terminal screen pages are not Word's physical paper pages.
- Word-to-PDF preview may simplify layout or omit chart details. It is a preview
  aid, not a fidelity guarantee or a public PDF export command.
- Picture decoding and document loading have format-specific byte/count/pixel
  budgets. PDF input is limited to 128 MiB, and each page to 8192 pixels per side
  and 16 megapixels at the fixed rendering scale. These are not hard limits on
  all parser/renderer internal memory allocations.
- Archive extraction checks member paths and skips links, devices and special
  files. Trial defaults are 64 GiB total output, 32 GiB per file and 100,000
  members, counting directories and skipped entries too. Toss checks declared
  sizes before creating each file and actual output before each write.
- Extraction first writes to a unique temporary directory beside the destination
  and commits it without replacing any existing target. Ordinary failures clean
  up this operation's staging directory; interruption or cleanup errors can leave
  a temporary directory, whose path should be retained for diagnosis. Directory
  packing likewise stages a closed, nonempty archive beside its destination and
  publishes it without replacing an existing output. Ordinary failures remove
  its owned staging directory; abrupt termination can still leave temporary data.
- For gzip and XZ TAR archives, Toss can avoid decoding the archive twice.
  It checks whether available space covers the total output limit, allocation
  slack and metadata for the maximum member count, plus any requested reserve.
  If so, it reads the archive once into staging and verifies the compression
  trailer before publishing. Otherwise it scans the headers to estimate space.
- The header scan uses declared logical sizes, filesystem allocation units and a
  provisional per-entry allowance. The additional reserve defaults to zero for
  this trial; an empirical safety-margin policy is still pending. Unknown sizes,
  query failures or insufficient estimated space require `y/N` confirmation.
  Preflight checks elapsed time between members. After 60 seconds it can
  stop early and require the same confirmation for an incomplete estimate.
  One native header read or skip can take longer. Accepting this risk leaves
  all extraction byte and member limits in force.
  Noninteractive use refuses that risk unless explicitly accepted. This estimate
  does not guarantee sufficient space or bound the decoder's internal memory/time.
- Unknown, encrypted, damaged or unsupported files can be refused with a
  diagnostic. Identifying an extension does not establish that a file is valid.

Extraction limits can be adjusted explicitly (sizes are decimal bytes):

```powershell
.\toss.exe extract archive.zip --max-total-bytes 68719476736 --max-file-bytes 34359738368 --max-entries 100000
.\toss.exe extract archive.zip --reserve-bytes 1073741824
.\toss.exe extract archive.zip --accept-space-risk
```

`--accept-space-risk` bypasses only the space-risk prompt, never the hard output
limits. The first command shows trial defaults; the reserve example is a user
choice, not a recommended universal value. No fixed compression-ratio multiplier
is used. Transactional extraction is implemented for Windows, Linux and macOS.
The Windows and Linux releases have completed archive regression tests.

On WSL, a Windows drive mounted under `/mnt/c` may reject the atomic
no-replace rename needed to publish an archive or extracted directory.
Use the Windows executable on that drive, or copy the input to the Linux
filesystem before running the Linux binary. Toss will not replace an
existing output to work around an unsupported rename operation.

## Build from source

The manifest currently requires **Rust 1.101.0 or newer**. Use the checked-in
`Cargo.lock`. The default feature set is intentionally minimal; use `full` for
all current functionality:

```powershell
cargo build --release --locked --features full
cargo test --locked --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo fmt --check
```

The Windows executable is `target\release\toss.exe`. The repository configures
static CRT linking for the Windows MSVC target. Native builds require the MSVC
C/C++ build tools and CMake; the HEVC fallback additionally needs NASM and the
MSYS2 bash/make tools used by `build_support/ffmpeg/windows.rs`. First builds may take several minutes.
Linux builds need CMake and a C++23 compiler with its static library
(GCC 13 or newer; `libstdc++.a`).
Cargo dependencies must be downloaded before using `--offline`.

Features include `archive`, `image`, `media`, `inspect`, `hash`, `file-parts`,
`content-detection`, `text-reader`, `word`, `pdf`, `word-pdf`, `spreadsheet` and
`epub`. The `full` feature enables all of them.

## Development and verification

This is an evolving utility. Local development binaries are kept separately
under `dist/`; those binaries, private documents, downloaded corpora and
`.sandbox-test/` results are not source inputs or repository deliverables.
A source update does not itself publish a new release.

See [TESTING.md](TESTING.md) for the release test results and remaining device,
format and first-use checks. When reporting a bug, include the Toss version,
operating system, command or action, observed behaviour and a shareable minimal
sample. Avoid posting private documents.

## Dependencies and provenance

Toss uses libarchive/zlib/liblzma, `unrarun` 0.2.1 (encrypted RAR) and pure-Rust
WinZip AES (`aes`/`hmac`/`pbkdf2`/`sha1`) for archives, Windows imaging and Media
Foundation APIs, and a narrowly configured FFmpeg HEVC fallback. Word terminal
reading adapts **doxx 0.1.4** (MIT, Brandon Greenwell), with a small reader derived from **docx-rs 0.4.22** (MIT, bokuweb), uses
a reduced copy of **rwml 0.1.5** (MIT) for binary DOC, and draws terminal pictures
with **toss-term-image** (derived from `ratatui-image` 12.0.0). PDF rendering uses **Hayro 0.10.0**. Word-to-PDF
preview uses WorDF and its **docxide-pdf 0.19.0** backend. The internal
**toss-sheet** viewer selectively adapts xleak 0.2.6 and uses the vendored
Calamine 0.40.0. File type detection uses **KindProbe 0.2.1**, WebP images
use **image-webp 0.2.5**, and portable TIFF decoding uses **tiff**. Exact dependency versions are in `Cargo.lock`.

The doxx 0.1.4 crate archive SHA256 is
`5eb8c750f34bb9a8756fea542618521e8cf0138681f50e9073abbd1a24f4ea6b`.
Vendored doxx contains Toss-specific loader, rendering, resource-budget and UI
adaptations; it is not an unmodified upstream distribution.

Original licence texts are retained with vendored sources, including
[the doxx licence](third_party/doxx/LICENSE),
[the docx-rs licence](third_party/doxx/LICENSE-docx-rs),
[the rwml licence](third_party/rwml/LICENSE), and
[PDF asset licensing](third_party/pdf-assets/LICENSE.txt).
The three binary DOC test fixtures come from rwml 0.1.4's repository-owned
synthetic benchmark corpus, exported with LibreOffice's Word 97 filter;
[their MIT licence](tests/fixtures/word-legacy/LICENSE-rwml) is retained.
They contain no user documents. Their tests check selected body/cell text,
not complete floating-object layout or Word pagination.

Third-party components retain their respective licences. Binary release
packaging must provide the applicable notices and corresponding source; a
single-executable runtime does not remove those distribution obligations.

## Licence

Copyright (C) 2026 IceLolly.

Toss is licensed under **GNU GPL version 3 or, at your option, any later version**.
See [LICENSE](LICENSE). SPDX: `GPL-3.0-or-later`.


### Excel / CSV tables

Full builds open `.xlsx`, `.xlsm`, `.csv` and `.tsv` directly, including via
`toss view data.xlsx`. In a terminal, arrow keys navigate, Tab switches sheets,
`/` then Enter searches, Esc cancels a search, `?` shows help and `q` quits.
The interactive viewer uses column-letter labels by default. Use `--header`
to promote the first occupied row to a fixed header.

```powershell
.\toss.exe data.xlsx
.\toss.exe view data.csv
.\toss.exe data.xlsx > first-sheet.csv
```

Redirected stdout exports UTF-8 CSV from the first worksheet by default. With
`toss view`, use `--sheet` to select another worksheet or `--format json` for JSON.
Both formats write rows directly from the parsed worksheet. The interactive
viewer samples up to 100 data rows for column widths and draws the visible
cells. Toss keeps parsed data in memory. For XLSX and XLSM, it stores values
and formulas separately and indexes consecutive cells together. Gaps still
count toward the worksheet's rectangular cell limit, including cells with
a formula but no cached result.

CSV and TSV store each record's text with an index of its fields.
Short records use no storage for missing fields, but the cell limit still
counts every row at the width of the widest record.

Numeric-looking CSV fields remain strings. Toss displays cached formula results
without recalculating them. If a formula cell looks blank, select it to see
`No cached result` or `Cached empty string` in the status bar. Press Enter
to inspect the formula and its result. The grid and CSV export leave both
cases blank. JSON distinguishes them as `null` and `""`, respectively.
XLSM macros are not executed. Charts and Office
page layout are not reproduced. CSV/TSV supports UTF-8 (with optional BOM),
BOM-marked UTF-16 LE/BE, and strict GB18030 fallback when unmarked UTF-8 is invalid.
The fallback emits an inference notice; it is not reliable encoding detection.
Malformed sequences are rejected without replacement characters. Legacy
`.xls`, `.xlsb` and `.ods` are not yet routed to the table viewer.
General numeric display retains the parsed value's precision without forced
two-decimal rounding or automatic grouping. The interactive XLSX viewer supports
common percentage, decimal-place, grouping, currency, zero-padding and scientific
formats, including simple negative/zero sections. Unsupported conditions, fractions
and complex accounting formats fall back to raw values; dates retain the existing
normalized date/time display. Search follows displayed values; clipboard and
CSV/JSON retain raw typed values.

Interactive tables start with white text on a black background. Press `T` to toggle
original Excel colors (including default black text on white), or back to black/white.
The first toggle on a large styled sheet may pause briefly while Toss reads colors
and borders. Further toggles on that sheet reuse the cached styles. Switching sheets
in black/white mode defers this work until you press `T` on the new sheet.
In original-color mode, Toss reads styles along with the new sheet's values.

To limit peak memory, the viewer releases the current XLSX sheet before loading
the next one. If loading fails, Toss restores the previous sheet from the workbook
snapshot in memory. Restoring a large sheet can take as long as opening it.
Viewer borders and titles stay on a dark background in both modes. Gray row/column
grid lines are reading guides. Explicit XLSX cell borders use the stored edge positions
and colors only in original-color mode. Black/white mode ignores source borders
and uses uniform gray thin grid lines solely for reading.
Thin, thick, double, dotted and dashed lines have terminal approximations; merged-cell
outlines, diagonal borders and exact Excel junction geometry are not reproduced.
Original-color viewing renders cell text colors and solid fills from XLSX styles
and themes (direct RGB/ARGB, indexed palettes, theme colors, and HLS luminance tint).
Header colors follow the source header row when present. Search matches and cursor
selection take visual precedence over cell colors. Excluded features (conditional formatting, pattern/gradient
fills, rich-text run colors, row/column default styles) fall back to the active mode's default colors.
Test scratch output is configurable via `TOSS_SHEET_TEST_TMPDIR` (defaulting to
`.sandbox-test/spreadsheet-unit`).

Trial limits include 64 MiB input, 1 MiB per cell, four million rectangular XLSX
cells, and 250,000 CSV records / two million rectangular CSV cells. XLSX also has
ZIP member and expanded-byte limits. These are admission/display safeguards,
not universal parser memory/CPU guarantees. Small-file startup and first-readable
content are the primary performance targets. A minimal build can enable the
`spreadsheet` Cargo feature separately; no standalone viewer or sidecar is needed.


Table options are available after `view` and require exactly one input file:

Interactive viewing defaults to column-letter labels and keeps the first occupied
row as ordinary selectable/searchable data, preserving source cell coordinates.
Use `--header` to explicitly promote that row to a fixed header. Redirected output
retains the existing first-row-as-header convention for script compatibility;
`--no-header` explicitly exports the first row as data with generated column labels.

```powershell
.\toss.exe view data.xlsx --sheet "Sheet2" --format json > sheet.json
.\toss.exe view data.csv --no-header --delimiter ";"
.\toss.exe view data.xlsx --header
.\toss.exe view legacy.csv --encoding gb18030
.\toss.exe view data.xlsx --sheet "Sheet2" --format csv > sheet.csv
```

`--sheet` selects an exact worksheet name. `--no-header` treats the first occupied
row as data and generates column-letter headers; exported CSV still includes those
headers. `--delimiter` accepts one ASCII byte and applies only to CSV/TSV. Omit it
for ordinary comma CSV or tab-separated TSV. Explicit `--format csv` or
`--format json` always writes to stdout and exits, including in a terminal.
Without an explicit format, the usual interactive/redirected behavior remains.
`--encoding` applies only to CSV/TSV: `auto` (default), `utf-8`, `utf-16le`,
`utf-16be`, `gb18030`, or `gbk` (the GB18030-compatible path). Explicit encoding
must agree with any BOM. UTF-16 without a BOM requires an explicit encoding;
NUL text is rejected. Both raw input and decoded UTF-8 are limited to 64 MiB.
If a quoted CSV/TSV field is still open at end of input, Toss keeps the parsed
result and warns on stderr and in the interactive viewer that rows may be merged.

JSON contains `sheet`, `rows`, `columns`, `headers` and a two-dimensional `data`
array. Numeric cells and booleans keep their JSON types; CSV text stays text,
including leading zeros. An empty CSV field is `""`, while a column missing
from a short record is `null`. Dates are strings, absent Excel values and caches
are `null`, and explicit empty-string caches remain `""`. Duplicate header names
do not overwrite data cells. The export uses cached values and omits formula
recalculation, charts and Excel layout. For JSON, process one file per command.
