# mandara-studio-cpui

CPUI port of Mandara Studio — first vertical slice (Route 3).

## What works

- Opens a real `xdg_toplevel` window via `cpui::run` (`Options::new(...).themes(...)`).
- `theme_bridge` maps every `MandaraPalette` semantic colour role onto
  `cpui::Theme`, and supplies the light/dark pair from `default_palette`.
- A Studio shell with rail navigation (Home / Bar / Themes / Plugins). The
  Plugins page is config-backed: built-ins default on (toggled via
  `/plugins/disabled`), third-party plugins default off (`/plugins/enabled`),
  and per-plugin capability grants are editable. It deliberately does **not**
  depend on `mandara-plugins`, because that crate links GPUI — a GPUI-free
  registry adapter is needed before the real wasm runtime can be used here.
- A real Bar page backed by `ConfigModel`: height, edge gap, corner radius,
  opacity, show-seconds and over-fullscreen are read from the real `ShellConfig`
  by JSON pointer and written back through the same serialise → edit →
  deserialise path as `mandara msg config set`. Changes reach the `Preview`
  seam for live IPC.
- A palette gallery drawn with CPUI `Ui::canvas`, using `CpuEffects.glass`
  through the backend-neutral `EffectsBackend` for the tint and specular rim.
- `tokens.rs` carries Mandara's named spacing/text scale; `theme_bridge::themes_with`
  applies the config's `typography.scale` and `bar.corner_radius` to CPUI's theme.
- `IpcPreview`: opt-in via `MANDARA_STUDIO_IPC=1`, sends the exact shell wire
  format `{"args":["config","set",...]}` to `$XDG_RUNTIME_DIR/mandara.sock`.
  Without the env var Studio uses `NoopPreview`, so it never changes a real
  session by accident. A test exercises the wire format against a scratch
  `UnixListener`.
- All state is owned by the app (CPUI is immediate mode); no GPUI entities.
- `i18n` bridges Mandara's 21 catalogs through `mandara_i18n::t`, and `bidi`
  ports the `row`/`ltr_row`/`*_start` vocabulary. In RTL (Ar/Fa/Ur) the nav is
  declared last so it lays out on the right; numbers and paths get LRI isolates.
  A language switcher on Home changes both Mandara's language and CPUI's.
- Offscreen test renders a full 800×600 frame with no compositor or GPU.

`cargo test --all-targets` passes (20 unit tests + 1 offscreen test); Clippy
with `-D warnings` is clean.

## Measurement (step 7 of the plan)

`cargo run --release --bin bench` renders N rebuild-every-frame offscreen frames
and prints one JSON line per size with mean / p50 / p95 / p99 frame time and RSS
from `/proc/self/status`. By default it sweeps the broad laptop range —
**1366×768 and 1920×1080**. Set `STUDIO_BENCH_WIDTH` / `STUDIO_BENCH_HEIGHT`
to measure one exact size instead. Page, theme and frame count are selectable:

```sh
STUDIO_BENCH_FRAMES=200 STUDIO_BENCH_PAGE=themes STUDIO_BENCH_THEME=dark \
  cargo run --release --bin bench
```

This measures CPUI frame building and rasterisation only — **not** window
presentation, compositor work or input latency. Run it on the target machines
and compare with `mandara msg diagnostics frames` / Studio → Performance for
GPUI Studio in the demo sandbox; never measure against a real session.

## Not ported yet

The remaining 32 Studio pages, the real plugin registry/wasm store, and the
Studio-specific tests from the current repo. Those come in later slices.

The crate is standalone (`[workspace]` in its manifest) until it is merged into
the parent workspace beside `mandara-effects`.
