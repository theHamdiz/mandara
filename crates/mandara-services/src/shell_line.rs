//! A shell command that is waited for, and what it printed.

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};

/// The most of a command's output that is kept.
const OUTPUT_MAX: u64 = 256 * 1024;
const POLL: Duration = Duration::from_millis(15);
/// How long output may still arrive once the command itself has ended (what
/// it left running can hold the pipe open for good).
const DRAIN: Duration = Duration::from_millis(250);

/// Runs `line` with `sh`, in a process group of its own, and returns what it
/// printed without the last line break. Blocks for at most `limit`.
pub fn output(line: &str, limit: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt as _;
    let mut child = Command::new("sh").arg("-c").arg(line).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn().map_err(|e| e.to_string())?;
    let (said, complained) = (collect(child.stdout.take()), collect(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                crate::hooks::kill_group(child.id(), libc::SIGKILL);
                let _ = child.wait();
                return Err(t("It took too long and was stopped").into());
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => return Err(e.to_string()),
        }
    };
    let text = |from: std::sync::mpsc::Receiver<Vec<u8>>| from.recv_timeout(DRAIN).map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\n', '\r']).to_string()).unwrap_or_default();
    if status.success() {
        return Ok(text(said));
    }
    let why = text(complained);
    match why.lines().last().filter(|l| !l.trim().is_empty()) {
        Some(last) => Err(last.to_string()),
        None => Err(tf("It ended with code {code}", &[("code", &status.code().unwrap_or(-1))])),
    }
}

fn collect(pipe: Option<impl std::io::Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (send, receive) = std::sync::mpsc::channel();
    if let Some(pipe) = pipe {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let _ = pipe.take(OUTPUT_MAX).read_to_end(&mut kept);
            let _ = send.send(kept);
        });
    }
    receive
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(20);

    #[test]
    fn what_a_command_prints_or_why_it_failed() {
        assert_eq!(output("printf 'one\\ntwo\\n'", LIMIT).as_deref(), Ok("one\ntwo"));
        assert_eq!(output("echo no >&2; exit 3", LIMIT), Err("no".into()));
        assert!(output("exit 3", LIMIT).unwrap_err().contains('3'));
    }

    #[test]
    fn it_ends_at_its_limit_and_with_all_it_started() {
        let from = Instant::now();
        assert!(output("sleep 30", Duration::from_millis(120)).is_err());
        assert!(from.elapsed() < Duration::from_secs(10));
        // A program left running doesn't keep the answer.
        assert!(output("sleep 2 & echo started", LIMIT).is_ok() && from.elapsed() < Duration::from_secs(10));
    }
}
