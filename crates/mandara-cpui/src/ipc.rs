//! Minimal compatible shell IPC for CPU-rendered transient surfaces.
//!
//! The socket and wire envelope deliberately match `mandara-app`: one
//! newline-terminated JSON request (`{"args":[...]}`) or one plain command per
//! connection, followed by a JSON response. This lets the eventual service
//! bridge use the same `$XDG_RUNTIME_DIR/mandara.sock` endpoint without giving
//! the immediate-mode UI a second control protocol.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A request line is deliberately small: CPUI currently accepts only shell
/// controls and never config blobs or plugin payloads.
const MAX_REQUEST_BYTES: usize = 4 * 1024;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);

/// A UI-loop action received from the local IPC socket.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Present (or refresh) the current output-volume OSD.
    ShowVolume { percent: u8, muted: bool },
    /// Present (or refresh) the hardware-brightness OSD.
    ShowBrightness { percent: u8 },
}

#[derive(Debug, Deserialize)]
struct WireRequest {
    args: Vec<String>,
}

#[derive(Debug, Serialize)]
struct WireResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl WireResponse {
    fn ok(data: Value) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(error.into()),
        }
    }
}

/// Binds the shell IPC socket and forwards validated UI actions to its owner.
/// Dropping this value unlinks only the socket it created.
pub struct Server {
    receiver: Receiver<Command>,
    path: PathBuf,
}

impl Server {
    /// Binds a user-only socket, refusing to replace an answering shell.
    pub fn bind(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                bail!(
                    "another Mandara shell is already running ({})",
                    path.display()
                );
            }
            std::fs::remove_file(&path)
                .with_context(|| format!("removing stale IPC socket {}", path.display()))?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating IPC directory {}", parent.display()))?;
        }
        let listener = UnixListener::bind(&path)
            .with_context(|| format!("binding CPUI IPC socket {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting CPUI IPC socket {}", path.display()))?;
        let (sender, receiver) = mpsc::sync_channel(32);
        std::thread::Builder::new()
            .name("mandara-cpui-ipc".into())
            .spawn(move || accept_loop(listener, sender))
            .context("starting CPUI IPC listener")?;
        Ok(Self { receiver, path })
    }

    /// Returns every command already accepted without stalling a frame.
    pub fn drain(&self) -> impl Iterator<Item = Command> + '_ {
        self.receiver.try_iter()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // The path is private to this Server: bind either created it, or
        // failed before this object existed. Ignore a concurrent cleanup when
        // the compositor/session is already tearing down.
        let _ = std::fs::remove_file(&self.path);
    }
}

fn accept_loop(listener: UnixListener, sender: mpsc::SyncSender<Command>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let sender = sender.clone();
        let _ = std::thread::Builder::new()
            .name("mandara-cpui-ipc-client".into())
            .spawn(move || handle_client(stream, sender));
    }
}

fn handle_client(mut stream: UnixStream, sender: mpsc::SyncSender<Command>) {
    let response = match read_request(&stream).and_then(parse_request) {
        Ok(None) => WireResponse::ok(json!("alive")),
        Ok(Some(command)) => match sender.try_send(command) {
            Ok(()) => WireResponse::ok(json!("shown")),
            Err(_) => WireResponse::err("the CPUI shell is too busy to take another request"),
        },
        Err(error) => WireResponse::err(error.to_string()),
    };
    let _ = stream.set_write_timeout(Some(CLIENT_TIMEOUT));
    if let Ok(mut bytes) = serde_json::to_vec(&response) {
        bytes.push(b'\n');
        let _ = stream.write_all(&bytes);
    }
}

