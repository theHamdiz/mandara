//! Jay has no checking mode: `jay config` only writes a first file. Its own
//! parser runs when the compositor starts, and names the line and column of
//! everything it doesn't accept, so the doctor starts Jay for a moment on a
//! private copy of the config: headless, with its own homes, no bus, no
//! programs to find, and `on-startup = "quit"`.
//!
//! Nothing of the person's runs. The settings that start programs as the
//! config loads are left out of the copy, every other action in it that
//! starts one (of a client or window rule, an input device, a shortcut)
//! loses the program's name, a file Jay couldn't read at all is reported without
//! starting it (Jay would fall back to its built-in config, which starts
//! programs), and a compiled `config.so` is never loaded.

use std::ffi::OsString;
use std::io::Read as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use toml_edit::{Document, Item, TableLike, Value};

use super::{CompositorCheck, DiagKind, Diagnostic, Output, ParseContext, PrivateDir, Severity, Stage};
use crate::compositor::Target;
use crate::jay::Access;

pub struct Jay;

/// The note shown with every check.
pub const NOTE: &str = mandara_i18n::tk(
    "Jay settings stay in ~/.config/jay/config.toml. Mandara changes nothing there but Jay's colours, and only after you turn on Jay in App themes. It checks a private copy in a hidden Jay, without the programs it starts.",
);

/// Settings that run something as the config loads.
const RUNS_PROGRAMS: [&str; 6] = [
    "on-startup",
    "on-graphics-initialized",
    "on-idle",
    "status",
    "triggers",
    "env",
];

/// The copy's own first line, so its line numbers are one ahead.
const QUIT: &str = "on-startup = \"quit\"\n";

/// Files next to the config (keymaps) linked into the copy, at most.
const MAX_SIBLINGS: usize = 64;
/// Jay writes one short log per run.
const MAX_LOG_BYTES: u64 = 256 * 1024;
/// The log line that proves the copy was loaded, not Jay's own defaults.
const LOADED: &str = "jay::config::handler] Quitting";
/// The one after Jay turned the whole file down, and before it goes on with
/// its own defaults (which don't quit).
const FELL_BACK: &str = "Using default config instead";
/// What comes before the reason, after the file's name.
const REJECTED: &str = "Error while parsing ";

/// Some editors put this in front of a file. Jay takes it for a part of the
/// first word and drops that setting.
const BYTE_ORDER_MARK: char = '\u{feff}';

impl CompositorCheck for Jay {
    fn target(&self) -> Target {
        Target::Jay
    }
    fn program(&self) -> &'static str {
        "jay"
    }
    fn args(&self, config: &Path) -> Vec<OsString> {
        vec![
            "--config-dir".into(),
            config.into(),
            "run".into(),
            "--backends".into(),
            "headless".into(),
        ]
    }
    fn version_flag(&self) -> &'static str {
        "version"
    }
    fn stage(&self, root: &Path) -> Option<Result<Stage, Vec<Diagnostic>>> {
        Some(stage(root))
    }
    fn collect(&self, stage: &Stage, out: Output) -> Output {
        Output { stdout: String::new(), stderr: stage_log(stage), success: out.success }
    }
    fn given_up(&self, stage: &Stage) -> bool {
        stage_log(stage).contains(FELL_BACK)
    }
    fn clean_raw(&self, text: &str) -> String {
        entries(text).filter(|entry| entry.concerns_config()).map(|entry| entry.text).collect::<Vec<_>>().join("\n")
    }
    fn rejected(&self, out: &Output) -> bool {
        !out.stderr.contains(LOADED)
    }
    fn parse(&self, out: &Output, ctx: &ParseContext) -> Vec<Diagnostic> {
        // What follows that line is about Jay's own defaults.
        let (log, fell_back) = match out.stderr.find(FELL_BACK) {
            Some(at) => (&out.stderr[..at], true),
            None => (out.stderr.as_str(), false),
        };
        if self.rejected(out) && !fell_back {
            return Vec::new();
        }
        let mut found: Vec<Diagnostic> = entries(log)
            .filter(|entry| entry.concerns_config() && !entry.message.is_empty())
            .filter_map(|entry| diagnostic(&entry, &ctx.root))
            .collect();
        let text = super::read_small(&ctx.root).unwrap_or_default();
        if text.starts_with(BYTE_ORDER_MARK) {
            found.insert(0, finding(Severity::Warning, mandara_i18n::t(
                "The file begins with an invisible byte-order mark, so Jay misreads its first line. Save the file as UTF-8 without a byte-order mark.",
            )).at(&ctx.root, 1, Some(1)));
        }
        found.extend(access_note(&crate::jay::access(&text)));
        found.push(note(mandara_i18n::t(NOTE)));
        found
    }
    fn line_key(&self, line: &str) -> Option<String> {
        let key = line.split_once('=')?.0.trim().trim_matches(['"', '\'']);
        (!key.is_empty() && !key.starts_with('#')).then(|| key.to_owned())
    }
}

