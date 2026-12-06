//! Live settings preview to the running shell.
//!
//! The GPUI Studio mirrored every edit over the shell's Unix socket. This
//! module keeps that seam: a request is one newline-terminated JSON line
//! `{"args":["config","set","/bar/height","42"]}` to
//! `$XDG_RUNTIME_DIR/mandara.sock`, answered by `{"ok":true,...}`.
//!
//! [`IpcPreview`] is opt-in (`MANDARA_STUDIO_IPC=1`) so opening Studio in an
//! arbitrary session never changes that session's config.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

/// Sends one setting change to the running shell.
pub trait Preview {
    fn setting(&mut self, pointer: &str, value: &str) -> Result<(), String>;
}

/// Used unless `MANDARA_STUDIO_IPC` is set: no shell is needed to open Studio.
#[derive(Default)]
pub struct NoopPreview;

impl Preview for NoopPreview {
    fn setting(&mut self, _pointer: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Sends `config set` over the shell's IPC socket.
pub struct IpcPreview {
    socket: PathBuf,
}

impl IpcPreview {
    pub fn new() -> Self {
        Self { socket: mandara_config::paths::ipc_socket() }
    }

    pub fn with_socket(socket: PathBuf) -> Self {
        Self { socket }
    }

    fn send(&self, args: &[&str]) -> Result<(), String> {
        let mut stream = UnixStream::connect(&self.socket)
            .map_err(|error| format!("is the shell running? {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|error| error.to_string())?;
        let request = serde_json::json!({ "args": args }).to_string();
        stream
            .write_all(request.as_bytes())
            .and_then(|()| stream.write_all(b"\n"))
            .map_err(|error| error.to_string())?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).map_err(|error| error.to_string())?;
        let reply: Value = serde_json::from_slice(answer.trim_ascii()).map_err(|error| error.to_string())?;
        if reply.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            Ok(())
        } else {
            Err(reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("the shell refused the setting")
                .to_string())
        }
    }
}

impl Default for IpcPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl Preview for IpcPreview {
    fn setting(&mut self, pointer: &str, value: &str) -> Result<(), String> {
        // `serde_json::Value::to_string` already emits JSON, which is what the
        // shell's `config set` command expects (bare words become strings).
        self.send(&["config", "set", pointer, value])
    }
}

/// The preview chosen at startup. IPC is explicit, never the default.
pub enum PreviewBackend {
    Noop(NoopPreview),
    Ipc(IpcPreview),
}

impl Default for PreviewBackend {
    fn default() -> Self {
        if std::env::var_os("MANDARA_STUDIO_IPC").is_some() {
            Self::Ipc(IpcPreview::new())
        } else {
            Self::Noop(NoopPreview)
        }
    }
}

impl Preview for PreviewBackend {
    fn setting(&mut self, pointer: &str, value: &str) -> Result<(), String> {
        match self {
            Self::Noop(preview) => preview.setting(pointer, value),
            Self::Ipc(preview) => preview.setting(pointer, value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::thread;

    #[test]
    fn noop_preview_needs_no_running_shell() {
        let mut preview = NoopPreview;
        assert!(preview.setting("/bar/height", "30").is_ok());
    }

    #[test]
    fn ipc_preview_sends_the_config_set_wire_format() {
        let dir = tempfile::tempdir().expect("scratch dir");
        let socket = dir.path().join("mandara-test.sock");
        let listener = UnixListener::bind(&socket).expect("test socket");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("client connected");
            let mut line = String::new();
            BufReader::new(&mut stream).read_line(&mut line).expect("request line");
            stream.write_all(b"{\"ok\":true,\"data\":null}\n").expect("reply");
            line
        });

        let mut preview = IpcPreview::with_socket(socket);
        assert!(preview.setting("/bar/height", "42").is_ok());

        let line = server.join().expect("server thread");
        let request: Value = serde_json::from_str(line.trim()).expect("JSON request");
        assert_eq!(request["args"], serde_json::json!(["config", "set", "/bar/height", "42"]));
    }
}
