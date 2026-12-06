# mandara-effects

Backend-neutral glass, rim and flare primitives for Mandara Shell on CPUI.

## Status: skeleton

CPUI is the only UI stack. The iGPU is used for effects in three tiers, chosen
per effect and surface (never per frame):

| Tier | Owner | Draws |
|---|---|---|
| Always | `CpuEffects` | glass/rim/flare with CPUI `Painter`; ports the SDF maths from `material.rs`, `frame.rs`, `shape.rs` |
| Optional | `WgpuEffects` (feature `gpu`) | stateless shaders: glass tint/gradients, the 1 px specular rim, SDF shadows, ripple/tide/tear/glitch wallpaper transitions |
| Optional, narrow | `GpuiEffects` | only GPUI element primitives: rounded content masks that clip child covers/art, and Mandara's per-pixel `TransitionSprite` effects. No text, no widgets, no input region |

`FxMode` reads `MANDARA_FX=cpu|wgpu|gpui|auto` (default `auto`) and resolves
down the chain when a tier is unavailable. `GpuiEffects` reports unavailable
until its island surface exists; the wgpu device probe is also a placeholder
and must reject software Vulkan. Neither can force a GPU path on a GPU-less
machine.

Implemented and verified:

- `EffectsBackend` with one call site per effect — no second UI tree.
- `CpuiPaint` adapter from `&mut cpui::Painter` (as passed to `Ui::canvas`),
  a `Recording` target used by unit tests and later as the wgpu command
  hand-off format.
- An offscreen integration test: a real `cpui::App` draws a glass card, two
  `Context::frame` calls run, and the snapshot is checked for the exact tint
  pixels — proving the effect reaches CPUI output rather than only a recording.
- `cargo test --all-features` (7 tests) and
  `cargo clippy --all-features --all-targets -- -D warnings` pass.

Not implemented yet:

- the wgpu device and shader command encoder;
- the GPUI island surface and its content-mask / `TransitionSprite` draws;
- real SDF glass and gradients (CPUI 0.1 lacks them);
- workspace integration, `MANDARA_FX` config/Studio wiring, and the no-Vulkan
  CI job.

Springs are deliberately absent: the solver is analytic maths and CPUI's
`Waker` replaces GPUI's animation-frame driver.

The crate is standalone (`[workspace]` in its manifest) so it can be built
without touching the in-flight CPUI spike in the main working tree. Merge it
into the parent workspace when the port's Phase 3 begins.
