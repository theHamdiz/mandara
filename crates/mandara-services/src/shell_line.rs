//! A shell command that is waited for, and what it printed.

use std::io::Read as _;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// The most of a command's output that is kept; the rest is read and let go
/// of, so the command isn't cut short.
const OUTPUT_MAX: usize = 256 * 1024;
const CHUNK: usize = 8 * 1024;
const POLL: Duration = Duration::from_millis(15);
/// How long output may still arrive once the command itself has ended (what
/// it left running can hold the pipe open for good).
const DRAIN: Duration = Duration::from_millis(250);

/// A value for a shell line: how the line names it (`{query}`), and what it
/// is.
pub type Given<'a> = (&'a str, &'a str);

/// Where in a shell line a character stands.
#[derive(Copy, Clone, PartialEq)]
enum In {
    /// Between words; `round` brackets are open within it.
    Open { round: u32, until: Option<char> },
    Single,
    Double,
    /// A place a shell reads as more than text, whatever is quoted.
    Read,
}

/// `template` as a line for `sh`, each `{name}` given standing for its value.
/// The values are set as variables in front of the line, never written into
/// it: whatever they hold is text, in quotes of either kind or in none. Where
/// a shell would work a value out instead (in sums, `[[ … ]]`, `${…}` and
/// here-documents), the line is refused.
pub fn filled(template: &str, given: &[Given]) -> Result<String, String> {
    const TOP: In = In::Open { round: 0, until: None };
    let variable = |name: &str| format!("mandara_{}", name.trim_matches(['{', '}']));
    let refused = |name: &str| Err(tf("A shell line can't use {name} inside a sum, a [[ ]] test or a here-document", &[("name", &name)]));
    let mut line = String::with_capacity(template.len());
    let mut within = vec![TOP];
    // From here on text is read in a way this doesn't follow.
    let mut lost = false;
    let mut rest = template.trim();
    while let Some(c) = rest.chars().next() {
        let now = *within.last().unwrap_or(&TOP);
        if let Some((name, _)) = given.iter().find(|(name, _)| rest.starts_with(name)) {
            if lost || within.contains(&In::Read) {
                return refused(name);
            }
            let v = variable(name);
            line.push_str(&match now {
                In::Double => format!("${{{v}}}"),
                In::Single => format!("'\"${{{v}}}\"'"),
                In::Open { .. } | In::Read => format!("\"${{{v}}}\""),
            });
            rest = &rest[name.len()..];
            continue;
        }
        let mut taken = c.len_utf8();
        let starts = |text: &str| rest.starts_with(text);
        match now {
            In::Single => {
                if c == '\'' {
                    within.pop();
                }
            }
            _ if c == '\\' => taken += rest[taken..].chars().next().map_or(0, char::len_utf8),
            _ if starts("$((") || starts("$[") || starts("${") => {
                taken = if starts("$((") { 3 } else { 2 };
                within.push(In::Read);
            }
            _ if starts("$(") => {
                taken = 2;
                within.push(In::Open { round: 0, until: Some(')') });
            }
            In::Read => match c {
                '(' | '[' | '{' => within.push(In::Read),
                ')' if starts("))") && within.iter().rev().nth(1) != Some(&In::Read) => {
                    taken = 2;
                    within.pop();
                }
                ')' | ']' | '}' => drop(within.pop()),
                _ => {}
            },
            In::Double => match c {
                '"' => drop(within.pop()),
                '`' => close_or_open(&mut within),
                _ => {}
            },
            In::Open { round, until } => match c {
                '\'' => within.push(In::Single),
                '"' => within.push(In::Double),
                '`' => close_or_open(&mut within),
                ')' if round == 0 && until == Some(')') => drop(within.pop()),
                '(' | ')' => {
                    lost |= starts("((");
                    let round = if c == '(' { round + 1 } else { round.saturating_sub(1) };
                    within.pop();
                    within.push(In::Open { round, until });
                }
                // (`a[…]`: a place in a list is a sum too.)
                '[' if line.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') => within.push(In::Read),
                '[' => lost |= rest.strip_prefix("[[").is_some_and(|after| after.starts_with(|c: char| c.is_whitespace() || c == '\\')),
                '<' | '$' => lost |= starts("<<") || starts("$'"),
                _ => {}
            },
        }
        line.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    let set: String = given.iter().filter(|(name, _)| template.contains(name)).map(|(name, value)| format!("{}='{}'; ", variable(name), value.replace('\'', "'\\''"))).collect();
    Ok(set + &line)
}

/// Variables set for every command of a line that follows, as its first words.
pub fn exported<'a>(vars: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    vars.into_iter().map(|(name, value)| format!("export {name}='{}'; ", value.replace('\'', "'\\''"))).collect()
}