fn note(message: impl Into<String>) -> Diagnostic {
    finding(Severity::Info, message)
}

/// Something about the person's Jay config, which only they change: no fix
/// is ever offered for it.
fn finding(severity: Severity, message: impl Into<String>) -> Diagnostic {
    let mut found = Diagnostic::new(severity, message);
    found.read_only = true;
    found
}

/// What Jay keeps from Mandara, when the config doesn't grant it.
fn access_note(access: &Access) -> Option<Diagnostic> {
    match access {
        Access::Full => None,
        Access::None => Some(note(mandara_i18n::t(crate::jay::NO_ACCESS))),
        Access::Missing(names) => Some(note(mandara_i18n::tf(
            "Jay's rule for Mandara leaves out: {capabilities}",
            &[("capabilities", &names.join(", "))],
        ))),
    }
}

fn stage(root: &Path) -> Result<Stage, Vec<Diagnostic>> {
    let folder = root.parent().unwrap_or(Path::new("/"));
    if folder.join("config.so").exists() {
        return Err(vec![note(mandara_i18n::t(
            "Jay runs your compiled config.so instead of config.toml, and Mandara doesn't run it to check it.",
        ))]);
    }
    // A file that can't be read is not an empty one.
    let text = match std::fs::read_to_string(root) {
        Ok(text) => text,
        Err(err) => return Err(vec![finding(Severity::Error, format!("{}: {err}", root.display()))]),
    };
    let quiet = quiet(text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(&text), root)?;
    let program = crate::apps::find_program("jay").ok_or_else(Vec::new)?;
    prepare(folder, &quiet, program)
        .map_err(|err| vec![finding(Severity::Error, err.to_string())])
}

fn prepare(folder: &Path, text: &str, program: PathBuf) -> std::io::Result<Stage> {
    let stage = Stage { dir: PrivateDir::new()?, program };
    let config = stage.config();
    for private in ["bin", "config-home", "data", "state", "cache"] {
        std::fs::create_dir(stage.dir.path().join(private))?;
    }
    std::fs::create_dir(&config)?;
    std::fs::write(config.join("config.toml"), text)?;
    // Keymap files are named relative to the config.
    if let Ok(siblings) = std::fs::read_dir(folder) {
        for sibling in siblings.flatten().take(MAX_SIBLINGS) {
            let name = sibling.file_name();
            if name != "config.toml" && name != "config.so" {
                std::os::unix::fs::symlink(sibling.path(), config.join(name))?;
            }
        }
    }
    Ok(stage)
}

