//! `mandara-wallgen`: Mandara's procedural wallpaper engine, a companion
//! executable (`mandara_version::companions::WALLGEN`) shipped beside
//! `mandara`.
//!
//! * `mandara-wallgen --companion-info` — one JSON line, `{"id", "version",
//!   "protocol"}`: the shell's handshake.
//! * `mandara-wallgen serve` — one request on standard input (a preview,
//!   size estimates, a still or a video loop), answered on standard output
//!   ([`mandara_wallgen::serve`]).
//!
//! The renderer, the encoders and the AV1 pipeline live only here, so the
//! shell and Studio never link them and every render's memory ends with
//! this process.

use mandara_version::companions::{INFO_FLAG, WALLGEN};
use mandara_wallgen_model::protocol::SUBCOMMAND;

/// glibc arenas, as the shell's tuned allocator (`mandara-app` `alloc.rs`).
#[cfg(target_env = "gnu")]
const ARENA_MAX: libc::c_int = 2;
/// Large allocations get their own mapping, as in the shell.
#[cfg(target_env = "gnu")]
const MMAP_THRESHOLD: libc::c_int = 512 * 1024;

/// The shell's glibc tuning, before any thread starts.
fn tune_allocator() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only changes glibc malloc parameters; called before
    // any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX);
        libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}


/// The help in your language (`LANG`); a request names its own language,
/// so nothing else follows `LANG`.
fn help() -> String {
    mandara_i18n::with_language(Some(mandara_i18n::Lang::from_env()), mandara_wallgen::usage)
}

fn main() -> std::process::ExitCode {
    tune_allocator();
    let mut args = std::env::args().skip(1);
    let (first, rest) = (args.next(), args.next());
    match (first.as_deref(), rest) {
        (Some(flag), None) if flag == INFO_FLAG => {
            println!("{}", WALLGEN.info_json(mandara_version::version()));
            std::process::ExitCode::SUCCESS
        }
        (Some("--version" | "-V"), None) => {
            println!("{} {}", WALLGEN.binary, mandara_version::long_version());
            std::process::ExitCode::SUCCESS
        }
        (Some(command), None) if command == SUBCOMMAND => {
            let stdout = std::io::stdout().lock();
            match mandara_wallgen::serve::serve(std::io::stdin().lock(), std::io::BufWriter::with_capacity(1 << 16, stdout)) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{}: {error}", WALLGEN.binary);
                    std::process::ExitCode::FAILURE
                }
            }
        }
        (Some("--help" | "-h"), None) => {
            println!("{}", help());
            std::process::ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{}", help());
            std::process::ExitCode::from(2)
        }
    }
}
