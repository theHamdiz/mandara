//! `mandara setup`: compositor integration from the command line — the
//! drop-in, the single include line, conflict detection / retirement and the
//! Config doctor, every change checked with the compositor's own checker and
//! rolled back when it makes the config worse.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use anyhow::Result;
use mandara_config::compositor::{Emitted, Target, install_include, user_autostarts};
use mandara_config::conflicts;
use mandara_config::doctor::{self, CheckEnv, CheckerStatus, Report, fix as dfix, state};
use mandara_config::paths;

use crate::ipc;
mod mango;

/// `mandara setup --check` exit code when conflicts were found (scripts and
/// `mandara install` test for it).
pub const EXIT_CONFLICTS: i32 = 10;
/// `mandara setup --check` exit code when the compositor reports errors in
/// the config (and there are no conflicts).
pub const EXIT_CONFIG_ERRORS: i32 = 11;
/// A required library is unavailable; no configuration was inspected or changed.
pub const EXIT_PREREQUISITE: i32 = 12;
/// The requested compositor could not pass its availability check.
pub const EXIT_AVAILABILITY: i32 = 13;

pub struct Options {
    pub autostart: bool,
    pub compositor: Option<String>,
    pub check: bool,
    pub fix_conflicts: bool,
    pub restore: Option<String>,
    pub fix: Vec<String>,
}

/// Whether `program` is installed (on `PATH`).
fn installed(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// The program that says `target` is installed. Another program is called
/// `scroll` too, so its message tool speaks for it.
fn own_program(target: Target) -> &'static str {
    if target == Target::Scroll { "scrollmsg" } else { target.id() }
}

/// What `mandara setup --compositor kwin` says about starting with Plasma:
/// KWin has no drop-in, so without `--autostart` Mandara writes nothing and
/// Plasma never starts it.
fn kwin_autostart_note(autostart: bool) -> Option<String> {
    (!autostart).then(|| mandara_i18n::t("KWin: Mandara doesn’t start with Plasma yet. Run `mandara setup --compositor kwin --autostart` to add its startup entry, or start `mandara` yourself after logging in.").to_string())
}

fn setup_targets(compositor: Option<&str>) -> Result<Vec<Target>> {
    let targets = match compositor {
        Some(name) => vec![Target::parse(name).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown compositor {name:?} ({})",
                Target::ALL.map(Target::id).join(", ")
            )
        })?],
        None => match mandara_compositor::detect() {
            Some(kind) => vec![kind.target()],
            // Sway and scroll run their system-wide config until the user
            // has one.
            None => Target::ALL
                .into_iter()
                .filter(|t| {
                    t.user_config().exists()
                        || mandara_config::compositor::system_config(*t).is_some_and(|config| {
                            std::path::Path::new(config).exists() && installed(own_program(*t))
                        })
                })
                .collect(),
        },
    };
    Ok(targets)
}