/// `text` with [`QUIT`] in front, and [`RUNS_PROGRAMS`] and the names of the
/// other [`programs`] blanked. Every other byte and line stays where it was,
/// so Jay still checks the rules those actions belong to.
fn quiet(text: &str, root: &Path) -> Result<String, Vec<Diagnostic>> {
    let document = Document::parse(text).map_err(|err| {
        let (line, column) = place(text, err.span().map_or(0, |span| span.start));
        vec![
            finding(Severity::Error, err.message().to_owned())
                .at(root, line, Some(column))
                .kind(DiagKind::SyntaxError),
        ]
    })?;
    let mut bytes = text.as_bytes().to_vec();
    let mut blank = |range: Range<usize>| {
        for byte in &mut bytes[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let mut started = Vec::new();
    programs(document.as_table(), &mut started);
    for (value, _) in started {
        blank(inside(text, value));
    }
    for name in RUNS_PROGRAMS {
        if let Some((key, item)) = document.get_key_value(name) {
            for span in spans(key.span(), item) {
                let start = text[..span.start].rfind('\n').map_or(0, |end| end + 1);
                blank(start..span.end);
            }
        }
    }
    let quiet = String::from_utf8(bytes).ok().filter(|quiet| {
        // Whatever shape a setting was written in, it has to be gone.
        Document::parse(quiet.as_str()).is_ok_and(|left| {
            let mut started = Vec::new();
            programs(left.as_table(), &mut started);
            RUNS_PROGRAMS.iter().all(|name| left.get(name).is_none())
                && started.iter().all(|(_, program)| program.trim().is_empty())
        })
    });
    match quiet {
        Some(quiet) => Ok(format!("{QUIT}{quiet}")),
        None => Err(vec![note(mandara_i18n::t(
            "This config starts programs in a way Mandara can't leave out, so it wasn't checked.",
        ))]),
    }
}

/// The programs that actions anywhere in `table` start, with their quoted
/// source: `exec` actions, and the status line one can set. An action may be
/// written inside others, in a list, or under a name in `[actions]`.
fn programs<'a>(table: &'a dyn TableLike, found: &mut Vec<(Range<usize>, &'a str)>) {
    let exec = match table.get("type").and_then(Item::as_str) {
        Some("exec") => table.get("exec"),
        Some("set-status") => table.get("status").and_then(Item::as_table_like).and_then(|status| status.get("exec")),
        _ => None,
    };
    // A name, a list that starts with it, or a table that says how to run it.
    let mut program = |value: Option<&'a Value>| {
        if let Some((value, name)) = value.and_then(|value| Some((value, value.as_str()?))) {
            // Without a place it can't be blanked, and the copy is refused.
            found.push((value.span().unwrap_or_default(), name));
        }
    };
    match exec {
        Some(Item::Value(Value::Array(list))) => program(list.get(0)),
        Some(exec) => match exec.as_table_like() {
            Some(exec) => ["prog", "shell"].into_iter().for_each(|key| program(exec.get(key).and_then(Item::as_value))),
            None => program(exec.as_value()),
        },
        None => {}
    }
    for (_, item) in table.iter() {
        match item {
            Item::Table(table) => programs(table, found),
            Item::ArrayOfTables(tables) => tables.iter().for_each(|table| programs(table, found)),
            Item::Value(value) => programs_in(value, found),
            Item::None => {}
        }
    }
}

fn programs_in<'a>(value: &'a Value, found: &mut Vec<(Range<usize>, &'a str)>) {
    match value {
        Value::Array(list) => list.iter().for_each(|value| programs_in(value, found)),
        Value::InlineTable(table) => programs(table, found),
        _ => {}
    }
}

/// What is between the quotes of a string.
fn inside(text: &str, value: Range<usize>) -> Range<usize> {
    let source = &text[value.clone()];
    let quotes = if source.len() >= 6 && (source.starts_with("\"\"\"") || source.starts_with("'''")) { 3 } else { 1 };
    if source.len() < quotes * 2 { value.start..value.start } else { value.start + quotes..value.end - quotes }
}

/// The source of a setting: its header and every entry below it. An entry
/// outside an inline value always has its line to itself, so the caller
/// widens these to the start of the line (`on-idle.type = …`).
fn spans(key: Option<Range<usize>>, item: &Item) -> Vec<Range<usize>> {
    let below = |table: &toml_edit::Table| -> Vec<Range<usize>> {
        let entries = table.iter().flat_map(|(name, item)| {
            spans(table.key(name).and_then(|key| key.span()), item)
        });
        table.span().into_iter().chain(entries).collect()
    };
    match item {
        Item::ArrayOfTables(tables) => tables.iter().flat_map(below).collect(),
        Item::Table(table) => below(table),
        Item::Value(value) => match (key, value.span()) {
            (Some(key), Some(value)) => std::iter::once(key.start..value.end).collect(),
            _ => Vec::new(),
        },
        Item::None => Vec::new(),
    }
}

/// The 1-based line and column of a byte.
fn place(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..text.floor_char_boundary(at)];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
    (line, column)
}

