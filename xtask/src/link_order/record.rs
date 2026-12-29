//! Which functions a running program calls: each gets a breakpoint, which
//! goes away the first time it is hit. (A profile can't say it as well: the
//! compiler inlines small functions before it counts them.)

use std::collections::HashSet;
use std::ffi::CString;
use std::fs::File;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use object::{Object as _, ObjectSegment as _, ObjectSymbol as _, SymbolKind};

use crate::Result;

/// The start ends here: the shell shows everything it starts with.
const STARTED: Duration = Duration::from_secs(30);
/// Until here the shell is left alone; then it is used.
const RESTED: Duration = Duration::from_secs(100);
/// How often the list is written while new functions come in.
const WRITE_EVERY: Duration = Duration::from_secs(1);
/// Pause when no thread has anything to say.
const POLL: Duration = Duration::from_micros(200);
const PAGE: u64 = 4096;
/// The breakpoint instruction.
const BREAK: [u8; 1] = [0xcc];

/// What a function is needed for, most often first.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Rest,
    Use,
    Start,
}

struct Function {
    /// Its address in the program's file.
    offset: u64,
    id: u32,
    /// What the breakpoint replaced.
    code: [u8; 1],
    armed: bool,
}

/// The functions `program` has, by address, and the address its first part
/// asks for: not 0 when it was linked for a fixed place.
fn functions(program: &Path) -> Result<(Vec<Function>, u64)> {
    let bytes = std::fs::read(program).map_err(|e| format!("{}: {e}", program.display()))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{}: {e}", program.display()))?;
    let mut all: Vec<Function> = file
        .symbols()
        .filter(|s| s.kind() == SymbolKind::Text && s.is_definition() && s.size() > 0)
        .filter_map(|s| Some(Function { offset: s.address(), id: super::id(s.name().ok()?), code: [0], armed: false }))
        .collect();
    all.sort_by_key(|f| f.offset);
    all.dedup_by_key(|f| f.offset);
    if all.is_empty() {
        return Err(format!("{}: no function names; build it with CARGO_PROFILE_RELEASE_STRIP=none", program.display()));
    }
    let start = file.segments().map(|s| s.address()).min().unwrap_or(0);
    Ok((all, start))
}

/// The names in `program`, as ids.
fn known(program: &Path) -> Result<HashSet<u32>> {
    Ok(functions(program)?.0.into_iter().map(|f| f.id).collect())
}

/// The program being watched.
struct Watched {
    pid: libc::pid_t,
    memory: File,
    /// What to add to an address in the file.
    base: u64,
    functions: Vec<Function>,
    /// New processes that stopped before the thread that made them said so.
    early: HashSet<libc::pid_t>,
    /// Children that still use this program's memory (see [`Self::release`]).
    borrowed: usize,
}

