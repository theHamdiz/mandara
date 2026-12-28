//! `mandara update`: Mandara's own updates and marketplace plugin updates.
//! Binary patches are the main method; the full download is the fallback
//! (logic in `mandara_services::self_update`).

use std::path::Path;

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use mandara_greeter::refresh::{self, Outcome};
use mandara_services::marketplace::{Finding, Vetting};
use mandara_services::self_update::{self as su, ApplyOptions, ApplyReport, Method, Progress, bundled::Bundled, install, plugins};

#[derive(Args)]
pub struct UpdateArgs {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Check for a newer release (the default).
    Check {
        /// Machine-readable answer.
        #[arg(long)]
        json: bool,
    },
    /// Install the newest release: binary patch first, full download as the fallback.
    Apply {
        /// Skip the patch and download the full release.
        #[arg(long)]
        full: bool,
        /// Show what would be downloaded without installing.
        #[arg(long)]
        dry_run: bool,
        /// Also replace a cargo build (`target/…/mandara`).
        #[arg(long)]
        force_dev: bool,
        /// Don't restart the running shell afterwards.
        #[arg(long)]
        no_restart: bool,
    },
    /// Put the previous binary (`mandara.old`) back.
    Rollback {
        #[arg(long)]
        no_restart: bool,
        #[arg(long)]
        force_dev: bool,
    },
    /// Private: finish a post-update Mandara Login refresh from this binary.
    ///
    /// `update apply` re-invokes the just-installed image with this action so
    /// the elevated helper copies that inode (via `/proc/<pid>/exe`), not the
    /// still-running pre-update process.
    #[command(hide = true)]
    RefreshGreeter {
        /// The just-installed release (per-version stamp key).
        version: String,
        /// Ask again even when this version was tried already.
        #[arg(long)]
        retry: bool,
    },
    /// Marketplace plugin updates (first-party plugins update with the shell).
    Plugins {
        #[command(subcommand)]
        action: Option<PluginAction>,
    },
    /// skwir, Mandara's Files app, on a home-folder install (`[apps] skwir`).
    Skwir {
        #[command(subcommand)]
        action: Option<BundledAction>,
    },
    /// Playhead, Mandara's Music app, on a home-folder install (`[apps] playhead`).
    Playhead {
        #[command(subcommand)]
        action: Option<BundledAction>,
    },
    /// con, a terminal you can add, on a home-folder install (`[apps] con`).
    Con {
        #[command(subcommand)]
        action: Option<BundledAction>,
    },
}

