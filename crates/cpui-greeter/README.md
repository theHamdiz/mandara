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
- The GPUI-free `greetd` protocol module is copied from `mandara-greeter`:
  length-prefixed JSON framing, `Request`/`Response`, the PAM `Conversation`
  driver, password wiping, a fake daemon and its 11 protocol tests. Demo mode
  runs the conversation against `DemoGreetd`; no real socket is touched.

`cargo test --all-targets` currently passes 13 unit tests + 1 render test.

`cargo test --all-targets` and `cargo clippy --all-targets -- -D warnings` are
the acceptance commands.

## Not yet ported

Demo mode never talks to a real greetd, never checks a real password, never
starts a session and never calls a power action. The real daemon is wired by
using `GreetdSocket::from_env()` instead of `DemoGreetd` — missing users,
sessions, config, power and session-handoff modules still need GPUI-free
adapters, as do the six GPUI-typed files (`view*`, `background`, `assets`, and
the `RenderImage` uses in `users`/`media`). Background video and the three
elaborate Looks also need CPU interpretations.

The crate is standalone (`[workspace]` in its manifest) until merged into the
parent workspace.