impl Watched {
    /// Starts `args` (the program first), stopped before its first
    /// instruction.
    fn start(args: &[String]) -> Result<Self> {
        let (functions, first) = functions(Path::new(&args[0]))?;
        let program = std::fs::canonicalize(&args[0]).map_err(|e| format!("{}: {e}", args[0]))?;
        let argv: Vec<CString> = args.iter().map(|a| CString::new(a.as_bytes())).collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())?;
        let mut pointers: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
        pointers.push(std::ptr::null());
        // SAFETY: the child only calls functions that are safe after a fork,
        // on memory made before it.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            // SAFETY: as above; `pointers` ends with a null pointer.
            unsafe {
                // Its own group, to wait for its threads and nothing else.
                libc::setpgid(0, 0);
                if libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) == 0 {
                    libc::execv(pointers[0], pointers.as_ptr());
                }
                libc::_exit(crate::EXIT_FAILURE);
            }
        }
        if pid < 0 {
            return Err(format!("fork: {}", std::io::Error::last_os_error()));
        }
        let (_, status) = wait(pid, 0).ok_or("the program did not start")?;
        if !libc::WIFSTOPPED(status) {
            return Err(format!("{}: it can't be started, or not be watched (is ptrace allowed here?)", args[0]));
        }
        let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).map_err(|e| format!("its memory map: {e}"))?;
        let at = maps.lines().find(|l| l.as_bytes().ends_with(program.as_os_str().as_bytes())).and_then(|l| u64::from_str_radix(l.split('-').next()?, 16).ok()).ok_or("the program is not in its own memory map")?;
        let memory = File::options().read(true).write(true).open(format!("/proc/{pid}/mem")).map_err(|e| format!("its memory: {e}"))?;
        // Parts start on a page.
        let base = at - (first & !(PAGE - 1));
        let mut watched = Self { pid, memory, base, functions, early: HashSet::new(), borrowed: 0 };
        for f in &mut watched.functions {
            watched.memory.read_exact_at(&mut f.code, base + f.offset).map_err(|e| format!("its code: {e}"))?;
        }
        watched.arm()?;
        let options = libc::PTRACE_O_TRACECLONE | libc::PTRACE_O_TRACEFORK | libc::PTRACE_O_TRACEVFORK | libc::PTRACE_O_TRACEVFORKDONE | libc::PTRACE_O_TRACEEXEC | libc::PTRACE_O_EXITKILL;
        // SAFETY: `pid` is this process's own stopped child.
        unsafe {
            libc::ptrace(libc::PTRACE_SETOPTIONS, pid, 0, libc::c_long::from(options));
            libc::ptrace(libc::PTRACE_CONT, pid, 0, 0);
        }
        Ok(watched)
    }

    /// Puts the breakpoints (back) in.
    fn arm(&mut self) -> Result<()> {
        for f in self.functions.iter_mut().filter(|f| !f.armed) {
            self.memory.write_all_at(&BREAK, self.base + f.offset).map_err(|e| format!("a breakpoint: {e}"))?;
            f.armed = true;
        }
        Ok(())
    }

    /// Whether `tid` is a thread of the program, not another process.
    fn is_thread(&self, tid: libc::pid_t) -> bool {
        Path::new(&format!("/proc/{}/task/{tid}", self.pid)).exists()
    }

    /// Thread `tid` stopped with `event`. A process it made has the
    /// breakpoints too, but nobody who answers them: it gets its own code
    /// back and goes its way.
    fn family(&mut self, tid: libc::pid_t, event: libc::c_int) -> Result<()> {
        if event == libc::PTRACE_EVENT_VFORK_DONE {
            self.borrowed = self.borrowed.saturating_sub(1);
            if self.borrowed == 0 {
                self.fill(&self.memory, |_| BREAK)?;
            }
            return Ok(());
        }
        if ![libc::PTRACE_EVENT_FORK, libc::PTRACE_EVENT_VFORK, libc::PTRACE_EVENT_CLONE].contains(&event) {
            return Ok(());
        }
        let mut child: libc::c_ulong = 0;
        // SAFETY: `tid` is a stopped thread of the traced program, and
        // `child` has room for the answer.
        unsafe { libc::ptrace(libc::PTRACE_GETEVENTMSG, tid, 0, &raw mut child) };
        let child = child as libc::pid_t;
        // It shares this program's memory until it runs another one: the
        // breakpoints come back once it does.
        self.borrowed += usize::from(event == libc::PTRACE_EVENT_VFORK);
        if self.is_thread(child) {
            return Ok(());
        }
        if self.early.remove(&child) || wait(child, 0).is_some_and(|(_, status)| libc::WIFSTOPPED(status)) {
            self.release(child)?;
        }
        Ok(())
    }

    /// Takes the breakpoints out of the stopped process `child`, and lets
    /// it go.
    fn release(&self, child: libc::pid_t) -> Result<()> {
        let memory = File::options().write(true).open(format!("/proc/{child}/mem")).map_err(|e| format!("a child's memory: {e}"))?;
        self.fill(&memory, |f| f.code)?;
        // SAFETY: `child` is a stopped process this one traces.
        unsafe { libc::ptrace(libc::PTRACE_DETACH, child, 0, 0) };
        Ok(())
    }

    /// Writes `what` at every breakpoint that is in.
    fn fill(&self, memory: &File, what: impl Fn(&Function) -> [u8; 1]) -> Result<()> {
        self.functions.iter().filter(|f| f.armed).try_for_each(|f| memory.write_all_at(&what(f), self.base + f.offset)).map_err(|e| format!("a breakpoint: {e}"))
    }

    /// Thread `tid` stopped at a trap. When it is a breakpoint: takes it
    /// out, sends the thread back to run the real instruction, and returns
    /// the function, unless another thread was first.
    fn hit(&mut self, tid: libc::pid_t) -> Result<Option<Option<usize>>> {
        // SAFETY: `tid` is a stopped thread of the traced program, and the
        // registers have room for all of them.
        let mut registers = unsafe {
            let mut r: libc::user_regs_struct = std::mem::zeroed();
            libc::ptrace(libc::PTRACE_GETREGS, tid, 0, &raw mut r);
            r
        };
        let at = registers.rip.wrapping_sub(BREAK.len() as u64);
        let Ok(i) = self.functions.binary_search_by_key(&at.wrapping_sub(self.base), |f| f.offset) else { return Ok(None) };
        registers.rip = at;
        // SAFETY: as above.
        unsafe { libc::ptrace(libc::PTRACE_SETREGS, tid, 0, &raw const registers) };
        let f = &mut self.functions[i];
        if !std::mem::take(&mut f.armed) {
            return Ok(Some(None));
        }
        self.memory.write_all_at(&f.code, at).map_err(|e| format!("a breakpoint: {e}"))?;
        Ok(Some(Some(i)))
    }
}

