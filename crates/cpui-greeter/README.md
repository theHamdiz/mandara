# cpui-greeter

CPUI login screen for Mandara Login.

## What works

- A fullscreen `xdg_toplevel` via `cpui::run(Options::fullscreen(true))` — the
  greeter does not need layer shell or input masking, unlike the shell bar.
- Login form: user select, password field, session select, sign-in and power
  buttons, all immediate-mode with state owned by `GreeterApp`.
- `theme.rs` maps the real `MandaraPalette` into `cpui::Theme`.
- The centered card uses CPUI's native theme surface and border controls.
- Offscreen test renders at 1366×768 and 1920×1080 with no compositor or GPU.
- Live mode (greetd's socket, or `MANDARA_GREETER_LIVE=1` for a standalone
  run; greetd's socket always wins over the demo) uses real users
  from `/etc/passwd`, real desktop sessions, and `GreetdSocket`; demo stays the
  default. Both transports implement one `Transport` behind
  `Conversation<GreeterTransport>`.
- The GPUI-free `greetd` protocol module is copied from `mandara-greeter`:
  length-prefixed JSON framing, `Request`/`Response`, the PAM `Conversation`
  driver, password wiping, a fake daemon and its protocol tests. Demo mode
  runs the conversation against `DemoGreetd`; no real socket is touched.
- `config.rs` is a read-only GPUI-free adapter preserving the GPUI greeter's
  TOML keys and defaults (including normalization). `ConfigSource` has a file
  implementation and an in-memory one; tests use temporary files only. No
  `apply_config`, install or root path is included.
- `power.rs` mirrors the GPUI greeter's actions: `Suspend`/`Reboot`/`PowerOff`
  map to the login manager's methods with `interactive = true`, run on a helper
  thread, refuse in demo mode, and prepare the VT for reboot/power-off. Linux
  uses logind; FreeBSD selects ConsoleKit2, retries one unanswered call, and
  falls back to the fixed `shutdown`/`acpiconf` argv only when no manager is
  there. A refusal is never retried or fallen back. All of this is behind
  injectable `PowerBackend` implementations; tests use recorders and never
  contact a system bus or run a shutdown command. The polkit rule installer
  (`mandara greeter power-rule`) is part of the install adapter, not included.
- `Conversation::start()` sends `start_session` with the session argv wrapped
  by `cpui-greeter greeter handoff --`, and blanks the console only on success;
  every failure, including a transport I/O error, cancels the session. The
  helper's argv parser recognises `greeter handoff`, strips only the delimiter
  immediately after `handoff` and keeps later session arguments intact. The
  helper (`handoff::run`) prepares the VT, silences stdio and `exec`s the
  session. `vt` is a GPUI-free copy of `mandara-services::vt`: a failed
  `KDSETMODE` is not reported as success and does not blank the console. All
  VT calls go through injectable `Console` / `Vt` traits, so tests use
  recorders and never open a console VT or exec a session.

`cargo test -p cpui-greeter --all-targets` currently passes 146 library unit
tests, 2 binary tests and 4 offscreen render tests; `cargo clippy -p
cpui-greeter --all-targets -- -D warnings` is clean.

`cargo test -p cpui-greeter --all-targets` and
`cargo clippy -p cpui-greeter --all-targets -- -D warnings` are the acceptance
commands.

## Not yet ported

Demo mode never talks to a real greetd, checks no real password, starts no
session and calls no power action. Live mode can authenticate and start a
session, but the real VT/exec path has only been validated with mocks here:
this environment has no console VT, greetd socket or system bus, and is not
FreeBSD, so no privileged VT operation, real D-Bus call, power action or real
session was performed; the ConsoleKit2 retry/fallback path is mock-tested only.
The install module still needs a GPUI-free adapter, as do the six GPUI-typed files (`view*`,
`background`, `assets`, and the `RenderImage` uses in `users`/`media`).
Background video still needs a CPU interpretation. The Looks have CPUI
interpretations (card styles plus static overlays) that render distinctly from
each other, but they are not pixel-identical to GPUI's animated decorations.

The crate is a member of the parent workspace.
