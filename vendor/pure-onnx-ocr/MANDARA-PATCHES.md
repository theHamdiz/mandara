# Mandara patches to `pure-onnx-ocr`

Vendored from crates.io, `pure-onnx-ocr` 0.3.2
([siska-tech/pure-onnx-ocr](https://github.com/siska-tech/pure-onnx-ocr),
Apache-2.0, see `LICENSE-APACHE`), the pure-Rust PaddleOCR engine behind
Mandara's text recognition (`crates/mandara-services/src/ocr.rs`), and wired
in through the workspace's `[patch.crates-io]`. The dependency and API
changes are listed below.

## 1. No default features of `image` and `tract-onnx` (`Cargo.toml`)

Upstream depends on `image = "0.25"` with its default features. Cargo unifies
features across the build, so that turned on every codec of the `image` crate
in the whole shell, the AVIF *encoder* (`ravif`) included, although nothing in
Mandara writes AVIF and the engine itself never decodes a file: Mandara hands
it pixels in memory (`OcrEngine::run_from_image`). `image` now has
`default-features = false`. The codecs the shell decodes are chosen by the
crates that decode them (`image` in the workspace manifest, GPUI's patch 3).
This removes `ravif`, `avif-serialize`, `imgref` and `loop9` from the build.

`tract-onnx`'s default is `transformers`, the attention operators of language
models. The text detector and reader are convolutional and use none.

The engine's own `run_from_path` / `run_from_bytes` decode with whichever
codecs the build has, which in Mandara are PNG, JPEG, WebP, GIF, BMP and ICO.

## 2. No `time` dependency (`Cargo.toml`)

Upstream lists `time = "0.3.44"`, but no source file uses the crate: the
engine's clock is `std::time::Instant` (`web_time::Instant` in browsers, see
`src/time.rs`). Dropping it takes `time`, `time-core`, `deranged`,
`powerfmt` and `num-conv` out of the build; nothing else in Mandara links
them.

## 3. The two geometry operations instead of `imageproc` (`src/geometry.rs`, `src/crop.rs`, `src/postprocessing.rs`)

The engine used two functions of `imageproc`: contour tracing and the bicubic
perspective warp. The crate brought `nalgebra`, `simba`, `rand_distr` and
their helpers with it. `src/geometry.rs` holds just those two (its header
carries imageproc's MIT notice, in full in `LICENSE-MIT-imageproc`).

- Contours are the same, point for point, on 135,759 contours traced from
  noise and overlapping blobs.
- The projection solves its eight equations in `f64` with pivoting.
  `imageproc` solved them in `f32` and lost precision on some rotated text
  boxes: over 1,500 random boxes its corners were up to 3 px off, and here
  they land exactly. Boxes it solved well give the same pixels.

`crates/mandara-services/tests/ocr_geometry.rs` checks interior pixels, the
black padding outside the image, vertical-line orientation and detection
contours without loading inference models. The tract dependencies stay on the
same patch version as Mandara's depth engine.

## Packaging changes

Vendored: `src/` (without `src/bin/`, the `ocr_smoke` binary), `Cargo.toml`
and `LICENSE-APACHE` (the Apache-2.0 text, as in `vendor/gpui`). Not vendored:
the smoke binary, examples, integration tests, docs and scripts. The manifest
keeps upstream's package fields, library target, features and dependency
versions; it drops the binary, example and test targets and the
dev-dependencies, sets `publish = false` and declares its own empty
`[workspace]` so it stays outside Mandara's.

To move to a new upstream release, copy its `src/` (minus `src/bin/`), carry
the dependency versions over into this `Cargo.toml` and keep these patches:
patch 1 (no default features of `image` and `tract-onnx`), patch 2 (no `time`:
upstream's manifest still lists it, so leave it out again unless the new
sources really use it) and patch 3 (`src/geometry.rs` in place of
`imageproc`).