pub fn setup(o: Options) -> Result<()> {
    let restore_only =
        o.restore.is_some() && !o.autostart && !o.check && !o.fix_conflicts && o.fix.is_empty();
    let mut targets = setup_targets(o.compositor.as_deref())?;
    // Without an explicit or running compositor, a restored file can create
    // another target. Check prerequisites before a combined restore/check.
    let uncertain_restore =
        o.restore.is_some() && o.compositor.is_none() && mandara_compositor::detect().is_none();
    if !restore_only
        && (uncertain_restore || targets.iter().any(|target| !target.self_configured()))
        && !mandara_config::mango_keys::is_available()
    {
        eprintln!(
            "{}",
            mandara_i18n::t(
                "Install libxkbcommon before checking or changing compositor shortcuts."
            )
        );
        std::process::exit(EXIT_PREREQUISITE);
    }

    if let Some(which) = &o.restore {
        let backup = if which == "latest" {
            conflicts::backups().into_iter().next().ok_or_else(|| {
                anyhow::anyhow!(
                    "no retire backups in {}",
                    conflicts::backups_root().display()
                )
            })?
        } else {
            PathBuf::from(which)
        };
        // Doctor backups and retire backups share the manifest format; a
        // doctor backup may also record a file that didn't exist.
        let restored = if backup.starts_with(dfix::backups_root()) {
            dfix::restore(&backup)?
        } else {
            conflicts::restore(&backup)?
        };
        for f in restored {
            println!("restored {}", f.display());
        }
    }
    if restore_only {
        if std::env::var_os("MANDARA_NO_IPC").is_none() {
            let _ = ipc::send(
                &paths::ipc_socket(),
                &["compositor".to_string(), "reload".to_string()],
            );
        }
        return Ok(());
    }
    if o.restore.is_some() {
        targets = setup_targets(o.compositor.as_deref())?;
    }
    if targets.is_empty() {
        println!(
            "No {} config found — start your compositor once, then run `mandara setup` again.",
            Target::ALL.map(Target::name).join(", ")
        );
        return Ok(());
    }
    let mut store = mandara_config::ConfigStore::open_default()?;
    if o.autostart && !o.check && !store.get().compositor.autostart {
        store.update(|c| c.compositor.autostart = true);
        store.flush()?;
    }
    let mut cfg = store.snapshot();
    let mut total_conflicts = 0;
    let mut config_errors = 0;
    let mut unavailable = false;
    // `--fix` ids that matched a problem of some compositor.
    let mut fixed_ids: Vec<String> = Vec::new();
    for target in targets {
        if target == Target::KWin {
            // The `kwin` package alone has no login session to pick.
            if let Some(hint) = mandara_install::plasma::missing_session_hint_here() {
                println!("{hint}");
            }
            if o.check {
                println!(
                    "{}",
                    mandara_i18n::t(
                        "Mandara uses native Plasma protocols; KWin’s configuration stays unchanged"
                    )
                );
                let report = doctor::check(target);
                print_report(&report);
                unavailable |= report.errors() > 0 || report.status != CheckerStatus::Ran;
            } else {
                if let Some(path) = mandara_config::kwin::sync_autostart(
                    cfg.compositor.autostart,
                    &mandara_config::paths::self_exe(),
                )? {
                    println!(
                        "{}",
                        mandara_i18n::tf(
                            "KWin: startup entry {path}",
                            &[("path", &path.display())]
                        )
                    );
                }
                if let Some(note) = kwin_autostart_note(cfg.compositor.autostart) {
                    println!("{note}");
                }
            }
            continue;
        }
        if matches!(
            target,
            Target::Aqueous
                | Target::Labwc
                | Target::Cosmic
                | Target::Drift
                | Target::Jay
                | Target::Pinnacle
                | Target::Zoolander
                | Target::Dwl
        ) {
            // No drop-in, no include line, no startup entry: these read only
            // their own settings, and Mandara follows them over their socket
            // (Aqueous, DriftWM, Pinnacle, Zoolander), Wayland protocols (labwc,
            // COSMIC, Jay, dwl) or the status dwl writes to what it starts.
            if let Some(note) = target.settings_elsewhere() {
                println!("{}", mandara_i18n::t(note));
            }
            // Studio and the docs send people here for these lines, so they
            // show whether or not autostart is on.
            if target == Target::Jay && !o.check {
                print!("{}", jay_hint(&target.user_config()));
            } else if target == Target::Pinnacle && !o.check {
                print!("{}", pinnacle_hint());
            } else if target == Target::Zoolander && !o.check {
                print!("{}", zoolander_hint());
            } else if target == Target::Dwl && !o.check {
                print!("{}", dwl_hint());
            } else if cfg.compositor.autostart && !o.check {
                let command = mandara_config::compositor::shell_quote(
                    &mandara_config::paths::self_exe().display().to_string(),
                );
                let hint = match target {
                    Target::Labwc => mandara_i18n::tf(
                        "To start Mandara with labwc, add the line “{command} &” to ~/.config/labwc/autostart.",
                        &[("command", &command)],
                    ),
                    Target::Cosmic => mandara_i18n::tf(
                        "To start Mandara with COSMIC, add {command} in COSMIC Settings → Applications → Startup applications.",
                        &[("command", &command)],
                    ),
                    Target::Drift => mandara_i18n::tf(
                        "To start Mandara with DriftWM, add {command} to autostart in ~/.config/driftwm/config.toml.",
                        &[("command", &command)],
                    ),
                    _ => mandara_i18n::tf(
                        "To start Mandara with Aqueous, add {command} to Aqueous's own startup settings.",
                        &[("command", &command)],
                    ),
                };
                println!("{hint}");
            }
            if o.check {
                let report = doctor::check(target);
                print_report(&report);
                unavailable |= report.errors() > 0 || report.status != CheckerStatus::Ran;
            }
            continue;
        }
        // Sway (and scroll) without a config of its own runs the system one:
        // the user's starts as a copy of it (their documented first step), so
        // the include line has somewhere to go and the defaults stay.
        if target == Target::Mango {
            mango::check_path()?;
            if !o.check && o.fix.is_empty() {
                mandara_config::compositor::seed_mango_user_config()?;
            }
        }
        if let Some(system) = mandara_config::compositor::system_config(target)
            && !o.check
            && o.fix.is_empty()
            && mandara_config::compositor::seed_sway_user_config(target)?
        {
            println!(
                "{}: started {} as a copy of {system}",
                target.name(),
                target.user_config().display(),
            );
        }
        let has_config = target.user_config().exists();
        if target == Target::Mango && !has_config && !o.check {
            anyhow::bail!(
                "{}",
                mandara_i18n::tf(
                    "No compositor configuration was found at {path}.",
                    &[("path", &target.user_config().display())]
                )
            );
        }
        let env = CheckEnv::default();
        // The config as the compositor reads it before Mandara touches it.
        let before = doctor::check(target);
        // The last drop-in written (its skipped binds are reported).
        let last: RefCell<Option<(PathBuf, Emitted)>> = RefCell::new(None);
        let effective = cfg.effective_compositor().into_owned();
        let write = || -> Result<()> {
            let written = mandara_compositor::backend::write_dropin(
                target,
                &effective,
                None,
                mandara_config::compositor::installed_version(target),
            )?;
            *last.borrow_mut() = Some(written);
            Ok(())
        };
        let mut report = before.clone();
        if !o.check && o.fix.is_empty() {
            if !has_config {
                write()?;
                let path = last
                    .borrow()
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .unwrap_or_else(|| target.generated_file());
                println!(
                    "{target:?}: drop-in {} · {} doesn't exist yet — add this line to your config: {}",
                    path.display(),
                    target.user_config().display(),
                    target.include_line()
                );
                continue;
            }
            let guarded = dfix::guarded_write(&before, &env, &write)?;
            for option in &guarded.left_out {
                println!(
                    "  note: {} {} rejects `{option}`, so Mandara leaves it out for this version",
                    target.name(),
                    guarded.after.version.as_deref().unwrap_or("?")
                );
            }
            if guarded.rolled_back {
                println!(
                    "{target:?}: the new drop-in made {} reject your config, so the previous one was kept:",
                    target.name()
                );
                print_report(&guarded.after);
                config_errors += guarded.after.errors();
                state::record(guarded.after);
                continue;
            }
            report = guarded.after;
            if target == Target::River {
                // River's init is a program Mandara never edits: the shell
                // sends the settings over river-control when it runs.
                let path = last
                    .borrow()
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .unwrap_or_else(|| target.generated_file());
                println!(
                    "River: settings recorded in {}; the shell sends them to River when it starts and on every change",
                    path.display()
                );
                if !mandara_config::compositor::include_installed(target) {
                    println!(
                        "  to start Mandara with River, add this line to {}: {}",
                        target.user_config().display(),
                        target.include_line()
                    );
                }
                for note in last
                    .borrow()
                    .as_ref()
                    .map(|(_, e)| e.skipped.clone())
                    .unwrap_or_default()
                {
                    println!("  note: {note}");
                }
            } else {
                let user_before = std::fs::read_to_string(target.user_config())?;
                let added = install_include(target)?;
                if added {
                    let after = doctor::check(target);
                    if dfix::is_worse(&report, &after) {
                        // Our include made it worse: undo exactly that.
                        mandara_config::write_atomic(
                            &target.user_config(),
                            user_before.as_bytes(),
                        )?;
                        println!(
                            "{target:?}: {} rejects the config with Mandara's include, so it was removed again:",
                            target.name()
                        );
                        print_report(&after);
                        config_errors += after.errors();
                        continue;
                    }
                    report = after;
                }
                let path = last
                    .borrow()
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .unwrap_or_else(|| target.generated_file());
                println!(
                    "{target:?}: drop-in {} · include {} {}",
                    path.display(),
                    if added { "added to" } else { "already in" },
                    target.user_config().display()
                );
                if cfg.compositor.autostart {
                    println!(
                        "  autostart: {}",
                        if user_autostarts(target) {
                            "your config already starts Mandara"
                        } else {
                            "on (from the drop-in)"
                        }
                    );
                }
                for note in last
                    .borrow()
                    .as_ref()
                    .map(|(_, e)| e.skipped.clone())
                    .unwrap_or_default()
                {
                    println!("  note: {note}");
                }
            }
        }
        if !has_config {
            print_report(&report);
            config_errors += 1;
            continue;
        }
        // Fixes asked for by id, bottom of each file first: a removed line
        // never shifts the lines of the fixes still to come.
        let mut wanted: Vec<(doctor::Diagnostic, dfix::Fix)> = Vec::new();
        for spec in &o.fix {
            let Some((id, action)) = spec.split_once('=') else {
                anyhow::bail!("--fix takes ID=comment, ID=remove or ID=regenerate, not {spec:?}");
            };
            let Some(action) = dfix::Fix::parse(action) else {
                anyhow::bail!("unknown fix {action:?} (comment, remove or regenerate)")
            };
            if let Some(d) = report.find(id) {
                fixed_ids.push(id.to_string());
                wanted.push((d.clone(), action));
            }
        }
        wanted.sort_by(|(a, _), (b, _)| (&b.file, b.line).cmp(&(&a.file, a.line)));
        for (d, action) in wanted {
            // The same problem in the latest check (its id is stable while
            // the lines above it are).
            let Some(id) = report
                .diagnostics
                .iter()
                .find(|x| x.file == d.file && x.line == d.line && x.message == d.message)
                .map(|x| x.id.clone())
            else {
                println!("  {}: already gone", d.id);
                continue;
            };
            let outcome = dfix::apply(&report, &id, action, &env, &write)?;
            let backup = outcome
                .backup
                .as_ref()
                .map(|b| b.display().to_string())
                .unwrap_or_default();
            if outcome.rolled_back {
                println!(
                    "  {id}: {} made the config worse, so it was undone (backup {backup})",
                    action.id()
                );
            } else {
                println!(
                    "  {id}: {}{} · backup {backup} · undo: mandara setup --restore {backup}",
                    action.id(),
                    if outcome.resolved {
                        " — fixed"
                    } else {
                        " — the problem is still reported"
                    }
                );
            }
            report = outcome.after;
        }
        let report = state::record(report);
        print_report(&report);
        config_errors += report.errors();
        if o.check
            && target == Target::Mango
            && cfg.compositor.autostart
            && !user_autostarts(target)
            && (!mandara_config::compositor::include_installed(target)
                || !mandara_config::keybinds::read_source(&target.generated_file())
                    .is_ok_and(|text| mandara_config::compositor::starts_mandara(&text)))
        {
            println!(
                "{}",
                mandara_i18n::t(
                    "Autostart is enabled but its generated configuration is not connected. Run `mandara setup` to repair it."
                )
            );
            config_errors += 1;
        }
        let found = conflicts::scan(target, &cfg.compositor);
        let fixable: Vec<conflicts::Conflict> =
            found.iter().filter(|c| c.is_conflict()).cloned().collect();
        total_conflicts += fixable.len();
        for c in &found {
            println!(
                "  {} {}:{} — {}",
                if c.is_conflict() {
                    "conflict:"
                } else {
                    "note:"
                },
                c.file.display(),
                c.lines[0] + 1,
                c.summary()
            );
            println!("      {}", c.text);
        }
        if o.fix_conflicts && !o.check && !fixable.is_empty() && target == Target::River {
            // River's init is a program Mandara never edits.
            println!(
                "  River: Mandara doesn't edit {}; remove or comment the lines above yourself",
                target.user_config().display()
            );
        } else if o.fix_conflicts && !o.check && !fixable.is_empty() {
            let backup = conflicts::retire(target, &fixable)?;
            let after = doctor::check(target);
            if dfix::is_worse(&report, &after) {
                conflicts::restore(&backup)?;
                println!(
                    "  {} rejected the result, so nothing was changed:",
                    target.name()
                );
                print_report(&after);
            } else {
                // Keys an old tool used now open its Mandara equivalent.
                let takeovers = conflicts::takeover_keybinds(&fixable);
                if !takeovers.is_empty() {
                    store.update(|c| {
                        for k in takeovers {
                            if !c.compositor.keybinds.iter().any(|x| x.chord() == k.chord()) {
                                c.compositor.keybinds.push(k);
                            }
                        }
                    });
                    store.flush()?;
                    cfg = store.snapshot();
                }
                // Freed chords: regenerate so Mandara's binds take them.
                mandara_compositor::backend::write_dropin(
                    target,
                    &cfg.effective_compositor(),
                    None,
                    mandara_config::compositor::installed_version(target),
                )?;
                total_conflicts -= fixable.len();
                let checked = match &after.status {
                    CheckerStatus::Ran => format!(", checked with {}", target.name()),
                    _ => String::new(),
                };
                println!(
                    "  retired {} {}{checked} · backup {} · undo: mandara setup --restore {}",
                    fixable.len(),
                    if fixable.len() == 1 { "line" } else { "lines" },
                    backup.display(),
                    backup.display()
                );
            }
        } else if !fixable.is_empty() && !o.check {
            println!(
                "  run `mandara setup --fix-conflicts` to retire them (backed up, validated, reversible)"
            );
        }
        if !o.check && std::env::var_os("MANDARA_NO_IPC").is_none() {
            // Ask a running shell to reload the compositor with the new files.
            let _ = ipc::send(
                &paths::ipc_socket(),
                &["compositor".to_string(), "reload".to_string()],
            );
        }
    }
    for spec in &o.fix {
        let id = spec.split_once('=').map_or(spec.as_str(), |(id, _)| id);
        if !fixed_ids.iter().any(|f| f == id) {
            println!(
                "no problem {id} in the current check — run `mandara setup --check` for the current ids"
            );
        }
    }
    if o.check && unavailable {
        std::process::exit(EXIT_AVAILABILITY);
    }
    if o.check && total_conflicts > 0 {
        std::process::exit(EXIT_CONFLICTS);
    }
    if o.check && config_errors > 0 {
        std::process::exit(EXIT_CONFIG_ERRORS);
    }
    Ok(())
}