/// A backtick ends the command one began, or begins one.
fn close_or_open(within: &mut Vec<In>) {
    if matches!(within.last(), Some(In::Open { until: Some('`'), .. })) {
        within.pop();
    } else {
        within.push(In::Open { round: 0, until: Some('`') });
    }
}

/// Runs `line` with `sh`, in a process group of its own, and returns what it
/// printed without the last line break. Blocks for at most `limit`.
pub fn output(line: &str, limit: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt as _;
    let mut child = Command::new("sh").arg("-c").arg(line).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn().map_err(|e| e.to_string())?;
    let mut pipes = Pipes::new([child.stdout.take().map(OwnedFd::from), child.stderr.take().map(OwnedFd::from)]);
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                crate::hooks::kill_group(child.id(), libc::SIGKILL);
                let _ = child.wait();
                return Err(t("It took too long and was stopped").into());
            }
            Ok(None) => pipes.read_for(POLL),
            Err(e) => return Err(e.to_string()),
        }
    };
    let drained = Instant::now() + DRAIN;
    while pipes.open() && Instant::now() < drained {
        pipes.read_for(POLL);
    }
    let [said, complained] = std::mem::take(&mut pipes.kept).map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\n', '\r']).to_string());
    pipes.leave();
    if status.success() {
        return Ok(said);
    }
    match complained.lines().last().filter(|l| !l.trim().is_empty()) {
        Some(last) => Err(last.to_string()),
        None => Err(tf("It ended with code {code}", &[("code", &status.code().unwrap_or(-1))])),
    }
}

/// A command's two outputs, read as they come.
struct Pipes {
    from: [Option<std::fs::File>; 2],
    kept: [Vec<u8>; 2],
}

impl Pipes {
    fn new(from: [Option<OwnedFd>; 2]) -> Self {
        Self { from: from.map(|fd| fd.map(std::fs::File::from)), kept: Default::default() }
    }

    fn open(&self) -> bool {
        self.from.iter().any(Option::is_some)
    }

