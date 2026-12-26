# Upstream Provenance: doxx 0.1.4

## Provenance

- **Crate**: `doxx`
- **Version**: `0.1.4`
- **Release Source**: [crates.io/crates/doxx/0.1.4](https://crates.io/crates/doxx/0.1.4)
- **Repository**: [https://github.com/bgreenwell/doxx](https://github.com/bgreenwell/doxx)
- **Author**: Brandon Greenwell <greenwell.brandon@gmail.com>
- **License**: MIT (see [LICENSE](LICENSE))
- **SHA-256 of `.crate` tarball**: `5EB8C750F34BB9A8756FEA542618521E8CF0138681F50E9073ABBD1A24F4EA6B`
- **Word reader derived from**: `docx-rs 0.4.22` (SHA-256 `7FDF00E8AF6D0B3E92D4BBF9B76F773D8B84EA80F310324AD16CBDC2E653E02C`)

## Role in Toss

`doxx` provides the terminal document viewer, document model, and Word XML parsing adaptation for `.docx` files when the optional `word` feature is enabled.

## Image budget test portability (2026-12-19)

The image budget regression suite runs both as an independent Rust 2021
integration test and as a module of Toss's Rust 2024 Word tests. It checks
both half-block colours and carries the CRC of its fixed PNG header locally
so it needs no helpers from the parent test crate.

## Terminal picture query (2026-12-22)

`src/picker.rs` replaces `Picker::from_query_stdio`. When the terminal does not
answer, ratatui-image 11 left a thread waiting on stdin, which swallowed the
next key and then restored the terminal mode it had saved. Version 12 (checked
2026-12-26) has no such thread, but returns on a timeout without restoring the
mode and drops keys typed right behind the replies. The replacement waits with
a deadline and always restores the mode. Toss's terminal image viewer compiles
the same file. Windows behaviour is unchanged.
Since 2026-12-26 `doxx` links the reduced internal crate
`third_party/toss-term-image` instead of the crates.io `ratatui-image` crate.

## Unused code removed (2026-12-26)

Toss never called these parts of upstream, so they are gone: the Markdown,
text, CSV, JSON and ANSI exports, citation extraction, the configuration file,
the vim and less key sets with their half-page keys, the saved reading state
(its load and save did nothing), the old picture renderer, and upstream's own
viewer loop. `serde` and `serde_json` went with them.

## Direct maintenance (2026-10-27)

- Media validation is independent of retention: product viewing keeps internal
  document-relationship targets, and redirected text consumes media with the
  same CRC/count/byte checks while retaining no payload. A validated member-name
  index lets load_document_for_text preserve existing image markers without a
  temporary image session. Default package APIs still retain all media.
- The product extractor skips orphan files and unused dimension probes before
  budgeted image decode. Compatibility extraction uses unique create_new paths,
  preventing orphan-name collisions, and shares dimensions for aliased targets.
  Legacy DOC handling is unchanged.

- `src/document/wordml.rs` replaces the docx-rs dependency. It is derived from
  the docx-rs 0.4.22 reader (MIT, see LICENSE-docx-rs), keeps only what the
  viewer shows, and has no writer or package code. It checks the XML while
  reading: cut-off or damaged parts, undeclared prefixes, unknown entities and
  nesting beyond 256 levels are errors. Missing attributes no longer panic.
  UTF-16 parts are converted to UTF-8 first. `styles.xml` was never shown and
  is no longer read.
- Links, tracked insertions and content controls show their text in place.
  `b`, `i`, `u`, `strike` and `dstrike` honour their off values. Lines of a
  table of contents are not guessed to be headings.
- Packages are read with zip 9, which merges members of the same name, so the
  package reader asks `has_duplicate_names` before it lists them.

- Interactive viewer entry points use `App::new_lazy`: image decode occurs when
  paging reaches an image, with an eight-protocol LRU and existing decoded-byte
  limits. Eviction releases retained-byte accounting; current-frame protocols
  are pinned. Transient capacity refusals retry on the next screen.
- Shared header checks admit the native original-image list without decoding
  every image upfront; selected originals still pass full decode validation.
  Paging fallback uses image eligibility rather than current cache membership.
  Existing eager `App::new` remains available for library compatibility and
  explicit admission tests; it is not the interactive product path.

- Equation extraction reuses the validated document XML and skips the equation
  scan when OMML is absent. The reader puts each equation where it stands, also
  in table cells. Matching by paragraph number could replace the text of
  another paragraph. Unknown OMML content advances by UTF-8 characters
  to preserve valid string-slice boundaries.

- Document pictures use the existing package extractor, `image 0.25` preview
  decoder and native original-image viewer.
- Resolve relationship targets relative to their source part, allowing internal
  parent segments without allowing escape from the package root. ZIP entry
  validation remains separate and strict.
- Generate image temporary names independently of untrusted relationship IDs.
- Reuse the validated package rather than extracting the entire DOCX twice.
- Preserve whole table-cell contents in redirected text instead of TUI wrapping.
- Legacy `.doc` uses a separate Toss-side `rwml` adapter; no legacy binary parser
  has been added to this vendored doxx library.
- Document-image navigation and a platform-neutral original-image callback let
  Toss reuse its native image window. The TUI retains reading state and owns the
  image session across the callback; existing decode-budget rejections apply.
- A budgeted legacy-DOC caller may store PNG/JPEG bytes in the same image session
  through `store_embedded_image`. Identifiers and source names never determine
  temporary paths; extensions are restricted, writes are create-new, and the
  document owns cleanup. Legacy parsing remains outside this vendored library.

## Adaptations and Patches for Toss (Phase A)

The 2026-10-30 terminal layout adaptation caches immutable table/heading/list
layouts as well as paragraphs, borrows cached lines during paginated redraws,
and keeps search highlights separate. LayoutCache has a 256-entry / estimated
16 MiB FIFO bound; oversized entries render uncached. Width/color changes
invalidate cached styles. Accounting includes owned text and vector capacities,
not allocator overhead or process RSS. No conversion/PDF integration changed.
Adjacent equal-style graphemes within a source run share a text span; source-run
boundaries stay distinct. Completed lines move into the result instead of being
deep-cloned. This reduces first-layout allocation and lets large table layouts
fit the bounded cache without increasing its budget.

The 2026-10-30 Toss adapter adds an optional full-document PDF host callback
in `ui.rs`. F5 is active only in document view when the host supplies it;
search typing and the existing `p` binding remain intact. The host owns
conversion and native PDF windows; doxx retains the same reading state on return.
No docxide-pdf source is vendored or patched here.

1. **Search Input Key Handling**:
   - In upstream `0.1.4`, global keybindings (`n`, `p`, `q`, `o`, `s`, `h`, `c`) intercepted keystrokes while in search mode (e.g. typing `revenue` dropped `n` as next match or typing `q` exited the viewer).
   - In this adaptation, search mode processes character input first. Typing letters never triggers global commands. Esc cancels search and returns to document view; Enter confirms query and navigates to the first match; Backspace edits query; empty search query is handled cleanly without panics.
2. **Nested Table Preservation**:
   - In upstream `0.1.4` (`src/document/parsing/table.rs`), `TableCellContent::Table` and structured data were ignored with `_ => {}`, causing inner table content to be silently lost.
   - In this adaptation, nested tables and content containers are recursively extracted and formatted into the cell, preserving all inner text and data.
3. **Tab and Line Break Distinction**:
   - In upstream `0.1.4`, `<w:tab/>` was ignored during run extraction in `loader.rs` and `table.rs`, while `<w:br/>` produced `\n` that was treated as a zero-width grapheme in `wrap_runs`, resulting in runs concatenating into words like `BREAK_ABREAK_BBREAK_C`.
   - In this adaptation, `<w:tab/>` produces `\t` and is expanded to tab stops in layout, and `<w:br/>` ends the current visual line and starts a new line.
4. **Table Cell Layout and Unicode Safety**:
   - In upstream `0.1.4`, table cells were truncated using byte-indexing (`&cell.content[..width - 1]`), causing panics on multi-byte UTF-8 boundaries (e.g. emojis `🙂`) and permanently hiding long text with `…`.
   - In this adaptation, cell widths are calculated safely using grapheme clusters, multi-line cell wrapping is supported so full text is readable, and empty cells maintain column alignment.
5. **Decoupled Library Interface & Pure State Transitions**:
   - Upstream `ui.rs` and `state.rs` were tied to binary `Cli`, persistent JSON config/history directories (`~/.config/doxx`), clipboard (`arboard`), and `tokio`.
   - In this adaptation, the viewer operates in-memory with zero disk configuration, exposes pure methods (`App::handle_key_event` and `render_element_to_text`) for deterministic headless testing, and eliminates unused heavy dependencies.

## Adaptations and Patches for Toss (Phase B)

6. **Bounded Read-Only Package Reader (`DocxPackage`)**:
   - Replaced unconstrained ZIP access with streaming decompression budget accounting (`read_bounded`), limiting entries (10,000), `document.xml` (16 MiB), metadata parts (2 MiB), single images (20 MiB), and total uncompressed size (64 MiB).
   - Enforced archive security: path traversal blocking (`..`, leading slashes, Windows drive letters), rejection of encrypted archives (`file.encrypted()`), rejection of duplicate main document parts, and safe handling of external relationships (`TargetMode="External"`: no network calls, sandboxed).
   - In-memory synthesis of `document.xml.rels` when omitted.
7. **Per-Session RAII Temporary Directory (`ImageExtractor`)**:
   - Replaced upstream shared temporary directory (`std::env::temp_dir().join("doxx_images")`) with an isolated per-session `tempfile::TempDir` with prefix `toss_docx_`.
   - Tied image session lifetime directly to the `Document`'s lifetime via `image_session: Option<Arc<ImageExtractor>>` in `Document`, ensuring automatic cleanup on drop and zero collision between concurrent document sessions.
8. **Stable Image Association Across Scrolling**:
   - Fixed upstream bug where `protocol_idx` was reset to 0 for the visible elements loop in `DocumentWidget::render`, which caused images to swap and shift indices whenever the user scrolled down past earlier images.
   - Associated `image_protocols` strictly by immutable `element_index` (`HashMap<usize, StatefulProtocol>`), guaranteeing 1-to-1 stability after scrolling down and back up.

## Reliability/search adaptation (2026-11-02)

Literal Unicode simple-case-insensitive search now enumerates all non-overlapping hits using original UTF-8 byte offsets. Repeated hits share Arc<str>; retained search text/result/query limits are reported. Paragraph rendering uses byte ranges and distinguishes the selected occurrence, with wrapped-line navigation; list and table results carry segment identity and table navigation targets the row. Table-cell highlighting remains unsupported. Tests exercise run boundaries, Chinese/emoji/case-fold expansion prefixes, repeated matches, limits and actual TestBackend navigation. No upstream XML/parser limits were relaxed.

## Help window over pictures (2026-12-26)

The help window marks its cells `AlwaysUpdate` so that a sixel or iTerm2 picture drawn behind it cannot paint over it, and closing it repaints the screen. Repaints go through `Terminal::resize`, because `Terminal::clear` asks for the cursor position and fails on a terminal that does not answer.

## WebP preview support (2026-12-26)

The `image 0.25` dependency now enables its `webp` feature, reusing `image-webp 0.2.5` already in Toss's root lockfile. Embedded WebP pictures (including the first frame of animated WebP) pass through the same `ImageBudgetTracker` dimension, pixel, decoded-byte and cumulative limits as PNG and JPEG. Because `DocxPackage` and `ImageExtractor` do not filter `word/media/` by extension, DOCX files referencing embedded WebP pictures also decode through this path as a side effect; legacy `.doc` remains restricted to PNG and JPEG.