/// Whether a finding only says something, about no file in particular.
fn is_note(d: &doctor::Diagnostic) -> bool {
    d.severity == doctor::Severity::Info && d.file.is_none()
}

/// The Config doctor's findings for a terminal: grouped by file, each with
/// its line, explanation and the commands that fix it.
fn print_report(report: &Report) {
    print!("{}", report_text(report));
}

fn report_text(report: &Report) -> String {
    let mut out = String::new();
    // Writing to a string never fails.
    let _ = write_report(&mut out, report);
    out
}

fn write_report(out: &mut String, report: &Report) -> std::fmt::Result {
    use std::fmt::Write as _;
    let name = report.target.name();
    let version = report
        .version
        .as_deref()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    match &report.status {
        CheckerStatus::NoConfig => {
            writeln!(
                out,
                "{}",
                mandara_i18n::tf(
                    "No compositor configuration was found at {path}.",
                    &[("path", &report.root.display())]
                )
            )?;
            return Ok(());
        }
        CheckerStatus::NotInstalled => {
            writeln!(
                out,
                "  config doctor: {name}'s checker isn't installed here, so the config wasn't checked"
            )?;
            return Ok(());
        }
        CheckerStatus::TimedOut => {
            writeln!(
                out,
                "  config doctor: `{}` didn't finish in time; the config wasn't checked",
                report.checker
            )?;
            return Ok(());
        }
        CheckerStatus::Failed(e) => {
            writeln!(out, "  config doctor: `{}` couldn't run: {e}", report.checker)?;
            return Ok(());
        }
        CheckerStatus::Ran => {}
    }
    if report.diagnostics.is_empty() {
        writeln!(out, "  config doctor: all good — {name}{version} accepts the config")?;
        return Ok(());
    }
    // A compositor without a checker of its own only explains itself: a
    // sentence, not a problem with a file.
    for note in report.diagnostics.iter().filter(|d| is_note(d)) {
        writeln!(out, "  config doctor: {}", note.message)?;
    }
    if report.diagnostics.iter().all(is_note) {
        return Ok(());
    }
    let unverified = if report.verified_parser {
        ""
    } else {
        " (reading of its output not verified against a real binary)"
    };
    writeln!(
        out,
        "  config doctor: {name}{version} reports {} error(s), {} warning(s){unverified}",
        report.errors(),
        report.warnings()
    )?;
    for (file, list) in report.by_file() {
        let list: Vec<_> = list.into_iter().filter(|d| !is_note(d)).collect();
        if list.is_empty() {
            continue;
        }
        match &file {
            Some(f) if mandara_config::compositor::is_generated(f) => {
                writeln!(out, "    {} (Mandara's drop-in)", f.display())?
            }
            Some(f) => writeln!(out, "    {}", f.display())?,
            None => writeln!(out, "    (no file named)")?,
        }
        for d in list {
            let line = d.line.map(|l| format!("line {l}")).unwrap_or_default();
            writeln!(out, "      [{}] {} {line} — {}", d.id, d.kind.label(), d.message)?;
            if let Some(text) = &d.text {
                writeln!(out, "          {text}")?;
            }
            if doctor::own_words(d, report.target).is_some() {
                writeln!(out, "          {}", doctor::explain(d, report.target, report.version.as_deref()))?;
            }
            let fixes: Vec<String> = doctor::fixes_for(report.target, d)
                .iter()
                .map(|f| format!("mandara setup --fix {}={}", d.id, f.id()))
                .collect();
            if !fixes.is_empty() {
                writeln!(out, "          fix: {}", fixes.join("  or  "))?;
            }
        }
    }
    Ok(())
}

