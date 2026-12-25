//! Keep descriptor-lifetime assertions separate from unrelated forking tests.

pub(crate) fn isolated(name: &str) {
    let home = tempfile::tempdir().unwrap();
    let runtime = home.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.env_clear().env("HOME", home.path()).env("TMPDIR", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("XDG_RUNTIME_DIR", runtime)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .args(["--exact", name, "--ignored", "--nocapture", "--test-threads=1"]);
    crate::app_themes::process::native(command, &std::sync::atomic::AtomicBool::new(false), crate::app_themes::process::TIMEOUT)
        .unwrap_or_else(|error| panic!("isolated service test {name}: {error:#}"));
}

/// Writes a program at `path` for a test to run. A child writes it: were
/// this process to hold it open for writing, a program another test starts
/// at that moment would hold a copy, and the kernel would refuse to run it
/// ("Text file busy").
pub(crate) fn program(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = std::process::Command::new("sh").args(["-c", r#"cat > "$0" && chmod 755 "$0""#]).arg(path).stdin(std::process::Stdio::piped()).spawn().unwrap();
    writer.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(writer.wait().unwrap().success());
}

/// Child programs for process-level tests, without a shell or any other
/// interpreter: a link to this test binary named `<PREFIX><mode>` runs
/// `mode` instead of the tests. The choice is made before `main` (libtest
/// would otherwise print its own lines on the child's output), from the
/// name the program was started under, so the code under test starts the
/// fixture exactly as it starts the real program.
#[cfg(target_os = "linux")]
pub(crate) mod fixture {
    use std::io::{Read as _, Write as _};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::self_update::companions::{AGENT, Companion};

    const PREFIX: &str = "mandara-test-fixture-";
    /// How long a fixture that "hangs" waits: far past every deadline tested.
    const HANG: Duration = Duration::from_secs(30);
    /// The longest handshake the shell reads.
    pub(crate) const INFO_BYTES: usize = 4096;

    /// What a fixture does.
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub(crate) enum Mode {
        /// Answers the agent's handshake for this build's version.
        Ready,
        /// … for version 0.0.1.
        Older,
        /// … with the next protocol, version 9.9.9.
        Incompatible,
        /// … as another companion.
        Stranger,
        /// Exits with status 3.
        Failing,
        /// Refuses its subcommand as an unknown one, as a release's
        /// command-line parser does (exit status 2).
        UsageError,
        /// Prints `hello`.
        Garbage,
        /// Answers the agent's handshake padded with spaces to exactly
        /// [`INFO_BYTES`].
        Filled,
        /// … then one more (non-space) byte.
        Overfilled,
        /// Never answers and never exits.
        Silent,
        /// Starts a [`Mode::Sleeper`] that keeps its output open (its pid in
        /// `pid` beside the link), answers, and exits.
        Lingering,
        /// Sleeps with its output open.
        Sleeper,
        /// Prints `mandara <version>` (a shell's `--version`), the version
        /// read from `version` beside the link.
        Version,
        /// The settings catalog: one JSON line when asked `agent-catalog`.
        Catalog,
        /// Prints `[]`.
        EmptyCatalog,
        /// Prints `[]`, closes its output, and keeps running.
        HungCatalog,
        /// A companion `worker` that reports what it received: the protocol
        /// and every command path, as one error event.
        Echo,
        /// Never reads its input and never exits.
        Deaf,
        /// Reads its input, closes its output, and keeps running.
        Mute,
        /// Reads its input and answers one `served` event.
        Answering,
    }

    const MODES: &[(&str, Mode)] = &[
        ("ready", Mode::Ready),
        ("older", Mode::Older),
        ("incompatible", Mode::Incompatible),
        ("stranger", Mode::Stranger),
        ("failing", Mode::Failing),
        ("usage-error", Mode::UsageError),
        ("garbage", Mode::Garbage),
        ("filled", Mode::Filled),
        ("overfilled", Mode::Overfilled),
        ("silent", Mode::Silent),
        ("lingering", Mode::Lingering),
        ("sleeper", Mode::Sleeper),
        ("version", Mode::Version),
        ("catalog", Mode::Catalog),
        ("empty-catalog", Mode::EmptyCatalog),
        ("hung-catalog", Mode::HungCatalog),
        ("echo", Mode::Echo),
        ("deaf", Mode::Deaf),
        ("mute", Mode::Mute),
        ("answering", Mode::Answering),
    ];

    fn name(mode: Mode) -> &'static str {
        MODES.iter().find(|(_, m)| *m == mode).map(|(n, _)| *n).unwrap_or_default()
    }

    /// A link in `dir` that starts `mode`.
    pub(crate) fn link(dir: &Path, mode: Mode) -> PathBuf {
        let path = dir.join(format!("{PREFIX}{}", name(mode)));
        if !path.exists() {
            std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &path).unwrap();
        }
        path
    }

    /// Runs before `main` in every process of this test binary; returns at
    /// once unless it was started under a fixture's name.
    #[used]
    #[unsafe(link_section = ".init_array")]
    static DISPATCH: extern "C" fn() = dispatch;

    extern "C" fn dispatch() {
        // `std::env::args` isn't filled in before `main` on every libc.
        let Ok(cmdline) = std::fs::read("/proc/self/cmdline") else { return };
        let mut args = cmdline.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned());
        let Some(argv0) = args.next().map(PathBuf::from) else { return };
        let Some(mode) = argv0.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(PREFIX)).and_then(|n| MODES.iter().find(|(m, _)| *m == n)).map(|(_, m)| *m) else { return };
        let first = args.next().unwrap_or_default();
        let code = run(mode, argv0.parent().unwrap_or(Path::new(".")), &first);
        let _ = std::io::stdout().flush();
        std::process::exit(code);
    }

    fn say(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    fn input() -> Vec<u8> {
        let mut bytes = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut bytes);
        bytes
    }

    fn close_output() {
        // SAFETY: closes this fixture's own stdout; nothing writes to it afterwards.
        unsafe { libc::close(libc::STDOUT_FILENO) };
    }

    fn run(mode: Mode, dir: &Path, first: &str) -> i32 {
        let version = crate::self_update::running_version();
        match mode {
            Mode::Ready => say(&AGENT.info_json(version)),
            Mode::Older => say(&AGENT.info_json("0.0.1")),
            Mode::Incompatible => say(&Companion { protocol: AGENT.protocol + 1, ..AGENT }.info_json("9.9.9")),
            Mode::Stranger => say(&Companion { id: "other", ..AGENT }.info_json(version)),
            Mode::Failing => return 3,
            Mode::UsageError => {
                let _ = writeln!(std::io::stderr(), "error: unrecognized subcommand '{first}'");
                return 2;
            }
            Mode::Garbage => say("hello"),
            Mode::Filled | Mode::Overfilled => {
                let mut answer = AGENT.info_json(version).into_bytes();
                answer.resize(INFO_BYTES, b' ');
                if mode == Mode::Overfilled {
                    answer.push(b'x');
                }
                let _ = std::io::stdout().write_all(&answer);
            }
            Mode::Silent | Mode::Sleeper | Mode::Deaf => std::thread::sleep(HANG),
            Mode::Lingering => {
                let Ok(child) = std::process::Command::new(link(dir, Mode::Sleeper)).spawn() else { return 4 };
                let _ = std::fs::write(dir.join("pid"), child.id().to_string());
                say(&AGENT.info_json(version));
            }
            Mode::Version => say(&format!("mandara {} (fingerprint dev)", std::fs::read_to_string(dir.join("version")).unwrap_or_default().trim())),
            Mode::Catalog => {
                if first != crate::command_agent::CATALOG_SUBCOMMAND {
                    return 9;
                }
                say(r#"[{"path":"config set /bar/height","summary":"Bar height"}]"#);
            }
            Mode::EmptyCatalog => say("[]"),
            Mode::HungCatalog => {
                say("[]");
                close_output();
                std::thread::sleep(HANG);
            }
            Mode::Echo => {
                if first != crate::command_agent::WORKER_SUBCOMMAND {
                    return 9;
                }
                let request: serde_json::Value = serde_json::from_slice(&input()).unwrap_or_default();
                let mut paths = Vec::new();
                collect_paths(&request, &mut paths);
                let message = format!("protocol:{} {}", request["protocol"], paths.iter().map(|p| format!("path:{p}")).collect::<Vec<_>>().join(" "));
                say(&serde_json::json!({ "type": "error", "message": message }).to_string());
            }
            Mode::Mute => {
                input();
                close_output();
                std::thread::sleep(HANG);
            }
            Mode::Answering => {
                input();
                say(r#"{"type":"error","message":"served"}"#);
            }
        }
        0
    }

    fn collect_paths(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, v) in map {
                    match (key.as_str(), v) {
                        ("path", serde_json::Value::String(p)) => out.push(p.clone()),
                        _ => collect_paths(v, out),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| collect_paths(v, out)),
            _ => {}
        }
    }
}
