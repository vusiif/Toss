# Calamine 0.39.0 — Toss adaptation

Published crate SHA256: 9398389a38765d5f346e2c6fff6515d2b222b3d1578c1177bc2222e9e5f17710.
Upstream: https://github.com/tafia/calamine, commit 9a0d474ac443a50124a7690ed3c886014fbb61fe.
Full published source retained; MIT notice remains LICENSE-MIT.md.

User approved formal inclusion on 2026-11-03. In 0.39.0, `toss.patch` adapts
`src/xlsx/mod.rs` to resolve worksheet paths relative to the workbook, reject
package-root escapes, and report missing worksheet package parts. Cell style
index capture and empty-cache handling use the upstream implementation.

The patch also keeps decoded CR and LF characters at the edges of shared
and inline strings, including individual rich text runs. Without
`xml:space="preserve"`, the reader still trims spaces and tabs. On upgrades,
run the spreadsheet CLI regression with the Toss-generated fixture
`../toss-sheet/tests/fixtures/text-line-breaks.xlsx` and check both JSON and CSV.

No wholesale dependency fork updates. Review these changes on upgrades and rerun
Toss sheet unit/CLI tests plus public Excel/CSV golds. Initial public Excel evidence:
.sandbox-test/xleak-20261102/excel-public/REPORT.md (local, not a shipped prerequisite).
This is not complete OPC URI normalization or a universal allocation/CPU guarantee.
