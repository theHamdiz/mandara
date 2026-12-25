//! The open-file limit of a long-running Mandara process, and a watch on
//! how many files it has open.
//!
//! A Wayland client receives file descriptors with some messages (a
//! dmabuf feedback format table, a keymap, a clipboard pipe). When the
//! process is at its open-file limit the kernel drops those descriptors
//! but still delivers the message, and libwayland stops the connection:
//! "file descriptor expected … format_table(hu)", then the shell's display
//! loop ends. Sessions often start programs with a soft limit of 1024 or
//! 2048, far under the hard limit, so a short burst was enough. [`raise`]
//! lifts the soft limit to the hard one, as systemd recommends for programs
//! that never use `select()`, and [`restore_for`] gives the apps it starts
//! the session's own limit back. [`watch`] logs which kinds of descriptors fill
//! the table when the count gets high, so a leak shows in the journal
//! before it can hurt.

use std::sync::OnceLock;
use std::time::Duration;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// The soft limit the process started with (what children get back).
static STARTED_WITH: OnceLock<Option<u64>> = OnceLock::new();

/// How often [`watch`] counts the open descriptors.
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
/// The count at which [`watch`] first reports (a normal shell holds about
/// 130).
pub const REPORT_FROM: usize = 1024;

/// The soft and hard limit before and after [`raise`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raised {
    pub from: Option<u64>,
    pub to: Option<u64>,
}

/// Lifts this process's soft open-file limit to its hard limit (`None`
/// is unlimited), remembering the old one for [`restore_for`]. Call once,
/// early.
pub fn raise() -> Raised {
    let now = getrlimit(Resource::Nofile);
    STARTED_WITH.get_or_init(|| now.current);
    if now.current == now.maximum {
        return Raised { from: now.current, to: now.current };
    }
    match setrlimit(Resource::Nofile, Rlimit { current: now.maximum, maximum: now.maximum }) {
        Ok(()) => Raised { from: now.current, to: now.maximum },
        Err(err) => {
            tracing::warn!("open-file limit stays {:?}: {err}", now.current);
            Raised { from: now.current, to: now.current }
        }
    }
}

/// Gives the child `pid` the soft limit this process started with, so an
/// app started from the shell sees the session's usual limit. Called by
/// [`crate::reaper::adopt`] for every detached child; done after the spawn
/// (not in `pre_exec`) so launches keep the fast `posix_spawn` path. An
/// app that already exec'd keeps running either way.
pub fn restore_for(pid: u32) {
    #[cfg(target_os = "linux")]
    {
        let Some(Some(soft)) = STARTED_WITH.get().copied() else {
            return;
        };
        let Some(pid) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else {
            return;
        };
        let now = getrlimit(Resource::Nofile);
        if now.current.is_some_and(|current| current <= soft) {
            return;
        }
        // Best effort: a child that is already gone needs nothing.
        let _ = rustix::process::prlimit(Some(pid), Resource::Nofile, Rlimit { current: Some(soft), maximum: now.maximum });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
}

/// The kind of an open descriptor, from its `/proc/self/fd` link: the
/// link with every digit run made `N` (`socket:[N]`, `/dmabuf:`,
/// `anon_inode:syncobj_file`, `/memfd:name (deleted)`).
pub fn kind_of(link: &str) -> String {
    let mut out = String::with_capacity(link.len());
    let mut digits = false;
    for c in link.chars() {
        if c.is_ascii_digit() {
            if !digits {
                out.push('N');
            }
            digits = true;
        } else {
            out.push(c);
            digits = false;
        }
    }
    out
}

/// The open descriptors grouped by [`kind_of`], most common first.
pub fn breakdown() -> Vec<(String, usize)> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    if let Ok(dir) = std::fs::read_dir("/proc/self/fd") {
        for entry in dir.flatten() {
            let link = std::fs::read_link(entry.path()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            *counts.entry(kind_of(&link)).or_default() += 1;
        }
    }
    let mut list: Vec<_> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

/// How many descriptors this process has open (0 where there is no
/// `/proc/self/fd`).
pub fn open_count() -> usize {
    std::fs::read_dir("/proc/self/fd").map(|d| d.count()).unwrap_or(0)
}

/// The next count to report at once `count` was reported: double it, so
/// a slow climb is logged a handful of times, not every check.
pub fn next_report(count: usize) -> usize {
    count.saturating_mul(2).max(REPORT_FROM)
}

/// Counts the open descriptors every [`WATCH_EVERY`] on the services
/// runtime and logs a breakdown when the count reaches [`REPORT_FROM`],
/// then each time it doubles.
pub fn watch() {
    crate::runtime::spawn("fd-watch", async {
        let mut report_at = REPORT_FROM;
        loop {
            crate::runtime::sleep(WATCH_EVERY).await;
            let count = open_count();
            if count < report_at {
                continue;
            }
            let top: Vec<String> = breakdown().into_iter().take(6).map(|(kind, n)| format!("{n} {kind}")).collect();
            let limit = getrlimit(Resource::Nofile).current;
            tracing::warn!("{count} open files (limit {limit:?}): {}", top.join(", "));
            report_at = next_report(count);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_group_by_their_shape() {
        assert_eq!(kind_of("socket:[12345]"), "socket:[N]");
        assert_eq!(kind_of("/memfd:mandara-canvas (deleted)"), "/memfd:mandara-canvas (deleted)");
        assert_eq!(kind_of("anon_inode:[eventfd]"), "anon_inode:[eventfd]");
        assert_eq!(kind_of("/dev/dri/renderD128"), "/dev/dri/renderDN");
    }

    #[test]
    fn reports_double_and_start_at_the_floor() {
        assert_eq!(next_report(0), REPORT_FROM);
        assert_eq!(next_report(1500), 3000);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_breakdown_counts_what_is_open() {
        // Other tests open and close files of their own meanwhile, so this
        // counts a file only it has open.
        let own = tempfile::Builder::new().prefix("mandara-fd-count").tempfile().unwrap();
        let kind = kind_of(&own.path().canonicalize().unwrap().to_string_lossy());
        let ours = || breakdown().into_iter().find(|(k, _)| *k == kind).map_or(0, |(_, n)| n);
        assert_eq!(ours(), 1);
        let more: Vec<_> = (0..3).map(|_| std::fs::File::open(own.path()).unwrap()).collect();
        assert_eq!(ours(), 4);
        assert!(open_count() >= 4);
        drop(more);
        assert_eq!(ours(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn raising_reaches_the_hard_limit_and_children_get_the_old_one_back() {
        let raised = raise();
        let now = getrlimit(Resource::Nofile);
        assert_eq!(now.current, raised.to);
        assert_eq!(now.current, now.maximum, "the soft limit is the hard one");
        let Some(soft) = raised.from else { return };
        let mut child = std::process::Command::new("sleep").arg("5").spawn().expect("sleep runs");
        restore_for(child.id());
        let limits = std::fs::read_to_string(format!("/proc/{}/limits", child.id())).unwrap_or_default();
        let _ = child.kill();
        let _ = child.wait();
        let line = limits.lines().find(|l| l.starts_with("Max open files")).unwrap_or_default();
        let shown = line.split_whitespace().nth(3).unwrap_or_default().to_string();
        assert_eq!(shown, soft.to_string(), "the child has the limit the process started with: {line}");
    }
}
