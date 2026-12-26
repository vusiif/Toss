# rwml 0.1.5: reduced copy

- Upstream: https://github.com/HyunjoJung/rwml (MIT, see [LICENSE](LICENSE))
- Published crate: `rwml` 0.1.5, SHA-256
  `620ee710f5ba70a6d7a8930961b11ca1623ceac0876ec7f910626fc6ba109aeb`
- Also taken from 0.1.6 (SHA-256
  `8522f8d552b8da42c48fb3632e7ccba259c375f0bcb0078ccb48e4fece33c82c`):
  the legacy checkbox fix described below

Toss maintains this copy itself and does not follow upstream releases.

## Who uses it

- Toss reads binary `.doc` files with `Document::open`, `model` and `text`.
- WorDF also calls `try_write_docx` to turn that model into a DOCX before
  converting it to PDF. The `[patch.crates-io]` entry in the root `Cargo.toml`
  gives WorDF this copy too. Keep the version at 0.1.5 and keep the `docx` and
  `render` feature names, which WorDF's manifest asks for. `render` does
  nothing here.

## What was kept

The `.doc` reader and the DOCX writer, with their tests. The DOCX reader and
editor, Markdown and HTML export, feature reports, comment and field listing,
PDF renderer and WebAssembly bindings are removed, along with the layout hints
that only the renderer read. `Document::open` returns `Error::NotOle2` for
DOCX input. The writer is always built, so there is one configuration.

Writer tests that read their output back with the removed DOCX reader now
check the package parts instead.

## Changes after the reduction

- `FORMCHECKBOX` fields show their stored state as ☒ or ☐ in the document
  model, instead of disappearing. A field whose state cannot be read keeps its
  cached text. `Document::text` still returns the field name.

## Checks

```sh
cargo test --manifest-path third_party/rwml/Cargo.toml --locked --target-dir target
```

After a change that should not alter output, compare the text and the PDF of a
set of real `.doc` files before and after.

## Changes on 2026-12-26

- `cfb` 0.10 became 0.17, the version the rest of Toss uses. It opens some
  damaged files that 0.10 refused. A stream that is itself cut short is still an
  error; a test in `src/ole.rs` checks this.
- Upstream 0.1.7 limits how deeply field formulas may nest, because crafted files
  could crash its field evaluation and PDF renderer. That is not ported: the
  renderer is not in this copy, and only tests supply the writer hints that lead
  to formula evaluation. Port the limits before making either reachable.
