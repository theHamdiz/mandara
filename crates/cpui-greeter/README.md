# cpui-greeter

CPUI demo-mode slice of Mandara Login.

## What works

- A fullscreen `xdg_toplevel` via `cpui::run(Options::fullscreen(true))` — the
  greeter does not need layer shell or input masking, unlike the shell bar.
- Login form: user select, password field, session select, sign-in and power
  buttons, all immediate-mode with state owned by `GreeterApp`.
- `theme.rs` maps the real `MandaraPalette` into `cpui::Theme`.
- The accent strip is drawn through `mandara-effects`' `CpuEffects`.
- Offscreen test renders at 1366×768 and 1920×1080 with no compositor or GPU.

`cargo test --all-targets` and `cargo clippy --all-targets -- -D warnings` are
the acceptance commands.

## Not yet ported

This slice never talks to greetd, never checks a password, never starts a
session and never calls a power action. The GUI-free modules in
`mandara-greeter` (`greetd`, `auth`, `users`, `sessions`, `config`, `power`,
`install`, `manager`) can be reused once the six GPUI-typed files
(`view*`, `background`, `assets`, and the `RenderImage` uses in `users`/`media`)
are refactored to plain bitmaps. Background video and the three elaborate Looks
also need CPU interpretations.

The crate is standalone (`[workspace]` in its manifest) until merged into the
parent workspace.
