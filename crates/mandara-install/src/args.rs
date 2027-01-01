//! `mandara install` / `mandara uninstall` arguments.

use std::path::PathBuf;

use clap::Args;

/// Compositor names `--compositor` accepts (passed on to `mandara setup`).
pub const COMPOSITORS: &[&str] = &[
    "mango",
    "mangowm",
    "niri",
    "hyprland",
    "hypr",
    "umbriel",
    "sway",
    "river",
    "kwin",
    "kde",
    "plasma",
    "aqueous",
    "labwc",
    "cosmic",
    "cosmic-comp",
    "driftwm",
    "drift",
    "jay",
    "pinnacle",
    "scroll",
    "dwl",
    "zoolander",
];

#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallArgs {
    /// Install that release (downloaded and checksum-verified) instead of
    /// this binary.
    #[arg(long, value_name = "X.Y.Z", conflicts_with = "latest")]
    pub version: Option<String>,
    /// Install the latest release (downloaded and checksum-verified)
    /// instead of this binary.
    #[arg(long)]
    pub latest: bool,
    /// Build from source (installs Rust and build tools): the checkout this
    /// binary was built in, the current folder if it is one, else a clone
    /// in ~/.local/share/mandara/src.
    #[arg(long)]
    pub from_source: bool,
    /// Install into DIR/bin (default ~/.local).
    #[arg(long, value_name = "DIR")]
    pub prefix: Option<PathBuf>,
    /// Don't install system packages.
    #[arg(long)]
    pub no_deps: bool,
    /// Don't start Mandara with your compositor.
    #[arg(long)]
    pub no_autostart: bool,
    /// Keep your login screen (default: switch to Mandara Login, after asking).
    #[arg(long)]
    pub no_greeter: bool,
    /// Don't install skwir, Mandara's Files app (Studio → About can
    /// install it later).
    #[arg(long, help = mandara_i18n::t("Don't install skwir, Mandara's Files app (Studio → About can install it later)."))]
    pub no_skwir: bool,
    /// Don't install Playhead, Mandara's Music app (Studio → About can
    /// install it later).
    #[arg(long, help = mandara_i18n::t("Don't install Playhead, Mandara's Music app (Studio → About can install it later)."))]
    pub no_playhead: bool,
    /// Also install con, a terminal (Studio → Applications can install it
    /// later).
    #[arg(long, help = mandara_i18n::t("Also install con, a terminal (Studio → Applications can install it later)."))]
    pub con: bool,
    /// Don't install Mandara's icon set, Colloid (Studio → Maintenance can
    /// install it later).
    #[arg(long, help = mandara_i18n::t("Don't install Mandara's icon set, Colloid (Studio → Maintenance can install it later)."))]
    pub no_icons: bool,
    /// mango, niri, hyprland, umbriel, sway, river, kwin, aqueous, labwc, cosmic, driftwm, jay, pinnacle, scroll, dwl or zoolander (default: detected).
    /// Missing compositors can be installed after asking. KWin requires an
    /// existing Plasma installation.
    #[arg(long, value_name = "NAME", value_parser = clap::builder::PossibleValuesParser::new(COMPOSITORS),
        help = mandara_i18n::t("Compositor (default: detected)"),
        long_help = mandara_i18n::t("Choose mango, niri, hyprland, umbriel, sway, river, kwin, aqueous, labwc, cosmic, driftwm, jay, pinnacle, scroll, dwl or zoolander (default: detected). Missing compositors can be installed after asking. KWin requires an existing Plasma installation."))]
    pub compositor: Option<String>,
    /// Install even though no compositor Mandara supports is installed: you
    /// add one later.
    #[arg(long, conflicts_with = "compositor", help = mandara_i18n::t("Install even when no supported compositor is installed (you add one later)."))]
    pub without_compositor: bool,
    /// GitHub repository releases and sources come from (default
    /// theHamdiz/mandara, or $MANDARA_REPO). $MANDARA_RELEASE_BASE=<url>
    /// uses a mirror (needs --version).
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Option<String>,
    /// Show everything that would happen; change nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Don't ask: take every default answer.
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// Opt out when the release's published checksum is unavailable or
    /// doesn't match this binary.
    #[arg(long, help = mandara_i18n::t("Install this binary even when its published checksum is unavailable or doesn't match."))]
    pub no_verify: bool,
    /// Also install a companion beside `mandara`, the same version
    /// (repeatable): `agent`, the on-device AI agent (`mandara-agent`);
    /// `wallgen`, the wallpaper generator (`mandara-wallgen`); `boot-look`,
    /// Boot look (`mandara-boot-look`).
    /// Companions already installed are always kept in step.
    #[arg(long = "companion", value_name = "ID", value_parser = clap::builder::PossibleValuesParser::new(companion_ids()))]
    pub companion: Vec<String>,
    /// Remove Mandara instead (same as `mandara uninstall`).
    #[arg(long)]
    pub uninstall: bool,
}

/// The ids `--companion` accepts.
fn companion_ids() -> Vec<&'static str> {
    mandara_version::companions::ALL.iter().map(|c| c.id).collect()
}

