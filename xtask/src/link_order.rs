//! The order of the shell's functions in its program file.
//!
//! The kernel brings program code in by neighbourhoods: touching one
//! function maps up to 256 KiB around it. The linker places functions as the
//! compiler met them, so the few megabytes a running shell uses lay spread
//! over 160, and nearly all of what became resident was never run. Release
//! builds ([`crate::buildinfo`]) link with the functions a real session ran
//! next to each other, those of an idle desktop first.
//!
//! [`ORDER`] lists them by [`id`]: a hash of the readable name, which leaves
//! out the compiler's own hashes, so the list outlives new versions and
//! compilers. A function it doesn't know stays where it was; the list only
//! moves code. [`run`] renews it (docs/releasing.md).
//!
//! rustc calls [`link`] as its linker: only there are the names of this
//! very build known.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use object::{Object as _, ObjectSymbol as _, SymbolKind};
use sha2::{Digest as _, Sha256};

use crate::Result;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod record;

/// The recorded order: [`id`]s, little-endian, most needed first.
const ORDER: &str = "xtask/link-order.bin";
/// Set for cargo by [`through`]: the linker this one stands in for.
const REAL_LINKER: &str = "MANDARA_REAL_LINKER";
/// The program that gets an order; everything else links as it is.
const PROGRAM: &str = "mandara";
/// What rustc's linkers are called through when nothing else is configured.
const DEFAULT_LINKER: &str = "cc";

/// A function's name in the list: the first bytes of its readable name's
/// hash. Two functions that share one only end up near each other.
fn id(symbol: &str) -> u32 {
    let name = format!("{:#}", rustc_demangle::demangle(symbol));
    let hash = Sha256::digest(name.as_bytes());
    u32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]])
}

fn read_order(bytes: &[u8]) -> HashMap<u32, usize> {
    let mut order = HashMap::new();
    for (rank, id) in bytes.as_chunks::<4>().0.iter().enumerate() {
        order.entry(u32::from_le_bytes(*id)).or_insert(rank);
    }
    order
}

/// Makes `cargo`, building for `target`, link through this program.
pub fn through(cargo: &mut Command, target: &str) -> Result<()> {
    let me = std::env::current_exe().map_err(|e| format!("this program's own path: {e}"))?;
    let variable = format!("CARGO_TARGET_{}_LINKER", target.replace(['-', '.'], "_").to_uppercase());
    let real = std::env::var_os(&variable).unwrap_or_else(|| DEFAULT_LINKER.into());
    cargo.env(REAL_LINKER, real).env(variable, me);
    Ok(())
}

/// This program was started as a linker: links, and returns how that went.
pub fn link() -> Option<i32> {
    let real = std::env::var_os(REAL_LINKER)?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut command = Command::new(&real);
    command.args(&args).env_remove(REAL_LINKER);
    match ordering(&args) {
        Ok(Some(file)) => {
            let mut arg = OsString::from("-Wl,--no-warn-symbol-ordering,--symbol-ordering-file=");
            arg.push(file);
            command.arg(arg);
        }
        Ok(None) => {}
        // The order saves memory; the program is the same without it.
        Err(err) => eprintln!("warning: functions keep the compiler's order: {err}"),
    }
    Some(match command.status() {
        Ok(status) => status.code().unwrap_or(crate::EXIT_FAILURE),
        Err(err) => {
            eprintln!("{}: {err}", real.display());
            crate::EXIT_FAILURE
        }
    })
}

/// `args` with rustc's response files (`@file`, one argument a line) read.
fn expanded(args: &[OsString]) -> Result<Vec<OsString>> {
    let mut all = Vec::new();
    for arg in args {
        let Some(file) = arg.to_str().and_then(|a| a.strip_prefix('@')) else {
            all.push(arg.clone());
            continue;
        };
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        all.extend(text.lines().map(|line| line.replace("\\\\", "\\").replace("\\ ", " ").into()));
    }
    Ok(all)
}

/// Whether `out` is the shell's program (`mandara-<cargo's hash>`).
fn is_program(out: &Path) -> bool {
    out.file_name().and_then(OsStr::to_str).is_some_and(|name| {
        name.strip_prefix(PROGRAM).is_some_and(|rest| rest.is_empty() || rest.strip_prefix('-').is_some_and(|hash| hash.bytes().all(|b| b.is_ascii_hexdigit())))
    })
}

