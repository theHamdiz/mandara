//! `mandara-boot-look`: Mandara's Boot look engine, a companion executable
//! (`mandara_version::companions::BOOT_LOOK`) shipped beside `mandara`.
//!
//! * `mandara-boot-look --companion-info` — one JSON line, `{"id",
//!   "version", "protocol"}`: the shell's handshake.
//! * `mandara-boot-look serve` — one request on standard input (status, a
//!   download, an import, "Use my image", a plan, an apply or restore, a
//!   picture), answered on standard output ([`mandara_boot_look::serve`]).
//! * `mandara-boot-look admin apply <request.json> | restore <latest|ID>` —
//!   the root side, started by `serve` through pkexec from the root-owned
//!   copy (`/usr/local/lib/mandara/mandara-boot-look`, or a package's
//!   root-owned companion); it refuses to run as anyone but root.
//!
//! Detection, downloads, archive readers, drawing and the root side live
//! only here, so the shell and Studio never link them and every request's
//! memory ends with this process.

use mandara_services::boot::protocol::{ADMIN, SUBCOMMAND};
use mandara_version::companions::{BOOT_LOOK, INFO_FLAG};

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

const USAGE: &str = "mandara-boot-look: Mandara's Boot look engine, started by the shell.\n\nUsage:\n  mandara-boot-look --companion-info                     print {\"id\",\"version\",\"protocol\"}\n  mandara-boot-look --version                            print the version\n  mandara-boot-look serve                                serve one request on stdin\n  mandara-boot-look admin apply <request.json> [--op ID] the root side (through pkexec)\n  mandara-boot-look admin restore <latest|ID> [--op ID]  the root side (through pkexec)\n\nInstall or update it in Mandara Studio → Themes → Boot, or with `mandara companion install boot-look`.";

fn main() -> std::process::ExitCode {
    tune_allocator();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // The root side's arguments name a file, in whatever encoding its
    // folder has.
    if args.first().is_some_and(|a| a == ADMIN) {
        let code = mandara_boot_look::helper::main(&args[1..]);
        return std::process::ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    let Ok(args) = args.into_iter().map(std::ffi::OsString::into_string).collect::<Result<Vec<String>, _>>() else {
        eprintln!("{USAGE}");
        return std::process::ExitCode::from(2);
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [flag] if flag == INFO_FLAG => {
            println!("{}", BOOT_LOOK.info_json(mandara_version::version()));
            std::process::ExitCode::SUCCESS
        }
        ["--version" | "-V"] => {
            println!("{} {}", BOOT_LOOK.binary, mandara_version::long_version());
            std::process::ExitCode::SUCCESS
        }
        [command] if command == SUBCOMMAND => {
            let stdout = std::io::stdout().lock();
            match mandara_boot_look::serve::serve(std::io::stdin().lock(), std::io::BufWriter::with_capacity(1 << 16, stdout)) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{}: {error}", BOOT_LOOK.binary);
                    std::process::ExitCode::FAILURE
                }
            }
        }
        ["--help" | "-h"] => {
            println!("{USAGE}");
            std::process::ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}
