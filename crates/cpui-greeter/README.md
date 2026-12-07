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
  map to logind's manager methods with `interactive = true`, run on a helper
  thread, refuse in demo mode, and prepare the VT for reboot/power-off. The
  backend is injectable via `PowerBackend`; tests use a recorder and never
  contact a system bus or run a shutdown command. FreeBSD's ConsoleKit2
  fallbacks are **not** implemented.
- `Conversation::start()` sends `start_session` with the session argv wrapped
  by `cpui-greeter greeter handoff --`, and blanks the console only on success;
  failures cancel the session. The helper (`handoff::run`) prepares the VT,
  silences stdio and `exec`s the session. `vt` is a GPUI-free copy of
  `mandara-services::vt`. All VT calls go through an injectable `Console`, so
  tests use a recorder and never open `/dev/tty` or exec a session.

`cargo test -p cpui-greeter --all-targets` currently passes 38 unit tests +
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
this environment has no console VT or greetd socket, so no privileged VT
operation, real power action or real session was performed. The install
module still needs a GPUI-free adapter, as do the six GPUI-typed files (`view*`,
`background`, `assets`, and the `RenderImage` uses in `users`/`media`).
Background video and the three elaborate Looks also need CPU interpretations.

The crate is a member of the parent workspace.