#[derive(Subcommand)]
enum BundledAction {
    /// Show Mandara's copy and the newest release (the default).
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Install the newest release, or update Mandara's copy to it.
    Apply {
        /// Show what would be downloaded without installing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove Mandara's copy, its desktop entries and its icon.
    Remove,
}

#[derive(Subcommand)]
enum PluginAction {
    /// List installed marketplace plugins with a newer release (the default).
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Update one plugin, or all with an update.
    Apply {
        /// Plugin id (all when omitted).
        id: Option<String>,
        #[arg(long)]
        full: bool,
        #[arg(long)]
        dry_run: bool,
        /// Install a release that fails the compliance check anyway (it stays flagged).
        #[arg(long)]
        force: bool,
    },
    /// Put a plugin's previous version back.
    Rollback { id: String },
}

fn print_progress(p: Progress) {
    if let Progress::Step(s) = p {
        eprintln!("  {s}");
    }
}

fn describe(r: &ApplyReport) -> String {
    let how = match r.method {
        Method::Delta => "binary patch",
        Method::Full => "full download",
    };
    let saved = if r.full_size > 0 && r.downloaded < r.full_size { format!(" instead of {}", su::human_size(r.full_size)) } else { String::new() };
    let verb = if r.dry_run { "would download" } else { "downloaded" };
    let mut s = format!("{} via {how}: {verb} {}{saved}", r.version, su::human_size(r.downloaded));
    if let Some(reason) = &r.fallback {
        s.push_str(&format!(" (patch skipped: {reason})"));
    }
    s
}

/// The languages the config (shell, plugins, widgets) and the login screen
/// speak, read without creating anything.
/// The shell's config (the defaults when it has none or can't be read).
fn shell_config() -> mandara_config::ShellConfig {
    let path = mandara_config::paths::config_file();
    if path.exists() { mandara_config::ConfigStore::open(path).map(|s| s.get().clone()).unwrap_or_default() } else { mandara_config::ShellConfig::default() }
}

fn languages_in_use(cfg: &mandara_config::ShellConfig) -> Vec<mandara_i18n::Lang> {
    let greeter = mandara_greeter::config::GreeterConfig::load_from(std::path::Path::new(mandara_greeter::config::SYSTEM_CONFIG)).map(|c| c.lang());
    su::langpacks::languages_in_use(cfg, greeter)
}

fn restart_shell(exe: &std::path::Path) {
    if !install::running_from(exe) {
        return;
    }
    match crate::ipc::send(&mandara_config::paths::ipc_socket(), &["restart".to_string()]) {
        Ok(r) if r.ok => println!("restarted the running shell on the new version"),
        _ => println!("restart Mandara to use the new version (`mandara msg restart`)"),
    }
}

/// Mandara Login runs a separate root-owned copy: keeps it on `version`
/// (just installed as `exe`) when it is already the login screen. A
/// refusal never fails the update; it says how to retry.
fn refresh_installed_greeter(exe: &Path, version: &str) {
    match refresh::refresh(exe, version, false) {
        Outcome::NotNeeded | Outcome::AlreadyClaimed => {}
        Outcome::Refreshed => println!("updated the login screen (Mandara Login) to {version}"),
        Outcome::Skipped => println!("another login screen was chosen meanwhile; Mandara Login was left as it is"),
        Outcome::Failed(why) => println!("the login screen still runs an older copy of Mandara ({why}); update it from Studio → Login & Lock Screens → Login, or run `mandara update apply` again"),
    }
}

pub fn main(args: UpdateArgs) -> Result<()> {
    match args.action.unwrap_or(Action::Check { json: false }) {
        Action::Check { json } => {
            let info = su::check(true, su::MIN_INTERVAL).map_err(anyhow::Error::msg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&info)?);
                return Ok(());
            }
            if !info.available {
                println!("Mandara {} is up to date (latest release: {})", info.current, info.latest);
                return Ok(());
            }
            println!("Mandara {} is available (you have {}) — {}", info.latest, info.current, info.notes_url);
            if let Some(notes) = crate::changelog_cli::update_notes(&info.latest, &info.notes) {
                println!("\n{notes}");
            }
            match (info.patch.as_ref(), info.full_size()) {
                (Some(p), Some(full)) => println!("smart update: {} instead of {}", su::human_size(p.download.size), su::human_size(full)),
                (None, Some(full)) => println!("full update: {} (no patch from {})", su::human_size(full), info.current),
                _ => println!("no download for {} in this release", info.target),
            }
            if let Some(change) = su::binary_size(install::detect().updatable(false).ok()).and_then(|size| info.size_change(size)) {
                println!("{}", su::size_change_text(change));
            }
            match install::detect().updatable(false) {
                Ok(_) => println!("install it with `mandara update apply`"),
                Err(why) => println!("{why}"),
            }
            Ok(())
        }
        Action::Apply { full, dry_run, force_dev, no_restart } => {
            let install = install::detect();
            let exe = install.updatable(force_dev).map_err(anyhow::Error::msg)?.to_path_buf();
            let info = su::check(true, su::MIN_INTERVAL).map_err(anyhow::Error::msg)?;
            if !info.available {
                println!("Mandara {} is up to date", info.current);
                // A prior apply may have left Mandara Login behind (denied
                // elevation, Studio-only update). Retry the refresh even when
                // the shell binary needs no download.
                if !dry_run {
                    refresh_installed_greeter(&exe, &info.current);
                }
                return Ok(());
            }
            let old_size = su::binary_size(Some(&exe));
            let cfg = shell_config();
            // A companion a feature in use needs comes with the update when
            // it is missing (an update from a version that had it built in).
            let wanted = su::companions::wanted_by(&cfg);
            let report = su::apply(&info, &exe, ApplyOptions { full_only: full, dry_run, wanted }, &print_progress).map_err(anyhow::Error::msg)?;
            println!("{}", describe(&report));
            if let Some(change) = old_size.and_then(|size| info.size_change(size)) {
                println!("{}", su::size_change_text(change));
            }
            if !dry_run {
                println!("installed {} (previous version kept as {})", exe.display(), install::backup_path(&exe).display());
                // In place but not surely on disk: said, and the rest goes on.
                if let Some(incomplete) = &report.incomplete {
                    eprintln!("{incomplete}");
                }
                // Companions beside the shell follow it to the same version;
                // for one this update couldn't update, the command that
                // installs it beside this very shell (what is there now
                // isn't claimed: another update may have changed it).
                for c in &report.companions {
                    let title = mandara_i18n::tr(c.title);
                    match (&c.error, c.added) {
                        (None, added) => {
                            if added {
                                println!("{}", mandara_i18n::tf("Added the {title} ({version}), which a feature you use needs", &[("title", &title), ("version", &report.version)]));
                            } else {
                                println!("{}", mandara_i18n::tf("Updated the {title} to {version}", &[("title", &title), ("version", &report.version)]));
                            }
                            // In place, but not surely on disk yet.
                            if let Some(incomplete) = &c.incomplete {
                                eprintln!("{incomplete}");
                            }
                        }
                        (Some(e), false) => eprintln!("{}", mandara_i18n::tf("Warning: this update couldn't update the {title} ({error}); run `{command}`", &[("title", &title), ("error", e), ("command", &c.command)])),
                        (Some(e), true) => eprintln!("{}", mandara_i18n::tf("Warning: the {title}, which a feature you use needs, couldn't be added ({error}); run `{command}`", &[("title", &title), ("error", e), ("command", &c.command)])),
                    }
                }
                // The new version's language packs, so it starts translated
                // (what fails here downloads when it starts).
                let packs = su::langpacks::prepare_update(&info.latest, &languages_in_use(&cfg), &print_progress);
                if !packs.installed.is_empty() {
                    println!("languages for {}: {}", info.latest, packs.installed.iter().map(|l| l.code()).collect::<Vec<_>>().join(", "));
                }
                for (lang, e) in &packs.failed {
                    println!("the {} language pack downloads when {} starts ({e})", lang.code(), info.latest);
                }
                // Mandara Login runs a separate root-owned copy; keep it on
                // the version just installed when it is already in use.
                refresh_installed_greeter(&exe, &info.latest);
                if let Some(notes) = crate::changelog_cli::update_notes(&info.latest, &info.notes) {
                    println!("\nWhat's new\n\n{notes}");
                }
                if !no_restart {
                    restart_shell(&exe);
                }
            }
            Ok(())
        }
        Action::Rollback { no_restart, force_dev } => {
            let install = install::detect();
            let exe = install.updatable(force_dev).map_err(anyhow::Error::msg)?.to_path_buf();
            let notes = install::rollback(&exe).map_err(anyhow::Error::msg)?;
            println!("restored the previous version of {}", exe.display());
            for note in notes {
                eprintln!("{}", mandara_i18n::tf("Warning: {note}", &[("note", &note)]));
            }
            if !no_restart {
                restart_shell(&exe);
            }
            Ok(())
        }
        Action::RefreshGreeter { version, retry } => {
            // Invoked by `refresh::refresh` from an older running image,
            // which reads the outcome back from the exit status (a refresh
            // another process already runs is not "done").
            let outcome = refresh::elevate(&version, retry);
            if let Outcome::Failed(why) = &outcome {
                eprintln!("{why}");
            }
            match refresh::exit_code(&outcome) {
                0 => Ok(()),
                code => std::process::exit(code),
            }
        }
        Action::Plugins { action } => plugins_main(action.unwrap_or(PluginAction::Check { json: false })),
        Action::Skwir { action } => bundled_main(Bundled::Skwir, action.unwrap_or(BundledAction::Check { json: false })),
        Action::Playhead { action } => bundled_main(Bundled::Playhead, action.unwrap_or(BundledAction::Check { json: false })),
        Action::Con { action } => bundled_main(Bundled::Con, action.unwrap_or(BundledAction::Check { json: false })),
    }
}

