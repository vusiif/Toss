# toss-term-image (derived from ratatui-image 12.0.0)

- Upstream: https://github.com/ratatui/ratatui-image (MIT, see [LICENSE](LICENSE))
- Published crate: `ratatui-image` 12.0.0, SHA-256
  `0be0d5b279af3c6d1b269feeaa9a8faddb36a85944c6881b0b509a103e6953d7`

Toss maintains this reduced internal copy itself and does not follow upstream
releases.

## Who uses it

- `third_party/doxx` renders embedded Word and EPUB images in the terminal
  (`src/picker.rs`, `src/ui.rs`, `src/widgets/document.rs`).
- Toss's non-Windows terminal image fallback (`src/platform/portable/image/terminal.rs`)
  uses the same `StatefulImage`, `StatefulProtocol`, and `doxx/src/picker.rs`.

## What was kept

- `Picker` (tmux and iTerm2 environment detection, `halfblocks`, `from_fontsize`,
  protocol selection, and `new_resize_protocol`).
- `cap_parser::Parser` for building the Kitty/Sixel/cell-size/DSR probe query
  and parsing terminal replies.
- `StatefulImage` and `StatefulProtocol` with `Fit` (resize
  and transparent padding) for Halfblocks, Kitty (unicode placeholders, inline
  base64, transmit-once), iTerm2 (inline PNG), and Sixel, with and without tmux
  passthrough.

## What differs

- Removed unused upstream code and dependencies: fixed-size `Image`/`Protocol`,
  `Crop`/`Scale` resize modes, `SlicedImage`, `ThreadProtocol`/`tokio`,
  `Picker::from_query_stdio`, Kitty zlib compression and POSIX shared memory,
  text sizing and OSC background queries, `serde`, `termion`, `termwiz`,
  `chafa`, `base64-simd`, `rand`, `rustix`, `windows` 0.58, and `icy_sixel`.
- Inline base64 encoding and non-zero Kitty image ID generation are implemented
  with the Rust standard library.
- Sixel quantization and encoding are newly written here without `icy_sixel` or
  `quantette`: an exact-palette fast path for images with at most 256 opaque
  colours, a 3D Wu variance-minimizing quantizer (32x32x32 bins) with
  Floyd-Steinberg error diffusion for larger palettes, and span-trimmed RLE
  band output using `P1=9;P2=1;P3=0` square pixels and transparent background.
- Pictures are shrunk with the `Triangle` filter, weighted by opacity. Upstream
  takes the nearest pixel by default, which drops thin lines.
- Geometry and allocation paths guard against zero dimensions, zero cell sizes,
  coordinate overflow, and oversized encode targets.

## Checks

```sh
RUSTUP_TOOLCHAIN=1.101.0 cargo test --manifest-path third_party/toss-term-image/Cargo.toml --locked --offline --target-dir target
```
