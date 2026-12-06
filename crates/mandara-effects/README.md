# mandara-effects

Backend-neutral glass, rim and flare primitives for Mandara Shell on CPUI.

## Status: skeleton

Implemented:

- `EffectsBackend` with one call site per effect, so there is no second render
  tree and GPUI is never involved.
- `CpuEffects`: always available, emits CPUI `Painter` primitives. The rim is
  currently four lines with a brighter top/left; the GPU path will replace it
  with an SDF quad.
- `GpuEffects` behind the `gpu` feature: capability probe, real fallback
  selection, and a placeholder device. It emits the CPU primitive stream until
  the wgpu command encoder lands. Software Vulkan must never be accepted.
- `FxMode` for `MANDARA_FX=cpu|auto|gpu` (default `auto`), nested under
  `MANDARA_GPU`. An unavailable GPU never forces GPU mode.
- `CpuiPaint` adapter from `cpui::Painter` and a `Recording` paint target used
  by the tests (and later as the wgpu command hand-off format).
- Six unit tests covering conversion, effect output, corner selection and
  backend resolution. `cargo test --all-features` and
  `cargo clippy --all-features --all-targets -- -D warnings` pass.

Not implemented yet:

- wgpu device selection and shader command encoding;
- real SDF glass/flares and gradients (CPUI 0.1 lacks them);
- workspace integration, `MANDARA_FX` wiring into config/Studio, and the
  no-Vulkan CI job.

Springs are deliberately not part of this crate: the solver is analytic maths
and CPUI's `Waker` replaces GPUI's animation-frame driver.

The crate is standalone (`[workspace]` in its manifest) so it can be built
without touching the in-flight CPUI spike in the main working tree. Merge it
into the parent workspace when the port's Phase 3 begins.
