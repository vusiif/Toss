# Calamine 0.40.0 — Toss adaptation

Published crate SHA256: 553a225397137420dc7aac65d854e91063d61a311e642b5ab1ab65e4219418cb.
Upstream: https://github.com/tafia/calamine, commit a1c1191b671a4373c8a4d316f17119b4be789b57.
Full published source retained; MIT notice remains LICENSE-MIT.md.

User approved formal inclusion on 2026-11-03. In 0.40.0, `toss.patch` adapts
`src/xlsx/mod.rs` to resolve worksheet paths relative to the workbook, reject
package-root escapes, and report missing worksheet package parts. Cell style
index capture and empty-cache handling use the upstream implementation.

The patch also keeps decoded CR and LF characters at the edges of shared
and inline strings, including individual rich text runs. Without
`xml:space="preserve"`, the reader still trims spaces and tabs. `XlsxCellReader`
also exposes `next_cell_with_formula_and_style_id` so `toss-sheet` collects
values, styles and formulas in a single XML pass. `Cargo.toml`
also narrows `zip` from `deflate` to `deflate-flate2-zlib-rs` to avoid pulling
in `zopfli` / `bumpalo` while keeping the same `zlib-rs` Deflate backend. On upgrades,
run the spreadsheet CLI regression with the Toss-generated fixture
`../toss-sheet/tests/fixtures/text-line-breaks.xlsx` and check both JSON and CSV.

No wholesale dependency fork updates. Review these changes on upgrades and rerun
Toss sheet unit/CLI tests plus public Excel/CSV golds. Initial public Excel evidence:
.sandbox-test/xleak-20261102/excel-public/REPORT.md (local, not a shipped prerequisite).
This is not complete OPC URI normalization or a universal allocation/CPU guarantee.