fn stage_log(stage: &Stage) -> String {
    log(&stage.dir.path().join("data/jay/logs/jay"))
}

fn log(folder: &Path) -> String {
    let mut text = String::new();
    if let Ok(mut files) = std::fs::read_dir(folder)
        && let Some(Ok(file)) = files.next()
        && let Ok(file) = crate::regular::open(&file.path())
    {
        let mut bytes = Vec::new();
        let _ = file.take(MAX_LOG_BYTES).read_to_end(&mut bytes);
        text = String::from_utf8_lossy(&bytes).into_owned();
    }
    text
}

/// One entry of Jay's log: `[time LEVEL module] message`, which may go on
/// over several lines.
struct Entry<'a> {
    level: &'a str,
    module: &'a str,
    message: &'a str,
    text: &'a str,
}

impl Entry<'_> {
    fn concerns_config(&self) -> bool {
        self.module.starts_with("jay_toml_config") && matches!(self.level, "WARN" | "ERROR")
    }
}

fn entries(log: &str) -> impl Iterator<Item = Entry<'_>> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(log.match_indices('\n').map(|(at, _)| at + 1))
        .filter(|at| header(&log[*at..]).is_some())
        .collect();
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([log.len()]).collect();
    starts.into_iter().zip(ends).filter_map(|(start, end)| {
        let text = log[start..end].trim_end();
        let (level, module, message) = header(text)?;
        Some(Entry { level, module, message, text })
    })
}

fn header(text: &str) -> Option<(&str, &str, &str)> {
    let line = text.lines().next()?;
    let (head, _) = line.strip_prefix('[')?.split_once("] ")?;
    let mut words = head.split_whitespace();
    let time = words.next()?;
    let (level, module) = (words.next()?, words.next()?);
    (time.contains('T') && time.ends_with('Z') && words.next().is_none())
        .then(|| (level, module, text[head.len() + 3..].trim()))
}