/// What a person changes in Jay's config: the entry that starts Mandara,
/// Jay's own bar, notifications and tray, and the rule
/// that lets Mandara see workspaces and windows. Each only while it applies,
/// and in the notation the config already uses. A config that can't be read
/// says why, and setup goes on with the next compositor.
fn jay_hint(config: &Path) -> String {
    use mandara_config::jay::{self, Lines};
    let mut hint = String::new();
    let mut add = |note: &str, lines: &str| {
        hint += note;
        hint += "\n\n";
        for line in lines.lines() {
            hint += &format!("    {line}\n");
        }
        hint += "\n";
    };
    let unreadable = mandara_i18n::t(
        "Mandara can't read ~/.config/jay/config.toml, so it can't say which lines are missing. Fix this first, then run this command again:",
    );
    let text = match std::fs::read_to_string(config) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return format!(
                "{}\n",
                mandara_i18n::t(
                    "You have no Jay config yet, and a new one replaces all of Jay's defaults. Run “jay config init” first, then this command again."
                )
            );
        }
        Err(err) => {
            add(unreadable, &err.to_string());
            return hint;
        }
    };
    if let Some(reason) = jay::unreadable(&text) {
        add(unreadable, &reason);
        return hint;
    }
    let program = mandara_config::paths::self_exe().display().to_string();
    match jay::start(&text, &program) {
        Some(Lines::New(lines)) => add(
            mandara_i18n::t(
                "To start Mandara with Jay, set this near the top of ~/.config/jay/config.toml, before the first [section]:",
            ),
            &lines,
        ),
        Some(Lines::Entry(lines)) => add(
            mandara_i18n::t(
                "To start Mandara with Jay, add this to the on-graphics-initialized list in ~/.config/jay/config.toml:",
            ),
            &lines,
        ),
        Some(Lines::Instead(lines)) => add(
            mandara_i18n::t(
                "To start Mandara with Jay, remove your on-graphics-initialized setting from ~/.config/jay/config.toml and put this near the top instead, before the first [section]. It keeps what you start now:",
            ),
            &lines,
        ),
        Some(Lines::End(lines)) => add(
            mandara_i18n::t(
                "To start Mandara with Jay, add this at the end of ~/.config/jay/config.toml:",
            ),
            &lines,
        ),
        None => {}
    }
    match jay::hide_bar(&text) {
        Some(Lines::Instead(line)) => add(
            mandara_i18n::t(
                "Jay shows a bar of its own. To see only Mandara's, replace your show-bar line in ~/.config/jay/config.toml with this:",
            ),
            &line,
        ),
        Some(Lines::New(line) | Lines::Entry(line) | Lines::End(line)) => add(
            mandara_i18n::t(
                "Jay shows a bar of its own. To see only Mandara's, set this near the top of ~/.config/jay/config.toml, before the first [section]:",
            ),
            &line,
        ),
        None => {}
    }
    let twice = jay::started_twice(&text);
    if !twice.is_empty() {
        add(
            mandara_i18n::t(
                "Jay also starts these programs, and Mandara already does their work. Remove their entries from ~/.config/jay/config.toml:",
            ),
            &twice.join("\n"),
        );
    }
    match jay::grant(&text) {
        Some(Lines::Entry(rule)) => add(
            mandara_i18n::t(
                "Jay lets programs see workspaces, windows, the clipboard, the lock screen and displays only by a rule. Add this one for Mandara to the clients list in ~/.config/jay/config.toml:",
            ),
            &rule,
        ),
        Some(Lines::Instead(rules)) => add(
            mandara_i18n::t(
                "Jay lets programs see workspaces, windows, the clipboard, the lock screen and displays only by a rule. Remove your clients setting from ~/.config/jay/config.toml and put this near the top instead, before the first [section]:",
            ),
            &rules,
        ),
        Some(Lines::End(rule) | Lines::New(rule)) => add(
            mandara_i18n::t(
                "Jay lets programs see workspaces, windows, the clipboard, the lock screen and displays only by a rule. Add this one for Mandara at the end of the file:",
            ),
            &rule,
        ),
        None => {}
    }
    hint
}