/// Writes this link's functions in the recorded order; `None` when it has
/// none (another program, or a linker that can't take one).
fn ordering(args: &[OsString]) -> Result<Option<PathBuf>> {
    let args = expanded(args)?;
    let Some(out) = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)).map(PathBuf::from) else { return Ok(None) };
    // Only LLD reads the file. rustc asks for it by this name.
    if !is_program(&out) || !args.iter().any(|a| a.to_str().is_some_and(|a| a.contains("fuse-ld=lld"))) {
        return Ok(None);
    }
    let order = crate::root().join(ORDER);
    let order = read_order(&std::fs::read(&order).map_err(|e| format!("{}: {e}", order.display()))?);
    let mut found: Vec<(usize, String)> = Vec::new();
    for object in args.iter().filter(|a| Path::new(a).extension().is_some_and(|e| e == "o")) {
        let bytes = std::fs::read(object).map_err(|e| format!("{}: {e}", object.display()))?;
        let file = object::File::parse(&*bytes).map_err(|e| format!("{}: {e}", object.display()))?;
        let functions = file.symbols().filter(|s| s.kind() == SymbolKind::Text && s.is_definition()).filter_map(|s| s.name().ok());
        found.extend(functions.filter_map(|name| Some((*order.get(&id(name))?, name.to_string()))));
    }
    found.sort_unstable();
    let list = out.with_extension("order");
    let mut text = String::new();
    for (_, name) in &found {
        text.push_str(name);
        text.push('\n');
    }
    std::fs::write(&list, text).map_err(|e| format!("{}: {e}", list.display()))?;
    eprintln!("{} of {} recorded functions placed first", found.len(), order.len());
    Ok(Some(list))
}

/// `ids` as the file holds them, each at its first place.
fn order_bytes(ids: impl IntoIterator<Item = u32>) -> Vec<u8> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).flat_map(u32::to_le_bytes).collect()
}

/// `recorded` first, then what the list had before and `program` still has.
fn merged(recorded: &[u8], before: &[u8], program: &HashSet<u32>) -> Vec<u8> {
    let ids = |bytes: &[u8]| bytes.as_chunks::<4>().0.iter().map(|id| u32::from_le_bytes(*id)).collect::<Vec<_>>();
    order_bytes(ids(recorded).into_iter().chain(ids(before).into_iter().filter(|id| program.contains(id))))
}

/// `link-order record --out FILE PROGRAM ARGS…` runs a program and lists
/// the functions it calls; `link-order merge FILE PROGRAM` puts such a list
/// in front of the one release builds use.
pub fn run(args: &[String]) -> Result<()> {
    const USAGE: &str = "usage: link-order record --out FILE PROGRAM ARGS… | link-order merge FILE PROGRAM";
    match args {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        [verb, flag, out, program @ ..] if verb == "record" && flag == "--out" && !program.is_empty() => record::record(Path::new(out), program),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        [verb, file, program] if verb == "merge" => {
            let read = |path: &Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
            let order = crate::root().join(ORDER);
            let all = merged(&read(Path::new(file))?, &read(&order)?, &record::known(Path::new(program))?);
            println!("{} functions", all.len() / size_of::<u32>());
            std::fs::write(&order, all).map_err(|e| format!("{}: {e}", order.display()))
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_keeps_its_id_when_only_the_compilers_hashes_change() {
        assert_eq!(id("_RNvCs1234_7mycrate3foo"), id("_RNvCskQrsTuv_7mycrate3foo"));
        assert_eq!(id("_ZN7mycrate3foo17h0123456789abcdefE"), id("_ZN7mycrate3foo17hfedcba9876543210E"));
        assert_ne!(id("_RNvCs1234_7mycrate3foo"), id("_RNvCs1234_7mycrate3bar"));
        assert_eq!(id("malloc_stats"), id("malloc_stats"), "C functions have no hash");
    }

    #[test]
    fn only_the_shells_program_gets_an_order() {
        for (out, ours) in [("/t/release/deps/mandara-0a1b2c3d4e5f6071", true), ("/t/release/deps/mandara", true), ("/t/release/deps/mandara_app-0a1b", false), ("/t/release/deps/mandara-agent-0a1b", false), ("/t/release/build/x/build-script-build-0a", false)] {
            assert_eq!(is_program(Path::new(out)), ours, "{out}");
        }
        let args = |out: &str| ["a.o", "-o", out].map(OsString::from).to_vec();
        assert_eq!(ordering(&args("/t/mandara-0a")), Ok(None), "not linked by LLD");
    }

    #[test]
    fn a_new_recording_goes_in_front_and_the_gone_drop_out() {
        let bytes = |ids: &[u32]| ids.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        assert_eq!(merged(&bytes(&[3, 1, 3]), &bytes(&[1, 2, 4]), &HashSet::from([1, 2, 3])), bytes(&[3, 1, 2]));
    }

    #[test]
    fn the_first_place_of_a_repeated_function_counts() {
        let bytes: Vec<u8> = [7_u32, 9, 7].iter().flat_map(|n| n.to_le_bytes()).collect();
        assert_eq!(read_order(&bytes), HashMap::from([(7, 0), (9, 1)]));
    }
}