    /// Takes what is there, or waits for it for `time`.
    fn read_for(&mut self, time: Duration) {
        if !self.open() {
            std::thread::sleep(time);
            return;
        }
        let wait = Timespec::try_from(time).ok();
        for i in self.ready(wait.as_ref()) {
            let mut chunk = [0; CHUNK];
            let read = self.from[i].as_mut().map_or(Ok(0), |from| from.read(&mut chunk));
            match read {
                Ok(0) => self.from[i] = None,
                Ok(n) => {
                    let room = OUTPUT_MAX.saturating_sub(self.kept[i].len());
                    self.kept[i].extend_from_slice(&chunk[..n.min(room)]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => self.from[i] = None,
            }
        }
    }

    /// Which of them have something to read, or have ended.
    fn ready(&self, wait: Option<&Timespec>) -> Vec<usize> {
        let open: Vec<(usize, BorrowedFd)> = self.from.iter().enumerate().filter_map(|(i, from)| Some((i, from.as_ref()?.as_fd()))).collect();
        let mut asked: Vec<PollFd> = open.iter().map(|(_, fd)| PollFd::from_borrowed_fd(*fd, PollFlags::IN)).collect();
        if poll(&mut asked, wait).is_err() {
            return Vec::new();
        }
        open.iter().zip(&asked).filter(|(_, asked)| !asked.revents().is_empty()).map(|((i, _), _)| *i).collect()
    }

    /// A program the command left running may go on printing: closing its
    /// output would end it, so that is read, and not kept, until it ends.
    fn leave(mut self) {
        if !self.open() {
            return;
        }
        let reads = std::thread::Builder::new().name("mandara-drain".into()).stack_size(DRAIN_STACK).spawn(move || {
            while self.open() {
                for i in self.ready(None) {
                    let mut chunk = [0; CHUNK];
                    let read = self.from[i].as_mut().map_or(Ok(0), |from| from.read(&mut chunk));
                    if !read.is_ok_and(|n| n > 0) {
                        self.from[i] = None;
                    }
                }
            }
        });
        if let Err(e) = reads {
            tracing::warn!("reading on: {e}");
        }
    }
}

const DRAIN_STACK: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(20);

    #[test]
    fn a_value_is_text_wherever_it_stands() {
        let evil = r#"it's  "$(echo run)" `echo run` $HOME \ ; echo run"#;
        let says = |template: &str| output(&filled(template, &[("{query}", evil), ("{result}", "unused")]).unwrap(), LIMIT).unwrap();
        for template in [
            "printf %s {query}",
            "printf %s '{query}'",
            "printf %s \"{query}\"",
            "printf '%s' \"$(printf %s \"{query}\")\"",
            "printf '%s' \"$(printf %s {query})\"",
            "printf '%s' \"$(printf '%s' '{query}')\"",
            "printf '%s' \"`printf %s {query}`\"",
            "(printf %s {query})",
            "echo $((1 + 1)) >/dev/null; printf %s {query}",
            "a=1; [ -n {query} ] && printf %s {query}",
        ] {
            assert_eq!(says(template), evil, "{template}");
        }
        assert_eq!(says("printf %s \"got {query}!\""), format!("got {evil}!"));
        assert_eq!(says("printf %s 'got {query}!'"), format!("got {evil}!"));
        assert_eq!(says("printf %s \\'{query}\\'"), format!("'{evil}'"));
        assert!(!filled("echo {query}", &[("{query}", "a"), ("{result}", "b")]).unwrap().contains("result"));
        assert_eq!(filled(" echo a | wc ", &[("{query}", "x")]).as_deref(), Ok("echo a | wc"));
    }

    #[test]
    fn a_value_never_stands_where_a_shell_works_it_out() {
        for template in [
            "echo $(({query} * 2))",
            "echo \"$(( ({query}) * 2 ))\"",
            "echo $[{query}]",
            "(( {query} > 1 )) && echo more",
            "[[ {query} -gt 1 ]] && echo more",
            "[[\t{query} -gt 1 ]] && echo more",
            "[[\n{query} -gt 1 ]] && echo more",
            "a[{query}]=1",
            "a[\"{query}\"]=1; echo $a",
            "echo ${x:-{query}}",
            "echo ${x:-\"{query}\"}",
            "cat <<EOF\n{query}\nEOF",
            "printf %s $'{query}'",
        ] {
            assert!(filled(template, &[("{query}", "a[$(echo run)]")]).is_err(), "{template}");
            assert!(filled(template, &[("{result}", "x")]).is_ok(), "{template}: nothing to fill in");
        }
    }

    #[test]
    fn a_line_and_what_it_starts_read_its_variables() {
        let line = exported([("MANDARA_EVENT", "it's $HOME"), ("MANDARA_LEVEL", "9")]) + "sh -c 'printf \"%s|%s\" \"$MANDARA_EVENT\" \"$MANDARA_LEVEL\"'";
        assert_eq!(output(&line, LIMIT).as_deref(), Ok("it's $HOME|9"));
    }

    #[test]
    fn what_a_command_prints_or_why_it_failed() {
        assert_eq!(output("printf 'one\\ntwo\\n'", LIMIT).as_deref(), Ok("one\ntwo"));
        assert_eq!(output("echo no >&2; exit 3", LIMIT), Err("no".into()));
        assert!(output("exit 3", LIMIT).unwrap_err().contains('3'));
    }

    #[test]
    fn a_command_that_prints_much_still_ends_well() {
        let said = output("head -c 2000000 /dev/zero | tr '\\0' x && echo end >&2", LIMIT).unwrap();
        assert_eq!(said.len(), OUTPUT_MAX);
    }

    #[test]
    fn it_ends_at_its_limit_and_with_all_it_started() {
        let from = Instant::now();
        assert!(output("sleep 30", Duration::from_millis(120)).is_err());
        assert!(from.elapsed() < Duration::from_secs(10));
        // A program left running doesn't keep the answer, nor lose it.
        assert_eq!(output("sleep 2 & echo started", LIMIT).as_deref(), Ok("started"));
        assert!(from.elapsed() < Duration::from_secs(10));
    }
}