/// The app's switch in `[apps]`, read without creating anything.
fn bundled_enabled(which: Bundled) -> bool {
    let path = mandara_config::paths::config_file();
    if path.exists() { mandara_config::ConfigStore::open(path).map(|s| which.enabled(&s.get().apps)).unwrap_or(true) } else { which.enabled(&mandara_config::ShellConfig::default().apps) }
}

fn bundled_main(which: Bundled, action: BundledAction) -> Result<()> {
    let (name, key) = (which.app().name, which.key());
    let (dir, binary) = which.place();
    if let BundledAction::Remove = action {
        // Removing works whatever the switch says: it is how you undo an install.
        which.remove().map_err(anyhow::Error::msg)?;
        println!("removed {name} from {}", dir.display());
        return Ok(());
    }
    let status = which.status(bundled_enabled(which));
    let json = matches!(action, BundledAction::Check { json: true });
    let checked = which.app().check(&status, true, su::MIN_INTERVAL);
    // The app menu entry of an installed copy needs no release: written
    // again even when GitHub can't be reached, before saying so.
    if checked.is_err()
        && status.installed.is_some()
        && matches!(action, BundledAction::Apply { dry_run: false })
        && let Some(warning) = which.repair().map_err(anyhow::Error::msg)?
    {
        eprintln!("{warning}");
    }
    let Some(update) = checked.map_err(anyhow::Error::msg)? else {
        if json {
            println!("{}", serde_json::to_string_pretty(&status)?);
        } else {
            // Nothing for Mandara to do is no error (`mandara install` runs this).
            println!("{}", status.blocked.as_ref().map(|b| b.note(which.app())).unwrap_or_default());
        }
        return Ok(());
    };
    match action {
        BundledAction::Check { json: true } => println!("{}", serde_json::to_string_pretty(&update)?),
        BundledAction::Check { json: false } => match (&update.installed, update.available) {
            (Some(v), false) => println!("{name} {v} is up to date ({})", dir.display()),
            (Some(v), true) => println!("{name} {} is available (you have {v}), {}: install it with `mandara update {key} apply`", update.release.version, su::human_size(update.download_size())),
            (None, _) => println!("{name} {} isn't installed, {}: install it with `mandara update {key} apply`", update.release.version, su::human_size(update.download_size())),
        },
        BundledAction::Apply { dry_run } => {
            if !update.available {
                println!("{name} {} is up to date", update.release.version);
                // Its app menu entry (and skwir's file chooser and PATH
                // links), written again (how a failed one is retried).
                if !dry_run && let Some(warning) = which.repair().map_err(anyhow::Error::msg)? {
                    eprintln!("{warning}");
                }
            } else if dry_run {
                let (likely, full) = (update.download(), update.full_download());
                if likely.file == full.file {
                    println!("would download {} ({}) and install it in {}", full.file, su::human_size(full.size), dir.display());
                } else {
                    // The set applies only if the installed program is the
                    // release it starts from: known once update.json is read.
                    println!("would download {} ({}), or {} ({}) if that update doesn't apply, and install it in {}", likely.file, su::human_size(likely.size), full.file, su::human_size(full.size), dir.display());
                }
            } else {
                let report = which.apply(&update, &print_progress).map_err(anyhow::Error::msg)?;
                println!("{name} {}: {}", report.version, describe(&report));
                println!("installed {}", binary.display());
                if let Some(warning) = &report.incomplete {
                    eprintln!("{warning}");
                }
            }
        }
        BundledAction::Remove => {}
    }
    Ok(())
}

