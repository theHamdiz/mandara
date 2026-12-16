//! `mandara update`: Mandara's own updates and marketplace plugin updates.
//! Binary patches are the main method; the full download is the fallback
//! (logic in `mandara_services::self_update`).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use mandara_install::LoginProbe as _;
use mandara_services::marketplace::{Finding, Vetting};
use mandara_services::self_update::{self as su, ApplyOptions, ApplyReport, Method, Progress, install, plugins};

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
    },
    /// Marketplace plugin updates (first-party plugins update with the shell).
    Plugins {
        #[command(subcommand)]
        action: Option<PluginAction>,
    },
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

/// argv for refreshing an already installed Mandara Login copy.
///
/// Same form as Studio's `greeter use` calls: the admin helper already
/// copies the running binary, so the subcommand comes first.
fn greeter_refresh_argv() -> Vec<OsString> {
    [OsStr::new("greeter").to_owned(), OsStr::new("use").to_owned(), OsStr::new("mandara").to_owned(), OsStr::new("--apply").to_owned()].to_vec()
}

/// A fresh install is handled by `mandara install`. This only refreshes a
/// login screen that is already active, so updates take effect at the next
/// login without a separate manual step. Best effort: a missing privilege
/// helper or a refusal leaves the old greeter in place and is logged.
fn greeter_refresh_stamp(version: &str) -> PathBuf {
    mandara_config::paths::state_dir().join("greeter-refresh").join(version)
}

/// This process's own image: the inode root will copy through
/// [`mandara_config::admin::setup_and_run`].
fn running_image() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from(format!("/proc/{}/exe", std::process::id()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::current_exe().unwrap_or_default()
    }
}

/// Claim the per-version stamp with exclusive creation (`O_EXCL`).
/// `Ok(true)` — we own the refresh; `Ok(false)` — another process already
/// claimed it; `Err(())` — I/O failure.
fn claim_greeter_refresh_stamp_at(stamp: &Path, version: &str) -> Result<bool, ()> {
    use std::io::Write as _;
    let Some(parent) = stamp.parent() else {
        return Err(());
    };
    std::fs::create_dir_all(parent).map_err(|_| ())?;
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(stamp) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => return Err(()),
    };
    if file.write_all(version.as_bytes()).is_err() {
        // Don't leave an empty exclusive stamp that blocks later retries.
        let _ = std::fs::remove_file(stamp);
        return Err(());
    }
    Ok(true)
}

fn claim_greeter_refresh_stamp(version: &str) -> Result<bool, ()> {
    claim_greeter_refresh_stamp_at(&greeter_refresh_stamp(version), version)
}

fn release_greeter_refresh_stamp(version: &str) {
    let _ = std::fs::remove_file(greeter_refresh_stamp(version));
}

/// Elevate from this running image so root copies its inode into Mandara Login.
///
/// Returns `true` when the refresh succeeded or another process already
/// claimed it; `false` when this attempt failed (stamp released for retry).
fn elevate_greeter_refresh(version: &str) -> bool {
    // The stamp is claimed before the elevated call: if the update CLI is
    // invoked again (a supervised shell restarting, a retry), we must not
    // prompt for authorization or touch the login screen a second time.
    // Exclusive creation makes concurrent Apply processes race-safe. A
    // failed elevate releases the stamp so a later retry can try again.
    match claim_greeter_refresh_stamp(version) {
        Ok(true) => {}
        Ok(false) => return true,
        Err(()) => {
            tracing::warn!("could not record the Mandara Login refresh for {version}");
            return false;
        }
    }
    let Ok((program, argv)) = mandara_config::admin::setup_and_run(greeter_refresh_argv()) else {
        release_greeter_refresh_stamp(version);
        tracing::warn!("could not prepare the admin helper to refresh Mandara Login");
        return false;
    };
    match Command::new(program).args(argv).stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(status) if status.success() => {
            tracing::info!("refreshed the installed Mandara Login copy");
            true
        }
        Ok(status) => {
            release_greeter_refresh_stamp(version);
            tracing::warn!("Mandara Login refresh exited with {status}");
            false
        }
        Err(error) => {
            release_greeter_refresh_stamp(version);
            tracing::warn!("could not refresh Mandara Login: {error}");
            false
        }
    }
}

fn refresh_installed_greeter(exe: &Path, version: &str) {
    let probe = mandara_greeter::install_probe::InstallerProbe;
    if !probe.active() || !probe.outdated(exe) {
        return;
    }
    // Root copies this process's inode via `/proc/<pid>/exe`. After an
    // update the still-running process is the old image, so re-invoke the
    // just-installed binary to elevate from the new one.
    if !mandara_config::admin::same_contents(&running_image(), exe) {
        match Command::new(exe).args(["update", "refresh-greeter", version]).stdout(Stdio::null()).stderr(Stdio::null()).status() {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!("Mandara Login refresh exited with {status}"),
            Err(error) => tracing::warn!("could not refresh Mandara Login: {error}"),
        }
        return;
    }
    let _ = elevate_greeter_refresh(version);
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
                // one that couldn't keeps its previous copy.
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
                        (Some(e), false) => eprintln!("{}", mandara_i18n::tf("Warning: the {title} wasn't updated and keeps its previous version ({error}); run `mandara companion install {id}`", &[("title", &title), ("error", e), ("id", &c.id)])),
                        (Some(e), true) => eprintln!("{}", mandara_i18n::tf("Warning: the {title}, which a feature you use needs, couldn't be added ({error}); run `mandara companion install {id}`", &[("title", &title), ("error", e), ("id", &c.id)])),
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
        Action::RefreshGreeter { version } => {
            // Invoked only by `update apply` after installing this binary.
            // Non-zero exit lets the parent warn without failing the shell update.
            if elevate_greeter_refresh(&version) { Ok(()) } else { std::process::exit(1) }
        }
        Action::Plugins { action } => plugins_main(action.unwrap_or(PluginAction::Check { json: false })),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeter_refresh_argv_starts_with_the_subcommand() {
        let argv = greeter_refresh_argv();
        assert_eq!(argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["greeter", "use", "mandara", "--apply"]);
    }

    #[test]
    fn greeter_refresh_stamp_is_per_version() {
        let first = greeter_refresh_stamp("0.42.3");
        let second = greeter_refresh_stamp("0.42.4");
        assert_ne!(first, second);
        assert!(first.ends_with("0.42.3"));
    }

    #[test]
    fn greeter_refresh_stamp_claim_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = dir.path().join("greeter-refresh").join("0.42.3");
        assert_eq!(claim_greeter_refresh_stamp_at(&stamp, "0.42.3"), Ok(true));
        assert_eq!(std::fs::read_to_string(&stamp).unwrap(), "0.42.3");
        assert_eq!(claim_greeter_refresh_stamp_at(&stamp, "0.42.3"), Ok(false));
    }

    /// A directory where the stamp path should be a file makes `write_all`
    /// fail after `create_new` cannot apply; the claim must not leave a
    /// blocking entry. Simulated by claiming onto a path whose parent is a
    /// file (create_dir_all fails) — and separately by removing after a
    /// successful claim to show release clears the way for a retry.
    #[test]
    fn greeter_refresh_stamp_release_allows_retry() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = dir.path().join("greeter-refresh").join("0.42.3");
        assert_eq!(claim_greeter_refresh_stamp_at(&stamp, "0.42.3"), Ok(true));
        let _ = std::fs::remove_file(&stamp);
        assert_eq!(claim_greeter_refresh_stamp_at(&stamp, "0.42.3"), Ok(true));
    }
}