fn read_request(stream: &UnixStream) -> Result<Vec<String>> {
    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    let mut reader = BufReader::with_capacity(256, stream);
    let mut line = Vec::new();
    loop {
        let chunk = reader.fill_buf().context("reading IPC request")?;
        if chunk.is_empty() {
            break;
        }
        let (take, complete) = match chunk.iter().position(|byte| *byte == b'\n') {
            Some(newline) => (newline, true),
            None => (chunk.len(), false),
        };
        if line.len() + take > MAX_REQUEST_BYTES {
            bail!("IPC request is larger than {MAX_REQUEST_BYTES} bytes");
        }
        line.extend_from_slice(&chunk[..take]);
        reader.consume(take + usize::from(complete));
        if complete {
            break;
        }
    }
    let line = std::str::from_utf8(&line).context("IPC request is not UTF-8")?;
    parse_words(line)
}

fn parse_words(line: &str) -> Result<Vec<String>> {
    let line = line.trim();
    if line.starts_with('{') {
        return Ok(serde_json::from_str::<WireRequest>(line)
            .context("invalid JSON IPC request")?
            .args);
    }
    let words: Vec<String> = line.split_whitespace().map(String::from).collect();
    if words.is_empty() {
        bail!("empty IPC request");
    }
    Ok(words)
}

fn parse_request(args: Vec<String>) -> Result<Option<Command>> {
    match args.as_slice() {
        [command] if command == "ping" || command == "watchdog" => Ok(None),
        [osd, kind, value] | [osd, kind, value, _] if osd == "osd" && kind == "volume" => {
            let percent = value
                .parse::<f32>()
                .map_err(|_| anyhow::anyhow!("osd volume expects a number from 0 through 150"))?;
            if !(0.0..=150.0).contains(&percent) {
                bail!("osd volume must be from 0 through 150");
            }
            let muted = args.get(3).is_some_and(|option| option == "muted");
            if args.len() > 3 && !muted {
                bail!("usage: osd volume <0..150> [muted]");
            }
            Ok(Some(Command::ShowVolume {
                percent: percent.round() as u8,
                muted,
            }))
        }
        [osd, kind, value] if osd == "osd" && kind == "brightness" => {
            let percent = value.parse::<f32>().map_err(|_| {
                anyhow::anyhow!("osd brightness expects a number from 0 through 100")
            })?;
            if !(0.0..=100.0).contains(&percent) {
                bail!("osd brightness must be from 0 through 100");
            }
            Ok(Some(Command::ShowBrightness {
                percent: percent.round() as u8,
            }))
        }
        _ => bail!("usage: ping | osd volume <0..150> [muted] | osd brightness <0..100>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn socket_path() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "mandara-cpui-ipc-{}-{unique}.sock",
            std::process::id()
        ))
    }

    #[test]
    fn accepts_plain_and_json_osd_commands() {
        assert_eq!(
            parse_request(parse_words("osd volume 42 muted").unwrap()).unwrap(),
            Some(Command::ShowVolume {
                percent: 42,
                muted: true
            })
        );
        assert_eq!(
            parse_request(parse_words(r#"{"args":["osd","volume","150"]}"#).unwrap()).unwrap(),
            Some(Command::ShowVolume {
                percent: 150,
                muted: false
            })
        );
        assert_eq!(
            parse_request(parse_words("osd brightness 55").unwrap()).unwrap(),
            Some(Command::ShowBrightness { percent: 55 })
        );
    }

    #[test]
    fn rejects_out_of_range_volume_commands() {
        assert!(parse_request(parse_words("osd volume 151").unwrap()).is_err());
        assert!(parse_request(parse_words("osd volume 42 nonsense").unwrap()).is_err());
        assert!(parse_request(parse_words("osd volume 42 muted extra").unwrap()).is_err());
        assert!(parse_request(parse_words("osd brightness 101").unwrap()).is_err());
    }

    #[test]
    fn socket_is_user_only_and_forwards_a_command() {
        let path = socket_path();
        let server = Server::bind(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(b"osd volume 42\n").unwrap();
        let mut reply = String::new();
        BufReader::new(client).read_line(&mut reply).unwrap();
        assert!(reply.contains("\"ok\":true"));
        assert_eq!(
            server
                .receiver
                .recv_timeout(Duration::from_secs(1))
                .unwrap(),
            Command::ShowVolume {
                percent: 42,
                muted: false
            }
        );
        drop(server);
        assert!(!path.exists());
    }
}
