//! `mandara greeter …` command-line interface.

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use mandara_i18n::{t, tf};

use crate::install::{InstallPlan, Kiosk};
use crate::keyring_pam::{Action, KeyringPlan};
use crate::manager::{self, RestorePlan, Runner as _, SwitchPlan, SysRoot, SystemRunner};
use crate::power_rule::PowerRulePlan;
use crate::uninstall::{self, UninstallPlan};

#[derive(Args, Debug, Clone)]
pub struct GreeterArgs {
    /// Preview on the current session: no greetd, the password isn't
    /// checked, nothing is started; Esc Esc or "Exit demo" closes it.
    #[arg(long)]
    pub demo: bool,
    /// Language override (en, ar, es, fr, de, tr, ru, hi, zh, ja).
    #[arg(long)]
    pub lang: Option<String>,
    /// Theme override (see `mandara themes`).
    #[arg(long)]
    pub theme: Option<String>,
    /// Use an overlay layer surface instead of a full-screen window.
    #[arg(long)]
    pub layer_shell: bool,
    /// Backdrop override: auto, video, stills or aurora.
    #[arg(long)]
    pub background: Option<String>,
    /// Start from a ready-made look: mandara, midnight-card, material-you,
    /// ghostline, chrome-halo or meridian.
    #[arg(long)]
    pub look: Option<String>,
    /// Colour scheme override: light or dark.
    #[arg(long)]
    pub scheme: Option<String>,
    /// With --demo: play a scripted wrong-then-right login (screenshots).
    #[arg(long, hide = true)]
    pub demo_autoplay: bool,
    #[command(subcommand)]
    pub action: Option<GreeterAction>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum GreeterAction {
    /// Register Mandara Login as the login manager (via greetd). Prints the
    /// plan; writes files only under sudo; switches services only with --apply.
    Install {
        /// Also run the `systemctl disable <old>` / `enable greetd` commands.
        #[arg(long)]
        apply: bool,
        /// Kiosk compositor: cage (default), niri or hyprland.
        #[arg(long, default_value = "cage")]
        compositor: String,
        /// With --apply, leave greetd's PAM file alone (by default GNOME
        /// Keyring / KWallet are set to unlock at login: `keyring-unlock`).
        #[arg(long)]
        no_keyring_unlock: bool,
    },
    /// Unlock GNOME Keyring and KWallet when you log in with your password
    /// through Mandara Login: adds their PAM lines to greetd's PAM file
    /// (only installed modules, in marked blocks, backed up). Prints the
    /// plan; --apply adds the lines, --remove takes them out (root only).
    KeyringUnlock {
        /// Add the lines.
        #[arg(long, conflicts_with = "remove")]
        apply: bool,
        /// Take Mandara's lines out again.
        #[arg(long)]
        remove: bool,
        /// Only print the plan.
        #[arg(long)]
        dry_run: bool,
    },
    /// FreeBSD: let the login screen's Sleep, Restart and Shut Down buttons
    /// work through ConsoleKit2 with a polkit rule for greetd's user alone
    /// (backed up), and take that user out of `operator`, which Mandara
    /// v0.24 and v0.25 added it to. Prints the plan; --apply writes the
    /// rule, --remove deletes it (root only).
    PowerRule {
        /// Write the rule.
        #[arg(long, conflicts_with = "remove")]
        apply: bool,
        /// Delete Mandara's rule again.
        #[arg(long)]
        remove: bool,
        /// Only print the plan.
        #[arg(long)]
        dry_run: bool,
    },
    /// Validate a greeter config (default: your Studio draft,
    /// ~/.config/mandara/greeter.toml) and install it as
    /// /etc/mandara/greeter.toml. Needs root (sudo or pkexec).
    ApplyConfig {
        #[arg(long)]
        from: Option<std::path::PathBuf>,
    },
    /// Remove Mandara Login and go back to the login screen used before it
    /// (another installed one, or the text login, when that one is gone).
    /// Prints the plan; --apply carries it out (root only). Nothing is
    /// started or stopped: it takes effect at the next boot.
    #[command(about = t("Remove Mandara Login and bring back the login screen used before it. Only shows the plan unless you apply it."))]
    Uninstall {
        /// Go back and remove Mandara Login.
        #[arg(long, help = t("Carry out the plan (needs administrator rights)."))]
        apply: bool,
        /// Only print the plan.
        #[arg(long, help = t("Only show the plan."))]
        dry_run: bool,
        /// Run while a distribution package is removed: says what to do
        /// when the login screen can't be changed back.
        #[arg(long, hide = true)]
        package: bool,
        /// pacman's hook: the files that go in the same transaction are on
        /// standard input, and without Mandara's own nothing happens.
        #[arg(long, hide = true, requires = "package")]
        removed_files: bool,
    },
    /// Show the active login screen and every one you can switch to.
    List,
    /// Switch the login screen (default: Mandara Login). Prints the plan;
    /// writes files (with a timestamped backup) only as root; switches
    /// display-manager.service only with --apply. Nothing is started or
    /// stopped: it takes effect at the next boot.
    Use {
        /// mandara, tuigreet, regreet, gtkgreet, nwg-hello, qtgreet,
        /// agreety, sddm, gdm, lightdm, ly or lxdm (see `greeter list`).
        #[arg(default_value = manager::MANDARA)]
        name: String,
        /// Only print the plan.
        #[arg(long)]
        dry_run: bool,
        /// Also run the `systemctl disable <old>` / `enable <new>` commands.
        #[arg(long)]
        apply: bool,
        /// First install what the choice is missing (the login manager or
        /// greeter, greetd, its kiosk compositor) with the system's package
        /// manager.
        #[arg(long)]
        install: bool,
        /// Mandara Login's kiosk compositor: cage, niri or hyprland. When
        /// omitted, keeps the compositor greetd already runs (or cage).
        #[arg(long)]
        compositor: Option<String>,
        /// Only update Mandara Login where it already is the login screen:
        /// never switches login managers, keeps the login compositor's
        /// existing config, and changes nothing otherwise.
        #[arg(long)]
        refresh_only: bool,
    },
    /// Undo a `greeter use` switch from its backup (`latest` or an id).
    Restore {
        #[arg(default_value = "latest")]
        which: String,
        /// Only print the plan.
        #[arg(long)]
        dry_run: bool,
        /// Also switch display-manager.service back.
        #[arg(long)]
        apply: bool,
    },
    /// Internal: keep the login VT dark, then `exec` the desktop session
    /// (greetd starts Mandara Login with this as the session command's
    /// prefix so the TTY never flashes between greeter and compositor).
    Handoff {
        /// The real session argv (`niri-session`, `Hyprland`, …).
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        argv: Vec<String>,
    },
    /// Internal: greetd's `ExecStartPre=` (as root) empties its VT, hides
    /// the cursor and fills it with the login screen's colour before
    /// greetd starts. Never fails.
    #[command(hide = true)]
    PrepareConsole,
    /// Internal: this build's login screen revision, which an update
    /// compares with the installed copy's ([`crate::revision`]).
    #[command(hide = true)]
    Revision,
}

pub fn main(args: GreeterArgs) -> Result<()> {
    match args.action {
        Some(GreeterAction::Install { apply, compositor, no_keyring_unlock }) => {
            let Some(kiosk) = Kiosk::parse(&compositor) else { bail!("unknown compositor {compositor:?} (cage, niri or hyprland)") };
            let plan = InstallPlan::build(kiosk);
            println!("{}", plan.describe());
            plan.execute(apply).map_err(anyhow::Error::msg)?;
            if apply && !no_keyring_unlock {
                // Offered by default; a problem here never fails the install.
                let root = SysRoot::system();
                let keyrings = KeyringPlan::build(&root, Action::Add);
                if keyrings.changes() {
                    println!("\n{}", keyrings.describe());
                    match keyrings.execute(&root) {
                        Ok(out) => println!("{out}"),
                        Err(e) => println!("warning: keyrings were not set up: {e}\n(run `sudo mandara greeter keyring-unlock --apply` later)"),
                    }
                }
            }
            Ok(())
        }
        Some(GreeterAction::Revision) => {
            println!("{}", crate::revision::LOGIN_REVISION);
            Ok(())
        }
        Some(GreeterAction::KeyringUnlock { apply, remove, dry_run }) => {
            let root = SysRoot::system();
            let plan = KeyringPlan::build(&root, if remove { Action::Remove } else { Action::Add });
            println!("{}", plan.describe());
            if dry_run || manager::forced_dry_run() || !(apply || remove) {
                if !(apply || remove) && !dry_run && plan.changes() {
                    println!("Run with --apply (as root) to make this change.");
                }
                return if plan.errors.is_empty() { Ok(()) } else { bail!("this change can't run (see the errors above)") };
            }
            println!("{}", plan.execute(&root).map_err(anyhow::Error::msg)?);
            Ok(())
        }
        Some(GreeterAction::PowerRule { apply, remove, dry_run }) => {
            let root = SysRoot::system();
            let plan = PowerRulePlan::build(&root, if remove { Action::Remove } else { Action::Add });
            println!("{}", plan.describe());
            if dry_run || manager::forced_dry_run() || !(apply || remove) {
                if !(apply || remove) && !dry_run && plan.changes() {
                    println!("Run with --apply (as root) to make this change.");
                }
                return if plan.errors.is_empty() { Ok(()) } else { bail!("this change can't run (see the errors above)") };
            }
            println!("{}", plan.execute(&root, &mut SystemRunner).map_err(anyhow::Error::msg)?);
            Ok(())
        }
        Some(GreeterAction::ApplyConfig { from }) => {
            let from = from.unwrap_or_else(crate::config::user_draft_path);
            let msg = crate::config::apply_config(&from).map_err(anyhow::Error::msg)?;
            println!("{msg}");
            Ok(())
        }
        Some(GreeterAction::Uninstall { apply, dry_run, package, removed_files }) => {
            let mut root = SysRoot::system();
            if removed_files {
                match uninstall::package_removal(root, &std::io::read_to_string(std::io::stdin())?) {
                    Some(after) => root = after,
                    None => return Ok(()),
                }
            }
            let plan = UninstallPlan::build(&root);
            println!("{}", plan.describe());
            if dry_run || manager::forced_dry_run() || !apply {
                if !apply && !dry_run && plan.changes() && plan.errors.is_empty() {
                    println!("{}", tf("To do this, run the command with sudo and {option}.", &[("option", &"--apply")]));
                }
                return if plan.errors.is_empty() { Ok(()) } else { bail!(t("Mandara Login can't be removed this way (see above).")) };
            }
            let said = plan.execute(&root, &mut SystemRunner).map_err(|e| anyhow::Error::msg(if package { format!("{e}\n{}", uninstall::choose_another()) } else { e }))?;
            println!("{said}");
            if let Some(note) = plan.restart_first().filter(|_| package) {
                println!("{note}");
            }
            Ok(())
        }
        Some(GreeterAction::List) => {
            print!("{}", manager::describe_list(&manager::detect(&SysRoot::system())));
            Ok(())
        }
        Some(GreeterAction::Use { name, dry_run, apply, compositor, install, refresh_only }) => {
            let exe = std::env::current_exe().unwrap_or_else(|_| "mandara".into());
            let root = SysRoot::system();
            if refresh_only && name != manager::MANDARA {
                bail!("--refresh-only refreshes Mandara Login only");
            }
            if refresh_only && !manager::mandara_selected(&root) {
                println!("Mandara Login isn't the login screen; nothing changed.");
                std::process::exit(mandara_install::installer::LOGIN_REFRESH_SKIPPED);
            }
            // A refresh without `--compositor` must keep Niri/Hyprland logins
            // on that kiosk: defaulting to Cage would replace a working one.
            let kiosk = match compositor.as_deref() {
                Some(name) => Kiosk::parse(name).ok_or_else(|| anyhow::anyhow!("unknown compositor {name:?} (cage, niri or hyprland)"))?,
                None => manager::detect(&root).greetd.command.as_deref().and_then(Kiosk::in_command).unwrap_or(Kiosk::Cage),
            };
            let mut plan = SwitchPlan::build(&root, &name, kiosk, exe.clone()).map_err(anyhow::Error::msg)?;
            if refresh_only {
                plan = plan.refresh_only(&root);
            }
            // `--install`: what's missing is installed first, so it no longer
            // blocks the plan.
            let missing = if install && !refresh_only { manager::missing_for(&root, plan.target, kiosk, plan.detection.family) } else { Vec::new() };
            let packages = manager::packages_for(&missing);
            let install_cmd = manager::install_command(&root, plan.detection.family, &packages).and_then(|argv| manager::as_root(&root, argv));
            if !packages.is_empty() {
                match &install_cmd {
                    Some(cmd) => {
                        println!("Installs first: {}\n$ {}", packages.join(" "), cmd.join(" "));
                        let resolved: Vec<String> = missing.iter().map(manager::Missing::describe).collect();
                        plan.errors.retain(|e| !resolved.contains(e));
                    }
                    None => println!("No known package manager: install {} yourself.", packages.join(" ")),
                }
            }
            println!("{}", plan.describe());
            if dry_run || manager::forced_dry_run() {
                println!("Dry run: nothing was changed.");
                return if plan.errors.is_empty() { Ok(()) } else { bail!("this switch can't run yet (see the errors above)") };
            }
            if let Some(cmd) = install_cmd {
                SystemRunner.run(&cmd).map_err(anyhow::Error::msg)?;
                // Plan again against what's installed now.
                plan = SwitchPlan::build(&root, &name, kiosk, exe).map_err(anyhow::Error::msg)?;
                if refresh_only {
                    plan = plan.refresh_only(&root);
                }
            }
            match plan.execute(&root, apply, &mut SystemRunner).map_err(anyhow::Error::msg)? {
                manager::Applied::Done(text) => println!("{text}"),
                // Callers (updates, the installer) tell "skipped" from "done"
                // by the exit status.
                manager::Applied::Skipped(text) => {
                    println!("{text}");
                    std::process::exit(mandara_install::installer::LOGIN_REFRESH_SKIPPED);
                }
            }
            Ok(())
        }
        Some(GreeterAction::Restore { which, dry_run, apply }) => {
            let root = SysRoot::system();
            let plan = RestorePlan::build(&root, &which).map_err(anyhow::Error::msg)?;
            println!("{}", plan.describe());
            if dry_run || manager::forced_dry_run() {
                println!("Dry run: nothing was changed.");
                return Ok(());
            }
            println!("{}", plan.execute(&root, apply, &mut SystemRunner).map_err(anyhow::Error::msg)?);
            Ok(())
        }
        Some(GreeterAction::Handoff { argv }) => {
            // Clap keeps a literal `--` out of trailing_var_arg when users
            // write `handoff -- niri-session`; strip one if present.
            let argv = if argv.first().is_some_and(|s| s == "--") { argv[1..].to_vec() } else { argv };
            crate::handoff::run(&argv)
        }
        Some(GreeterAction::PrepareConsole) => {
            crate::console::prepare_console();
            Ok(())
        }
        None => crate::run(crate::GreeterOptions {
            demo: args.demo,
            layer_shell: args.layer_shell.then_some(true),
            language: args.lang,
            theme: args.theme,
            background: args.background,
            look: args.look,
            scheme: args.scheme,
            autoplay: args.demo_autoplay,
        }),
    }
}
