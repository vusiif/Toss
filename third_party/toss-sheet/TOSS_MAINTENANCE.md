# Maintained spreadsheet library

Origin/license/upgrade contract: ORIGIN.md, LICENSE and LICENSE-MIT. Runtime uses
Config::default, with no external config/history creation. This crate is maintained
independently; do not merge upstream xleak wholesale. Calamine fixes are documented
in [the Calamine origin record](../calamine/ORIGIN.md) and [patch](../calamine/toss.patch).

Supported entry formats: XLSX/XLSM/CSV/TSV. Values/formulas/calendars, CSV blank
records and serializers, bounded admission, cooperative search, cell color rendering
and terminal guard are covered by the local unit fixture suite with regression tests.
Default TUI startup does not prepare the color catalog or cell-style map. The first
original-color toggle performs a bounded style-only pass over the immutable current
sheet, without rebuilding data/formula ranges; later toggles reuse styles. Sheet
switches after original-color activation retain the normal style-aware loading path.
Regression checks cover no startup catalog, preserved data/cursor/search/widths,
and uncached-formula borders after deferred preparation. Performance scope and
first-toggle tradeoff: .sandbox-test/spreadsheet-performance-20261108/REPORT.md.
Viewer chrome remains white-on-black in both modes. A uniform display grid uses
reserved row/column spacing. XLSX explicit top/right/bottom/left borders are resolved
through borderId/applyBorder/xfId and existing RGB/theme/indexed resolution, then
drawn separately from gray grid lines only in original-color mode. Black/white mode ignores source border styles and draws uniform thin gray guides. Per-cell storage uses shared style indices,
not copied four-edge structures. Border kinds use terminal approximations; merged,
diagonal and complex junction geometry are not supported. Regression
coverage includes border/title contrast, grid intersections, small viewport scrolling
and terminal sizes down to 1x1.
Cells default to black/white; `t` toggles original Excel colors, replacing the
inherited theme-cycle action. Test actual key events, default rendering, exact
source colors, sheet-switch persistence, search input and highlight precedence.
Test scratch directory can be overridden via `TOSS_SHEET_TEST_TMPDIR` in sandboxed or
read-only filesystems. Run:

```
cargo test --manifest-path third_party/toss-sheet/Cargo.toml --locked --lib
cargo clippy --manifest-path third_party/toss-sheet/Cargo.toml --locked --all-targets -- -D warnings
cargo test --locked --all-features
```

Prioritize common small-file startup and first visible content. Distinguish parser
time from process/terminal startup. Large-file checks remain necessary for resource
limits/correctness. XML/ZIP/display budgets are not complete internal parser RSS/CPU
sandboxing; XLS/XLSB/ODS guards are pending. Strict malformed-
quote behavior is a separate product decision; variable field counts are supported.

General numeric display preserves parsed precision without automatic grouping or forced two-decimal rounding. Numeric raw serialization remains unchanged. Regression includes a real numeric-precision.xlsx read/render/search/JSON path.

Interactive numeric formatting: number_format.rs supports a conservative common subset, independently of color mode. It reads bounded styles metadata (2MiB/depth64), collects numeric style indices in the existing value pass, and uses run compression with unordered/duplicate fallback. No numeric style map when all formats are General/unsupported. Display/search/header/detail use formatting; raw clipboard/CSV/JSON retain numeric values. Date/duration normalization unchanged. Tests cover inheritance/General override, cached and absent formulas, unsupported formats, displayed search, sheet switching and raw JSON. No universal Excel-format conformance claim. Evidence: .sandbox-test/spreadsheet-number-formats-20261108/REPORT.md.

Product interactive defaults: src/handlers/spreadsheet.rs selects no-header data mode for TTY Auto output, unless --header was explicitly supplied. Library Workbook defaults and redirected export conventions stay unchanged. Tests cover first-row selection/search/colors and source coordinates; header options reject duplicates/conflicts. Stage evidence .sandbox-test/spreadsheet-first-row-20261108/CHECKS.json.

CSV encoding: strict streaming UTF16LE/BE and GB18030 share csv_input parsing; auto prefers BOM/UTF8, successful strict GB fallback announces inference. Explicit --encoding chooses known encodings and must agree with BOM. NUL text/UTF32/malformed byte streams rejected, no replacement. Raw and decoded UTF-8 limits are 64 MiB. Direct encoding_rs 0.8.35 matches root runtime lock; independent library lock aligned. Evidence .sandbox-test/spreadsheet-csv-encoding-20261108/REPORT.md. No source rewriting or data-type inference.

Dates and durations: `format_datetime` in `src/workbook.rs` does its own calendar arithmetic. It replaced chrono (unmaintained, RUSTSEC-2026-0543) on 2026-12-26 and agreed with it on 56 million serial values, including negative ones and both epochs. Calamine is built without its `chrono` feature.