fn plugins_main(action: PluginAction) -> Result<()> {
    match action {
        PluginAction::Check { json } => {
            let updates = plugins::check_all(true, su::MIN_INTERVAL).map_err(anyhow::Error::msg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updates)?);
                return Ok(());
            }
            if updates.is_empty() {
                println!("no marketplace plugins installed");
            }
            for u in &updates {
                let size = u.download_size(false).map(su::human_size).unwrap_or_default();
                if u.available {
                    let kind = if u.patch.is_some() && u.meta.is_some() { "patch" } else { "download" };
                    println!("{:<24} {} → {}  ({size} {kind})", u.id, u.installed, u.latest);
                } else {
                    println!("{:<24} {} (up to date)", u.id, u.installed);
                }
            }
            Ok(())
        }
        PluginAction::Apply { id, full, dry_run, force } => {
            let updates = plugins::check_all(true, su::MIN_INTERVAL).map_err(anyhow::Error::msg)?;
            let chosen: Vec<_> = updates.iter().filter(|u| u.available && id.as_ref().is_none_or(|i| *i == u.id)).collect();
            if chosen.is_empty() {
                if let Some(id) = id
                    && !updates.iter().any(|u| u.id == id)
                {
                    bail!("{id} is not an installed marketplace plugin");
                }
                println!("all marketplace plugins are up to date");
                return Ok(());
            }
            let check = vetting_check();
            for u in chosen {
                let report = plugins::apply(u, ApplyOptions { full_only: full, dry_run, ..Default::default() }, &Vetting { check: &check, force }, &print_progress).map_err(anyhow::Error::msg)?;
                println!("{}: {}", u.id, describe(&report));
            }
            Ok(())
        }
        PluginAction::Rollback { id } => {
            plugins::rollback(&id).map_err(anyhow::Error::msg)?;
            println!("restored the previous version of {id}");
            Ok(())
        }
    }
}

/// The marketplace's compliance check, with the built-in plugin ids a
/// community plugin may not pose as.
fn vetting_check() -> impl Fn(&std::path::Path, &str) -> Result<(), Finding> {
    let mut registry = mandara_plugins::PluginRegistry::default();
    mandara_ui::plugins::register_builtin(&mut registry);
    let reserved = mandara_plugins::vet::builtin_ids(&registry);
    move |dir, repo| mandara_plugins::vet::vet(dir, &reserved.iter().map(String::as_str).collect::<Vec<_>>(), Some(repo))
}