/// The next thread that changed, and how: `pid`'s, or with `-pid` any of
/// that process's.
fn wait(pid: libc::pid_t, flags: libc::c_int) -> Option<(libc::pid_t, libc::c_int)> {
    let mut status = 0;
    // SAFETY: `status` is a valid place for the answer.
    let tid = unsafe { libc::waitpid(pid, &raw mut status, libc::__WALL | flags) };
    (tid > 0).then_some((tid, status))
}

/// `record --out FILE PROGRAM ARGS…`: runs the program and lists what it
/// called: at rest, then in use, then only to start.
fn record(out: &Path, args: &[String]) -> Result<()> {
    let mut program = Watched::start(args)?;
    let begun = Instant::now();
    let mut part = Part::Start;
    let mut called: Vec<(Part, u64, u32)> = Vec::new();
    let (mut written, mut last) = (0, begun);
    loop {
        let now = match begun.elapsed() {
            t if t < STARTED => Part::Start,
            t if t < RESTED => Part::Rest,
            _ => Part::Use,
        };
        if now != part && program.borrowed == 0 {
            part = now;
            program.arm()?;
            println!("{}", if part == Part::Rest { "started; leave it alone" } else { "now use it" });
        }
        if called.len() > written && last.elapsed() >= WRITE_EVERY {
            write(out, &called)?;
            (written, last) = (called.len(), Instant::now());
        }
        let Some((tid, status)) = wait(-program.pid, libc::WNOHANG) else {
            std::thread::sleep(POLL);
            continue;
        };
        if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
            if tid == program.pid {
                break;
            }
            continue;
        }
        let signal = libc::WSTOPSIG(status);
        let event = status >> 16;
        if signal == libc::SIGSTOP && event == 0 && !program.is_thread(tid) {
            program.early.insert(tid);
            continue;
        }
        program.family(tid, event)?;
        // The upper half says which event of ours stopped it (a new thread).
        let ours = event != 0 || signal == libc::SIGSTOP;
        let hit = if signal == libc::SIGTRAP && !ours { program.hit(tid)? } else { None };
        if let Some(Some(i)) = hit {
            let f = &program.functions[i];
            called.push((part, f.offset, f.id));
        }
        let pass_on = if ours || hit.is_some() { 0 } else { signal };
        // SAFETY: `tid` is a stopped thread of the traced program.
        unsafe { libc::ptrace(libc::PTRACE_CONT, tid, 0, libc::c_long::from(pass_on)) };
    }
    write(out, &called)
}

