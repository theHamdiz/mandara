//! `mandara-agent`: Mandara's on-device AI agent, a companion executable
//! (`mandara_version::companions::AGENT`) shipped beside `mandara`.
//!
//! * `mandara-agent --companion-info` — one JSON line, `{"id", "version",
//!   "protocol"}`: the shell's handshake.
//! * `mandara-agent worker` — serves one request: reads a JSON request on
//!   stdin (written by the shell's supervisor, which then closes it), writes
//!   newline-delimited JSON events to stdout and exits. It has no
//!   dispatcher and no session connection, and returns only a preview: the
//!   shell owns execution.
//!
//! The inference runtime (candle, llguidance, tokenizers, the ONNX embedder)
//! lives only here, so the shell never links it and every request's model
//! state, thread pools included, ends with this process.

mod compiler;
mod embeddings;
mod gemma;
mod mapped;
mod native_call;
mod qwen;
mod selection;
mod worker;

use mandara_services::command_agent::{Engine, Event, MAX_QUERY_BYTES, Match, catalog, models};
use mandara_version::companions::{AGENT, INFO_FLAG};

/// glibc arenas, as the shell's tuned allocator (`mandara-app` `alloc.rs`).
#[cfg(target_env = "gnu")]
const ARENA_MAX: libc::c_int = 2;
/// Large allocations get their own mapping, as in the shell.
#[cfg(target_env = "gnu")]
const MMAP_THRESHOLD: libc::c_int = 512 * 1024;

/// The shell's glibc tuning, before any thread starts: the worker ran with it
/// as a `mandara` subcommand and keeps it as a companion.
fn tune_allocator() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only changes glibc malloc parameters; called before
    // any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX);
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}

const USAGE: &str = "mandara-agent: Mandara's on-device AI agent, started by the shell.\n\nUsage:\n  mandara-agent --companion-info   print {\"id\",\"version\",\"protocol\"}\n  mandara-agent --version          print the version\n  mandara-agent worker             serve one request on stdin\n\nInstall or update it in Mandara Studio → AI Shell Agent, or with `mandara companion install agent`.";

fn main() -> std::process::ExitCode {
    tune_allocator();
    let mut args = std::env::args().skip(1);
    let (first, rest) = (args.next(), args.next());
    match (first.as_deref(), rest) {
        (Some(flag), None) if flag == INFO_FLAG => {
            println!("{}", AGENT.info_json(mandara_version::version()));
            std::process::ExitCode::SUCCESS
        }
        (Some("--version" | "-V"), None) => {
            println!("{} {}", AGENT.binary, mandara_version::long_version());
            std::process::ExitCode::SUCCESS
        }
        (Some(worker::SUBCOMMAND), None) => match worker::main() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{}: {error:#}", AGENT.binary);
                std::process::ExitCode::FAILURE
            }
        },
        (Some("--help" | "-h"), None) => {
            println!("{USAGE}");
            std::process::ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}