/// The line that starts Mandara from a Pinnacle config, in either language.
fn pinnacle_hint() -> String {
    let program = mandara_config::paths::self_exe().display().to_string();
    format!(
        "{}\n\n    Rust:  {}\n    Lua:   {}\n\n",
        mandara_i18n::t(
            "To start Mandara with Pinnacle, add the line for your config's language at the end of its setup function, after the tags:"
        ),
        mandara_config::pinnacle::rust_start(&program),
        mandara_config::pinnacle::lua_start(&program),
    )
}

/// The line that starts Mandara from a Zoolander config. Zoolander runs it
/// in a shell.
fn zoolander_hint() -> String {
    let program = mandara_config::compositor::shell_quote(&mandara_config::paths::self_exe().display().to_string());
    // Where Zoolander looks for it (`XDG_CONFIG_HOME` included).
    let config = mandara_config::compositor::Target::Zoolander.user_config();
    let config = mandara_services::app_install::tilde(&config);
    format!(
        "{}\n\n    {}\n\n",
        mandara_i18n::tf("To start Mandara with Zoolander, add this line to {path}:", &[("path", &config)]),
        mandara_config::zoolander::lua_start(&program),
    )
}

/// How dwl starts Mandara. The line runs in a shell, and dwl hands what
/// follows `-s` to another one.
fn dwl_hint() -> String {
    use mandara_config::compositor::shell_quote;
    let program = shell_quote(&mandara_config::paths::self_exe().display().to_string());
    format!(
        "{}\n\n    dwl -s {}\n\n{}\n",
        mandara_i18n::t("To start Mandara with dwl, start dwl like this, without an & after it: that is also how dwl tells Mandara about its tags."),
        shell_quote(&program),
        mandara_i18n::t("To switch tags and layouts from Mandara, build dwl with its ipc patch."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remark_about_no_file_is_not_listed_as_a_problem() {
        use doctor::{Diagnostic, Severity};
        assert!(is_note(&Diagnostic::new(Severity::Info, "Pinnacle's settings are your own program")));
        assert!(!is_note(&Diagnostic::new(Severity::Error, "the config was refused")));
        assert!(!is_note(&Diagnostic::new(Severity::Info, "both use this chord").at(Path::new("/config.toml"), 3, None)));
    }

    fn report(target: Target, status: CheckerStatus, diagnostics: Vec<doctor::Diagnostic>) -> Report {
        Report {
            target,
            checker: "jay".into(),
            version: Some("1.15.1".into()),
            status,
            verified_parser: true,
            diagnostics,
            root: "/home/me/config.toml".into(),
            files: Vec::new(),
            checked_at: 0,
            duration_ms: 0,
            raw: String::new(),
        }
    }

    #[test]
    fn the_report_says_each_thing_once() {
        use doctor::{DiagKind, Diagnostic, Severity};
        let file = Path::new("/home/me/config.toml");
        let own = Diagnostic::new(Severity::Warning, "Could not parse a color").at(file, 3, None);
        let mut unknown = Diagnostic::new(Severity::Warning, "Ignoring unknown key border-widht").at(file, 4, None);
        (unknown.kind, unknown.key) = (DiagKind::UnknownOption, Some("border-widht".into()));
        let note = Diagnostic::new(Severity::Info, "Jay settings stay in your file.");
        let text = report_text(&report(Target::Jay, CheckerStatus::Ran, vec![own, unknown, note]));
        for once in [
            "config doctor: Jay settings stay in your file.",
            "Jay 1.15.1 reports 0 error(s), 2 warning(s)\n",
            "    /home/me/config.toml\n",
            "line 3 — Could not parse a color\n",
            "line 4 — Ignoring unknown key border-widht\n",
            "          Jay doesn't know “border-widht”.",
        ] {
            assert_eq!(text.matches(once).count(), 1, "{once}\n{text}");
        }
        assert_eq!(text.matches("Could not parse a color").count(), 1, "{text}");
        assert!(!text.contains("not verified") && !text.contains("fix:"), "{text}");
    }

    #[test]
    fn the_report_says_what_became_of_the_check() {
        use doctor::{Diagnostic, Severity};
        let of = |status, notes| report_text(&report(Target::Jay, status, notes));
        assert_eq!(of(CheckerStatus::Ran, Vec::new()), "  config doctor: all good — Jay 1.15.1 accepts the config\n");
        assert_eq!(of(CheckerStatus::Ran, vec![Diagnostic::new(Severity::Info, "A note.")]), "  config doctor: A note.\n");
        assert!(of(CheckerStatus::NoConfig, Vec::new()).contains("/home/me/config.toml"));
        assert!(of(CheckerStatus::NotInstalled, Vec::new()).contains("isn't installed"));
        assert!(of(CheckerStatus::TimedOut, Vec::new()).contains("`jay` didn't finish in time"));
        assert!(of(CheckerStatus::Failed("no display".into()), Vec::new()).contains("`jay` couldn't run: no display"));
    }

    #[test]
    fn jay_setup_shows_only_the_lines_that_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        assert!(jay_hint(&config).contains("jay config init"), "a new file would drop Jay's defaults");
        std::fs::write(&config, "[shortcuts]\nalt-q = \"quit\"\n").unwrap();
        let both = jay_hint(&config);
        assert!(both.contains("type = \"exec\"") && both.contains("match.comm = \"mandara\""), "{both}");
        assert!(both.contains("on-graphics-initialized = [ {") && both.contains("show-bar = false"), "{both}");
        std::fs::write(&config, "on-graphics-initialized = [ { type = \"exec\", exec = \"mako\" } ]\n").unwrap();
        let stock = jay_hint(&config);
        assert!(stock.contains("    { type = \"exec\"") && stock.contains("    mako\n"), "{stock}");
        let done = format!("show-bar = false\non-graphics-initialized = [{}]\n{}", mandara_config::jay::start_entry("mandara"), mandara_config::jay::client_rule());
        std::fs::write(&config, done).unwrap();
        assert_eq!(jay_hint(&config), "");
    }

    /// Setup goes on with the next compositor after these: each says what
    /// is wrong instead of ending the command.
    #[test]
    fn a_jay_config_nobody_can_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, b"show-bar = \"\xff\"\n").unwrap();
        let hint = jay_hint(&config);
        assert!(hint.contains("can't read") && hint.contains("UTF-8"), "{hint}");
        assert!(jay_hint(dir.path()).contains("can't read"), "a folder in its place");
        std::fs::write(&config, "show-bar = true\nshow-bar = false\n").unwrap();
        let hint = jay_hint(&config);
        assert!(hint.contains("can't read") && hint.contains("line 2"), "{hint}");
        assert!(!hint.contains("[[clients]]"), "no lines for a file Jay turns down: {hint}");
    }

    #[test]
    fn jay_setup_fits_the_way_the_config_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "show-bar = true\nclients = []\n[on-graphics-initialized]\ntype = \"exec\"\nexec = \"foot\"\n").unwrap();
        let hint = jay_hint(&config);
        assert!(hint.contains("replace your show-bar line"), "{hint}");
        assert!(hint.contains("remove your on-graphics-initialized setting") && hint.contains("exec = \"foot\""), "{hint}");
        assert!(hint.contains("to the clients list") && !hint.contains("[[clients]]"), "{hint}");
        std::fs::write(&config, "[[on-graphics-initialized]]\ntype = \"exec\"\nexec = \"foot\"\n").unwrap();
        let hint = jay_hint(&config);
        assert!(hint.contains("    [[on-graphics-initialized]]\n") && !hint.contains("on-graphics-initialized = ["), "{hint}");
    }

    #[test]
    fn the_installer_offers_every_compositor_mandara_supports() {
        for target in Target::ALL {
            assert!(mandara_install::compositors::SUPPORTED.iter().any(|c| Target::parse(c.id) == Some(target)), "{target:?}");
        }
        assert_eq!(mandara_install::compositors::SUPPORTED.len(), Target::ALL.len());
    }

    #[test]
    fn pinnacle_setup_shows_the_line_for_both_languages() {
        let hint = pinnacle_hint();
        assert!(hint.contains(".once().spawn();") && hint.contains("spawn_once("), "{hint}");
    }

    #[test]
    fn zoolander_setup_shows_the_line_for_its_config() {
        let hint = zoolander_hint();
        assert!(hint.contains("init.lua") && hint.contains("\n    zl.on(\"startup\", function() zl.exec_command(\""), "{hint}");
    }

    #[test]
    fn dwl_setup_shows_how_to_start_it() {
        let hint = dwl_hint();
        assert!(hint.contains("\n    dwl -s ") && hint.contains("ipc"), "{hint}");
    }

    #[test]
    fn kwin_setup_explains_the_missing_startup_entry_only_without_autostart() {
        let note = kwin_autostart_note(false).unwrap();
        assert!(note.contains("--compositor kwin --autostart"), "{note}");
        assert_eq!(kwin_autostart_note(true), None);
    }
}
