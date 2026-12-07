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
- Live mode (`MANDARA_GREETER_LIVE=1` **and** greetd's socket) uses real users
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
  contact a system bus or run a shutdown command.
- `install.rs` is a GPUI-free install/power-rule adapter: kiosk command mapping,
  greetd config rewriting, polkit rule generation, plan/describe, and
  apply/root gating. All reads, writes and service commands go through an
  injectable `InstallBackend`; tests use an in-memory mock. `cpui_greeter::run`
  dispatches `greeter install [--compositor <id>] [--apply]` and
  `greeter power-rule [--apply] [--remove]`; without `--apply` it only prints
  the plan. No real file or service was touched during verification.
- `looks.rs` maps the six GPUI Looks to CPUI theme tokens (accent, radius,
  glass/rim opacity) and background modes to theme colours, so the greeter's
  identity survives without porting the GPUI view trees. `main` applies the
  configured preset through the read-only config adapter.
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

`cargo test -p cpui-greeter --all-targets` currently passes 58 lib tests and
1 render test; `cargo clippy -p cpui-greeter --all-targets -- -D warnings` is
clean.
`mandara-install` is only used for `plasma::data_roots`; replace that with a
small local helper later so the greeter does not pull in the installer's HTTP
stack.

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
The CLI's plan text is still English-only. The six GPUI-typed files
(`view*`, `background`, `assets`, and the `RenderImage` uses in
`users`/`media`) still need CPU equivalents. The elaborate GPUI Looks are
represented by theme tokens, not their full animations; video/still backdrop
decoding and avatar images are not ported.

The crate is a member of the parent workspace.
