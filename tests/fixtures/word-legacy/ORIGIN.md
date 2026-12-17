# Legacy Word fixtures

Copied from the crates.io `rwml` 0.1.4 release, directory
`corpus/public/benchmark/sample/` (https://github.com/HyunjoJung/rwml).
Covered by that repository's MIT license; see `LICENSE-rwml` here.

The upstream `corpus/public/ATTRIBUTION.md` identifies these as repository-owned
synthetic documents exported using LibreOffice 26.2.3.2's `MS Word 97` filter,
2026-07-15. They contain no user documents.

- `nested_tables.doc`: outer and nested cell content.
- `floating_text_bearing.doc`: body surrounding a floating text-bearing object.
- `floating_wrap_policy.doc`: body surrounding a floating object.

The tests assert body/cell text only. Passing them does not certify floating
object layout, text-box completeness, image display, or Word's pagination.
