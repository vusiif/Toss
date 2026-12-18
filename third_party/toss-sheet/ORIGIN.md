# Toss internal spreadsheet viewer

Reference: xleak 0.2.6, commit f6a62fd83e4fed7b1c69e9908a868813868c0a8c,
https://github.com/bgreenwell/xleak. Original MIT copyright/permission notice is
preserved in LICENSE-MIT. Toss-owned adaptations are GPL-3.0-or-later (LICENSE).
User authorized selective reuse/independent maintenance and formal inclusion on
2026-11-03. This crate is not a standalone xleak executable and is not published.

Retained: navigation/rendering, workbook display, themes, clipboard on explicit
user action. Toss-maintained: workbook/range mapping, bounded XLSX/CSV admission,
shared ranges, cooperative search, serializers and terminal lifetime handling.
Runtime entry uses Config::default only; no config creation/load/history service.
Old CLI binaries and config-file help are omitted. No wholesale upstream updates.
Synthetic fixtures under tests/fixtures are Toss-generated; no public corpus is
copied into this crate. All tests must run from checkout without .sandbox-test
inputs. Scratch outputs only use the project .sandbox-test directory by default,
configurable via the `TOSS_SHEET_TEST_TMPDIR` environment variable for isolated sandboxes.

Interactive tables default to white text on black; `t` switches to original Excel
colors (default black on white) and back, replacing the inherited theme cycle.
Original-color viewing supports cell text colors and solid fills from XLSX styles
and themes (direct RGB/ARGB, indexed default/custom palette, theme colors, and HLS
luminance tint). Header colors follow the source header row when present. Highlighting
precedence prioritizes current search matches, followed by cursor selection, other
search matches. Whole-row and column recoloring is disabled in both modes. Unsupported styles
(conditional formatting, gradient fills, pattern fills, rich-text run colors, and
row/column default styles) fall back to the active display mode's default colors.

See [the Calamine origin record](../calamine/ORIGIN.md) for the separately maintained reader patch.
Normal routing initially admits XLSX/XLSM/CSV/TSV only. Legacy XLS/XLSB/ODS are not
advertised until equivalent parser-allocation checks and sample tests are ready.
CSV decoding supports UTF-8, UTF-16 and GB18030. The viewer does not recalculate
formulas or reproduce Office layouts and charts. Input limits do not guarantee
a fixed CPU or memory budget.