/// `Could not parse a color: Color must start with `#`: At line 6, column 16:`
/// and the quoted source below it.
fn diagnostic(entry: &Entry, root: &Path) -> Option<Diagnostic> {
    // The copy leaves shortcuts alone, so a config without any is the
    // person's choice, not a problem.
    if entry.message == "Config defines no shortcuts" {
        return None;
    }
    let first = entry.message.lines().next().unwrap_or_default();
    // Named after the private copy: `Error while parsing …/config.toml: …`.
    let whole = first.strip_prefix(REJECTED).and_then(|rest| rest.split_once("/config.toml: "));
    let severity = if entry.level == "ERROR" || whole.is_some() { Severity::Error } else { Severity::Warning };
    let first = whole.map_or(first, |(_, reason)| reason);
    let Some((message, at)) = first.rsplit_once(": At line ") else {
        return Some(finding(severity, first));
    };
    let mut numbers = at.trim_end_matches(':').split(", column ").map(str::parse::<usize>);
    let line = numbers.next()?.ok()?;
    let column = numbers.next().and_then(Result::ok);
    let mut found = finding(severity, message)
        // The copy's own first line isn't in the person's file.
        .at(root, line.saturating_sub(QUIT.matches('\n').count()).max(1), column);
    if let Some(key) = message.strip_prefix("Ignoring unknown key ") {
        found = found.kind(DiagKind::UnknownOption).key(key);
    } else if whole.is_some() {
        found = found.kind(DiagKind::SyntaxError);
    } else if !message.starts_with("Could not parse keysym ") {
        // A shortcut whose keys Jay can't read is not a setting with a
        // wrong value: Jay's own words say it best.
        found = found.kind(DiagKind::InvalidValue);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by Jay 1.15.1 for a private copy of a config with one mistake
    /// of each kind.
    const LOG: &str = include_str!("../../tests/fixtures/doctor/jay/broken.log");

    fn output(log: &str) -> Output {
        Output { stdout: String::new(), stderr: log.into(), success: true }
    }

    fn context(text: &str) -> (tempfile::TempDir, ParseContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        std::fs::write(&root, text).unwrap();
        let ctx = ParseContext::new(Target::Jay, &root);
        (dir, ctx)
    }

    #[test]
    fn jays_own_log_becomes_located_problems() {
        let (_dir, ctx) = context(&crate::jay::client_rule());
        let found = Jay.parse(&output(LOG), &ctx);
        let seen: Vec<(Option<usize>, DiagKind, Option<&str>)> =
            found.iter().map(|d| (d.line, d.kind, d.key.as_deref())).collect();
        assert_eq!(
            seen,
            [
                (Some(9), DiagKind::Other, None),
                (Some(10), DiagKind::InvalidValue, None),
                (Some(11), DiagKind::InvalidValue, None),
                (Some(5), DiagKind::InvalidValue, None),
                (Some(4), DiagKind::UnknownOption, Some("border-widht")),
                (Some(15), DiagKind::InvalidValue, None),
                (Some(1), DiagKind::UnknownOption, Some("bogus-key")),
                (None, DiagKind::Other, None),
            ]
        );
        assert_eq!(found[3].message, "Could not parse a color: Color must start with `#`");
        assert_eq!(found[3].column, Some(16));
        assert!(found[..7].iter().all(|d| d.severity == Severity::Warning));
        assert!(found[7].read_only && found[7].severity == Severity::Info);
        assert!(!Jay.rejected(&output(LOG)));
        assert!(!Jay.clean_raw(LOG).contains("udmabuf"), "the machine's own log lines stay out");
        assert!(Jay.clean_raw(LOG).contains("border-widht"));
    }

    /// Mandara never writes Jay's config, so nothing found there gets a fix.
    #[test]
    fn nothing_in_a_jay_config_is_offered_a_fix() {
        let (_dir, ctx) = context(&crate::jay::client_rule());
        let warnings = Jay.parse(&output(LOG), &ctx);
        let errors = Jay.parse(&output(&LOG.replace("WARN ", "ERROR")), &ctx);
        assert!(errors.iter().any(|d| d.severity == Severity::Error));
        let syntax = quiet("a = 1\nb = = 2\n", &ctx.root).unwrap_err();
        for found in [warnings, errors, syntax] {
            assert!(found.iter().all(|d| d.read_only), "{found:#?}");
            let found = super::super::finish(Target::Jay, found, &ctx, &Jay);
            assert!(!found.is_empty());
            assert!(found.iter().all(|d| super::super::fixes_for(Target::Jay, d).is_empty()));
        }
    }

    #[test]
    fn a_run_that_never_loaded_the_copy_is_no_verdict() {
        let (_dir, ctx) = context("");
        let log = LOG.replace("Quitting", "Starting");
        assert!(Jay.rejected(&output(&log)));
        assert!(Jay.parse(&output(&log), &ctx).is_empty());
    }

    /// Jay turned the whole file down: its reason is the finding, and what it
    /// then says about its own defaults isn't.
    #[test]
    fn a_config_jay_turns_down_is_an_error_at_its_line() {
        let (_dir, ctx) = context("a = 1\na = 2\n");
        let log = "[2026-12-24T10:10:56.799Z WARN  jay_toml_config] Error while parsing /tmp/x/config/config.toml: Duplicate key: At line 3, column 1:\n a = 2\n[2026-12-24T10:10:56.800Z WARN  jay_toml_config] Using default config instead\n[2026-12-24T10:10:56.801Z WARN  jay_toml_config] Something about the defaults\n";
        let found = Jay.parse(&output(log), &ctx);
        assert_eq!(found[0].message, "Duplicate key");
        assert_eq!((found[0].severity, found[0].line, found[0].kind), (Severity::Error, Some(2), DiagKind::SyntaxError));
        assert!(found[1..].iter().all(|d| d.severity == Severity::Info), "{found:#?}");
    }

    #[test]
    fn a_byte_order_mark_is_named_and_kept_out_of_the_copy() {
        let marked = "\u{feff}show-bar = false\non-startup = 'quit'\n";
        let (_dir, ctx) = context(marked);
        let found = Jay.parse(&output("[2026-12-24T10:10:56.799Z INFO  jay::config::handler] Quitting\n"), &ctx);
        assert_eq!((found[0].severity, found[0].line), (Severity::Warning, Some(1)));
        let copy = quiet(marked.strip_prefix(BYTE_ORDER_MARK).unwrap(), &ctx.root).unwrap();
        assert!(copy.starts_with(&format!("{QUIT}show-bar = false\n")) && !copy.contains(BYTE_ORDER_MARK));
        assert!(!copy[QUIT.len()..].contains("on-startup"));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        std::fs::write(&root, b"a = '\xff'\n").unwrap();
        let Err(found) = stage(&root) else { panic!("not staged") };
        assert_eq!((found.len(), found[0].severity), (1, Severity::Error));
    }

    #[test]
    fn the_missing_grant_is_a_note_not_a_problem() {
        let log = "[2026-12-24T10:10:56.799Z INFO  jay::config::handler] Quitting\n";
        let (_dir, ctx) = context("[shortcuts]\nalt-q = 'quit'\n");
        let found = Jay.parse(&output(log), &ctx);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|d| d.severity == Severity::Info && d.read_only));
    }

    #[test]
    fn everything_that_runs_a_program_is_blanked_in_place() {
        let text = "# mine\non-startup = { type = 'exec', exec = 'touch' }\non-graphics-initialized = [\n  { type = 'exec', exec = 'mako' },\n]\non-idle.type = 'exec'\non-idle.exec = 'swaylock'\nshow-bar = false\n[status]\nexec = 'i3status'\n[env]\nA = 'b'\n[theme]\nborder-width = 3 # keep\n[[triggers]]\nx = 1\n[[triggers]]\nx = 2\n";
        let quiet = quiet(text, Path::new("/c/config.toml")).unwrap();
        let body = quiet.strip_prefix(QUIT).unwrap();
        assert_eq!(body.lines().count(), text.lines().count());
        for gone in ["touch", "mako", "swaylock", "i3status", "[env]", "triggers"] {
            assert!(!body.contains(gone), "{gone}: {body}");
        }
        assert_eq!(body.lines().nth(7), Some("show-bar = false"));
        assert_eq!(body.lines().nth(13), Some("border-width = 3 # keep"));
        let loaded: toml::Table = toml::from_str(&quiet).unwrap();
        assert_eq!(loaded["on-startup"].as_str(), Some("quit"));
    }

    /// Actions outside those settings keep their shape, so Jay still checks
    /// them, but no longer name a program.
    #[test]
    fn every_other_action_loses_the_name_of_its_program() {
        let text = r#"
[shortcuts]
alt-q = "quit"
alt-a = { type = "exec", exec = "gone-a" }
alt-b = [ "none", { type = "exec", exec = ["gone-b", "stays-b"] } ]
alt-c = { type = "multi", actions = [ { type = "exec", exec = { prog = 'gone-c', args = ["stays-c"] } } ] }
alt-d = { type = "set-status", status = { format = "i3bar", exec = "gone-d" } }
[actions]
exec = "close"
mine = { type = "define-action", name = "x", action = { type = "exec", exec = { shell = """
gone-e
gone-é""" } } }
[[clients]]
match.comm = "stays-f"
action.type = "exec"
action.exec.prog = "gone-f"
[[windows]]
bogus-key = 1
[windows.action]
type = "\u0065xec"
exec = "gone-g"
[[inputs]]
match.name = "lid"
on-lid-closed = { type = "exec", exec = "gone-h" }
"#;
        let quiet = quiet(text, Path::new("/c/config.toml")).unwrap();
        let body = quiet.strip_prefix(QUIT).unwrap();
        assert!(!body.contains("gone"), "{body}");
        assert_eq!(body.len(), text.len());
        for (new, old) in body.lines().zip(text.lines()) {
            assert!(new == old || old.contains("gone"), "{old} became {new}");
        }
        for stays in ["stays-b", "stays-c", "stays-f", "bogus-key", "exec = \"close\""] {
            assert!(body.contains(stays), "{stays}: {body}");
        }
    }

    #[test]
    fn a_file_jay_cannot_read_is_reported_without_starting_it() {
        let found = quiet("a = 1\nb = = 2\n", Path::new("/c/config.toml")).unwrap_err().remove(0);
        assert_eq!((found.kind, found.line), (DiagKind::SyntaxError, Some(2)));
        assert_eq!(found.severity, Severity::Error);
    }

    #[test]
    fn a_compiled_config_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        std::fs::write(dir.path().join("config.so"), "").unwrap();
        let Err(found) = stage(&dir.path().join("config.toml")) else {
            panic!("a compiled config must not be staged");
        };
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].severity, Severity::Info);
    }

    /// Jay stays up on its own defaults after it turned the config down. Its
    /// log says so, and the check ends there instead of at its time limit.
    #[test]
    fn a_check_ends_once_jay_goes_on_without_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let stage = prepare(dir.path(), "show-bar = false\n", "/nonexistent/jay".into()).unwrap();
        let logs = stage.dir.path().join("data/jay/logs/jay");
        assert!(!Jay.given_up(&stage), "nothing is logged yet");
        std::fs::create_dir_all(&logs).unwrap();
        let written = LOG.replace(LOADED, "");
        std::fs::write(logs.join("1.log"), &written).unwrap();
        assert!(!Jay.given_up(&stage), "mistakes it goes on with");
        let script = format!("sleep 0.1; echo '{FELL_BACK}' >> {}/1.log; sleep 30", logs.display());
        let argv = ["sh", "-c", &script].map(OsString::from);
        let env = super::super::CheckEnv { timeout: std::time::Duration::from_secs(20), ..Default::default() };
        let start = std::time::Instant::now();
        let ran = super::super::run(&argv, dir.path(), &env, &[], &|| Jay.given_up(&stage));
        assert!(matches!(ran, Err(super::super::RunError::TimedOut)));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        assert!(Jay.given_up(&stage));
    }

    /// The real thing: `jay` on `PATH`, in a container or sandbox of its own.
    #[test]
    #[ignore = "requires Jay"]
    fn the_real_jay_accepts_what_mandara_shows_and_places_mistakes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        let marker = dir.path().join("ran");
        let good = format!(
            "{}\non-graphics-initialized = [\n    {},\n    {{ type = \"exec\", exec = [\"touch\", \"{}\"] }},\n]\n\n[shortcuts]\nalt-q = \"quit\"\n\n{}",
            crate::jay::HIDE_BAR,
            crate::jay::start_entry("/usr/bin/mandara"),
            marker.display(),
            crate::jay::client_rule()
        );
        std::fs::write(&root, &good).unwrap();
        let report = super::super::check_with(Target::Jay, &root, &Default::default());
        assert_eq!(report.status, super::super::CheckerStatus::Ran, "{report:?}");
        assert_eq!(report.problems(), 0, "{report:#?}");
        assert!(report.version.is_some());
        std::fs::write(&root, format!("{good}\n[theme]\nborder-color = \"nope\"\n")).unwrap();
        let report = super::super::check_with(Target::Jay, &root, &Default::default());
        assert_eq!(report.problems(), 1, "{report:#?}");
        assert_eq!(report.diagnostics[0].text.as_deref(), Some("border-color = \"nope\""));
        assert!(!marker.exists(), "nothing of the person's was started");
    }

    /// Rules, input devices and shortcuts are checked whole, and what they
    /// would start isn't, by full path or through a shell either.
    #[test]
    #[ignore = "requires Jay"]
    fn the_real_jay_checks_actions_without_running_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        let marker = dir.path().join("ran");
        let touch = format!("exec = [\"/usr/bin/touch\", \"{}\"]", marker.display());
        let shell = format!("exec = {{ shell = \"/usr/bin/touch {}\" }}", marker.display());
        let good = format!(
            "[shortcuts]\nalt-q = \"quit\"\nalt-s = {{ type = \"exec\", {shell} }}\n[[clients]]\naction = {{ type = \"exec\", {touch} }}\n[[clients]]\naction = {{ type = \"exec\", {shell} }}\n[[windows]]\naction = {{ type = \"exec\", {touch} }}\n[[inputs]]\nmatch.is-keyboard = true\non-lid-closed = {{ type = \"exec\", {touch} }}\n"
        );
        std::fs::write(&root, &good).unwrap();
        let report = super::super::check_with(Target::Jay, &root, &Default::default());
        assert_eq!((&report.status, report.problems()), (&super::super::CheckerStatus::Ran, 0), "{report:#?}");
        // One mistake in each: beside the action, and in the action itself.
        let broken = good
            .replace("[[windows]]\n", "[[windows]]\nbogus-window = 1\n")
            .replace("match.is-keyboard = true\n", "match.is-keyboard = true\nbogus-input = 1\n")
            .replacen("[[clients]]\n", "[[clients]]\nbogus-client = 1\n", 1)
            + "[[clients]]\naction = { type = \"exec\", exec = [] }\n";
        std::fs::write(&root, &broken).unwrap();
        let report = super::super::check_with(Target::Jay, &root, &Default::default());
        eprintln!("{report:#?}");
        let lines: Vec<&str> = report.diagnostics.iter().filter_map(|d| d.text.as_deref()).collect();
        for mistake in ["bogus-client = 1", "bogus-window = 1", "bogus-input = 1", "action = { type = \"exec\", exec = [] }"] {
            assert!(lines.contains(&mistake), "{mistake}: {lines:#?}");
        }
        assert_eq!(report.problems(), 4, "{report:#?}");
        assert!(!marker.exists(), "nothing of the person's was started");
    }

    /// Followed to the letter, the hints leave a config Jay takes whole,
    /// however it was written before.
    #[test]
    #[ignore = "requires Jay"]
    fn the_real_jay_takes_every_config_that_followed_the_hints() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        for text in [
            "",
            "on-graphics-initialized = \"none\"\nshow-bar = true\nclients = []\n",
            "on-graphics-initialized = [ { type = \"exec\", exec = \"foot\" } ]\nclients = [ { match.comm = \"foot\", capabilities = [\"layer-shell\"] } ]\n",
            "on-graphics-initialized.type = \"exec\"\non-graphics-initialized.exec.prog = \"foot\"\n",
            "[on-graphics-initialized]\ntype = \"exec\"\nexec = \"foot\"\n[clients]\nmatch.comm = \"foot\"\ncapabilities = [\"layer-shell\"]\n",
            "show-bar = true\n[[on-graphics-initialized]]\ntype = \"exec\"\nexec = \"foot\"\n[[clients]]\nmatch.comm = \"foot\"\ncapabilities = [\"layer-shell\"]\n",
        ] {
            let done = crate::jay::tests::follow_all(&format!("{text}[shortcuts]\nalt-q = \"quit\"\n"));
            std::fs::write(&root, &done).unwrap();
            let report = super::super::check_with(Target::Jay, &root, &Default::default());
            assert_eq!((&report.status, report.problems()), (&super::super::CheckerStatus::Ran, 0), "{done}\n{report:#?}");
            assert!(crate::jay::starts_mandara(&done) && crate::jay::access(&done) == Access::Full, "{done}");
        }
    }

    /// A file Jay turns down whole ends the check at once, with its reason.
    #[test]
    #[ignore = "requires Jay"]
    fn the_real_jay_says_at_once_why_it_turns_a_config_down() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("config.toml");
        for (text, line) in [
            ("show-bar = false\nshortcuts = 3\n", 2),
            ("show-bar = false\nshow-bar = true\n", 2),
            ("show-bar = false\n\n[shortcuts\nalt-q = \"quit\"\n", 3),
        ] {
            std::fs::write(&root, text).unwrap();
            let started = std::time::Instant::now();
            let report = super::super::check_with(Target::Jay, &root, &Default::default());
            eprintln!("{text:?}: {:?} {report:#?}", started.elapsed());
            assert!(started.elapsed() < std::time::Duration::from_secs(5), "it ran into the timeout");
            assert_eq!(report.status, super::super::CheckerStatus::Ran);
            assert_eq!(report.problems(), 1);
            assert_eq!((report.diagnostics[0].severity, report.diagnostics[0].line), (Severity::Error, Some(line)));
        }
    }
}