/// Writes the list. Within a part functions stay in the program's order:
/// neighbours there are likely to run together.
fn write(out: &Path, called: &[(Part, u64, u32)]) -> Result<()> {
    let mut list = Vec::new();
    for part in [Part::Rest, Part::Use, Part::Start] {
        let mut some: Vec<(u64, u32)> = called.iter().filter(|(p, ..)| *p == part).map(|(_, offset, id)| (*offset, *id)).collect();
        some.sort_unstable();
        list.extend(some.into_iter().map(|(_, id)| id));
    }
    let partial: PathBuf = out.with_extension("partial");
    std::fs::write(&partial, order_bytes(list)).and_then(|()| std::fs::rename(&partial, out)).map_err(|e| format!("{}: {e}", out.display()))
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

/// `link-order record …` and `link-order merge …`.
pub fn run(args: &[String]) -> Result<()> {
    match args {
        [verb, flag, out, program @ ..] if verb == "record" && flag == "--out" && !program.is_empty() => record(Path::new(out), program),
        [verb, file, program] if verb == "merge" => {
            let read = |path: &Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
            let order = crate::root().join(super::ORDER);
            let all = merged(&read(Path::new(file))?, &read(&order)?, &known(Path::new(program))?);
            println!("{} functions", all.len() / size_of::<u32>());
            std::fs::write(&order, all).map_err(|e| format!("{}: {e}", order.display()))
        }
        _ => Err("usage: link-order record --out FILE PROGRAM ARGS… | link-order merge FILE PROGRAM".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_says_what_it_called() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("list");
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        // This very test program, listing its tests.
        record(&out, &[me.clone(), "--list".into()]).unwrap();
        let list = super::super::read_order(&std::fs::read(&out).unwrap());
        let known = known(Path::new(&me)).unwrap();
        assert!(!list.is_empty() && list.len() < known.len(), "{} of {}", list.len(), known.len());
        assert!(list.contains_key(&super::super::id("main")));
        assert!(list.keys().all(|id| known.contains(id)));
    }

    #[inline(never)]
    fn between_fork_and_exec() -> std::io::Result<()> {
        std::hint::black_box(Ok(()))
    }

    #[inline(never)]
    fn after_both_children() {
        std::hint::black_box(());
    }

    /// Starts a program both ways: sharing this one's memory, and as a copy
    /// that first runs code of its own.
    #[test]
    fn two_children() {
        use std::os::unix::process::CommandExt as _;
        assert!(std::process::Command::new("true").status().unwrap().success());
        let mut copy = std::process::Command::new("true");
        // SAFETY: the function does nothing.
        unsafe { copy.pre_exec(between_fork_and_exec) };
        assert!(copy.status().unwrap().success());
        after_both_children();
    }

    #[test]
    fn a_watched_program_can_start_others() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("list");
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let name = concat!(module_path!(), "::two_children").split_once("::").unwrap().1;
        record(&out, &[me.clone(), "--exact".into(), name.into()]).unwrap();
        let list = super::super::read_order(&std::fs::read(&out).unwrap());
        let bytes = std::fs::read(&me).unwrap();
        let file = object::File::parse(&*bytes).unwrap();
        let after = file.symbols().filter_map(|s| s.name().ok()).find(|n| n.contains("after_both_children")).unwrap();
        assert!(list.contains_key(&super::super::id(after)), "both ran, and the program went on");
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("no-program");
        // The names of this one, in a file that can't be run.
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        assert!(record(&dir.path().join("list"), &[program.to_string_lossy().into_owned()]).unwrap_err().contains("can't be started"));
    }

    #[test]
    fn a_new_recording_goes_in_front_and_the_gone_drop_out() {
        let bytes = |ids: &[u32]| ids.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        assert_eq!(merged(&bytes(&[3, 1, 3]), &bytes(&[1, 2, 4]), &HashSet::from([1, 2, 3])), bytes(&[3, 1, 2]));
    }
}
