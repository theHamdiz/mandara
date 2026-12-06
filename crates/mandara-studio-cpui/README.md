# mandara-studio-cpui

CPUI port of Mandara Studio — first vertical slice (Route 3).

## What works

- Opens a real `xdg_toplevel` window via `cpui::run` (`Options::new(...).themes(...)`).
- `theme_bridge` maps every `MandaraPalette` semantic colour role onto
  `cpui::Theme`, and supplies the light/dark pair from `default_palette`.
- A minimal Studio shell: icon rail navigation (Home / Themes / Plugins), a
  palette gallery drawn with CPUI `Ui::canvas`, and the `Preview` seam for the
  future live IPC to the running shell.
- All state is owned by the app (CPUI is immediate mode); no GPUI entities.
- Offscreen test renders a full 800×600 frame with no compositor or GPU.

`cargo test --all-targets` passes (5 tests).

## Not ported yet

Settings registry and all 33 pages, plugin store and grants, translations and
RTL, design tokens (sizes/radii still CPUI defaults), live preview commands,
and the Studio-specific tests from the current repo. Those come in later slices.

The crate is standalone (`[workspace]` in its manifest) until it is merged into
the parent workspace beside `mandara-effects`.