#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub struct UninstallArgs {
    /// The prefix Mandara was installed into (default ~/.local).
    #[arg(long, value_name = "DIR")]
    pub prefix: Option<PathBuf>,
    /// Show what would be removed; change nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Leave Mandara Login as the login screen. Without this, the login
    /// screen used before it comes back.
    #[arg(long, help = mandara_i18n::t("Keep Mandara Login as your login screen. Otherwise the one you used before comes back."))]
    pub keep_login_screen: bool,
}

impl InstallArgs {
    /// `--version`, without a leading `v`.
    pub fn wanted_version(&self) -> Option<String> {
        self.version
            .as_deref()
            .map(|v| v.trim().trim_start_matches('v').to_string())
            .filter(|v| !v.is_empty())
    }
}

impl From<&InstallArgs> for UninstallArgs {
    fn from(a: &InstallArgs) -> Self {
        UninstallArgs {
            prefix: a.prefix.clone(),
            dry_run: a.dry_run,
            keep_login_screen: a.no_greeter,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::{Parser, Subcommand};

    use super::*;

    #[derive(Parser, Debug)]
    #[command(name = "mandara", version)]
    struct Cli {
        #[command(subcommand)]
        cmd: Cmd,
    }

    #[derive(Subcommand, Debug)]
    enum Cmd {
        Install(InstallArgs),
        Uninstall(UninstallArgs),
    }

    fn install(args: &[&str]) -> Result<InstallArgs, clap::Error> {
        let cli = Cli::try_parse_from(["mandara", "install"].iter().chain(args))?;
        match cli.cmd {
            Cmd::Install(a) => Ok(a),
            Cmd::Uninstall(_) => unreachable!(),
        }
    }

    #[test]
    fn parses_every_flag() {
        let a = install(&[
            "--version",
            "v0.3.1",
            "--prefix",
            "/opt/m",
            "--no-deps",
            "--no-autostart",
            "--no-greeter",
            "--no-skwir",
            "--no-playhead",
            "--con",
            "--no-icons",
            "--compositor",
            "niri",
            "--repo",
            "me/fork",
            "--dry-run",
            "-y",
        ])
        .unwrap();
        assert_eq!(a.wanted_version().as_deref(), Some("0.3.1"));
        assert_eq!(a.prefix.as_deref(), Some(std::path::Path::new("/opt/m")));
        assert!(a.no_deps && a.no_autostart && a.no_greeter && a.no_skwir && a.no_playhead && a.con && a.no_icons && a.dry_run && a.yes);
        assert_eq!(a.compositor.as_deref(), Some("niri"));
        assert_eq!(a.repo.as_deref(), Some("me/fork"));
        let a = install(&[
            "--from-source",
            "--uninstall",
            "--yes",
            "--prefix=/x",
            "--compositor=hyprland",
        ])
        .unwrap();
        assert!(a.from_source && a.uninstall && a.yes && !a.no_skwir && !a.no_playhead && !a.con);
        assert_eq!(a.compositor.as_deref(), Some("hyprland"));
        assert_eq!(install(&[]).unwrap(), InstallArgs::default());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(install(&["--compositor", "weston"]).is_err());
        assert_eq!(
            install(&["--compositor", "sway"])
                .unwrap()
                .compositor
                .as_deref(),
            Some("sway")
        );
        assert!(install(&["--version", "1.0.0", "--latest"]).is_err());
        assert!(install(&["--bogus"]).is_err());
        assert!(install(&["--prefix"]).is_err());
    }

    #[test]
    fn companions_are_repeatable_and_checked() {
        assert_eq!(install(&["--companion", "agent"]).unwrap().companion, ["agent"]);
        assert_eq!(install(&["--companion=agent", "--companion", "agent"]).unwrap().companion, ["agent", "agent"]);
        assert!(install(&["--companion", "nope"]).is_err());
        assert!(install(&["--companion"]).is_err());
        assert!(install(&[]).unwrap().companion.is_empty());
    }

    #[test]
    fn uninstall_args() {
        let cli =
            Cli::try_parse_from(["mandara", "uninstall", "--dry-run", "--keep-login-screen", "--prefix", "/p"]).unwrap();
        let Cmd::Uninstall(u) = cli.cmd else { panic!() };
        assert!(u.dry_run && u.keep_login_screen);
        assert_eq!(u.prefix.as_deref(), Some(std::path::Path::new("/p")));
        let from = UninstallArgs::from(&InstallArgs {
            uninstall: true,
            dry_run: true,
            ..Default::default()
        });
        assert!(from.dry_run && from.prefix.is_none());
    }

    #[test]
    fn clap_definition_is_consistent() {
        use clap::CommandFactory as _;
        Cli::command().debug_assert();
    }

    #[test]
    fn compositor_help_explains_the_plasma_requirement() {
        use clap::CommandFactory as _;
        let cli = Cli::command();
        let command = cli.find_subcommand("install").unwrap();
        let help = command
            .get_arguments()
            .find(|argument| argument.get_id() == "compositor")
            .unwrap()
            .get_long_help()
            .unwrap()
            .to_string();
        assert!(help.contains("KWin requires an existing Plasma installation."));
        let names: Vec<&str> = help.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        for compositor in crate::compositors::SUPPORTED {
            assert!(names.contains(&compositor.id), "{} is missing: {help}", compositor.id);
            assert!(COMPOSITORS.contains(&compositor.id), "{} isn't accepted", compositor.id);
        }
    }
}
