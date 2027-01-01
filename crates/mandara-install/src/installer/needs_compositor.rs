//! Mandara is a shell for Wayland compositors: without one it knows, it can
//! never start. The installer settles this first ([`required_compositor`]):
//! one that works is there, or the person picked one to install, or the
//! install stops before it changed anything and says what to do.
//!
//! [`required_compositor`]: Installer::required_compositor

use super::*;

/// Where the documentation says how to get each compositor.
const COMPOSITOR_DOC: &str = "https://mandara.sh/docs/install.html#no-compositor-yet";
/// The option that installs Mandara without one.
const WITHOUT: &str = "--without-compositor";
/// Longest `river -version` may take, and most it may print.
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);
const VERSION_BYTES: usize = 1024;
const RIVER: &str = "river";
/// River's last line with the protocols Mandara needs.
const RIVER_CLASSIC: (u32, u32) = (0, 3);
/// Longest desktop name shown.
const MAX_DESKTOP_CHARS: usize = 40;
/// Desktops as people know them, where `$XDG_CURRENT_DESKTOP` differs.
const DESKTOPS: &[(&str, &str)] = &[("X-Cinnamon", "Cinnamon"), ("XFCE", "Xfce"), ("Budgie", "Budgie"), ("Pantheon", "Pantheon"), ("Unity", "Unity"), ("KDE", "Plasma (X11)")];

/// A compositor to install, and its package here.
pub(super) type Wanted = (&'static Compositor, &'static str);

impl Installer<'_> {
    /// Makes sure Mandara will have a compositor to run on, before anything
    /// changes: `None` when one is ready, or the one to install (the one
    /// `--compositor` or the setup screen names, after asking; else the one
    /// picked from a numbered list, never unattended). Otherwise an error:
    /// the install stops there. It goes on without one after
    /// `--without-compositor`, and where Mandara is installed already, so
    /// an update is never refused.
    pub(super) fn required_compositor(&mut self) -> Result<Option<Wanted>, String> {
        if self.args.without_compositor {
            return Ok(None);
        }
        if let Some(image) = self.facts.image {
            self.image_pending(image);
        }
        if let Some(c) = self.args.compositor.as_deref().and_then(compositors::by_name) {
            let Some(problem) = self.compositor_problem(c) else { return Ok(None) };
            let installed = c.installed(|p| self.has(p));
            let package = if installed || self.args.no_deps { None } else { self.compositor_package(c) };
            if let Some(package) = package
                && self.ask(&tf("{compositor} isn't installed. Install it now ({package}, from your distribution's repositories)?", &[("compositor", &c.label), ("package", &package)]), true)
            {
                return Ok(Some((c, package)));
            }
            self.say(Level::Step, t("Compositor"));
            self.say(Level::Warn, problem);
            if installed {
                return self.no_compositor(&[], None);
            }
            return self.no_compositor(&package.map(|p| (c, p)).into_iter().collect::<Vec<_>>(), Some(c));
        }
        if self.facts.running.is_some() && !self.in_newer_river() {
            return Ok(None);
        }
        let mut problems = Vec::new();
        for c in compositors::SUPPORTED {
            if c.installed(|p| self.has(p)) {
                let Some(problem) = self.compositor_problem(c) else { return Ok(None) };
                problems.push(problem);
            }
        }
        // Added to the next boot's image: pointed at it now, chosen after
        // the restart.
        if let Some(c) = compositors::SUPPORTED.iter().find(|c| self.arrives_with_next_boot(c)) {
            self.args.compositor = Some(c.id.to_string());
            return Ok(None);
        }
        self.say(Level::Step, t("Compositor"));
        self.say(Level::Warn, tf("Mandara runs on a Wayland compositor, and none it supports is ready here. It works with {compositors}.", &[("compositors", &compositors::names())]));
        for problem in problems {
            self.say(Level::Info, problem);
        }
        if let Some(desktop) = self.unsupported_desktop() {
            self.say(Level::Info, tf("You're using {desktop}, which Mandara can't run on. A compositor becomes another choice on your login screen.", &[("desktop", &desktop)]));
        }
        let listed = self.package_manager().is_none_or(|pm| index::can_be_asked(pm, &self.facts.root));
        let mut offered: Vec<Wanted> = Vec::new();
        let mut elsewhere: Vec<&'static str> = Vec::new();
        for c in compositors::SUPPORTED {
            // Existing Plasma sessions count, but a whole desktop isn't
            // offered as a compositor. One that is installed and can't be
            // used isn't fixed by installing it.
            if c.id == "kwin" || c.installed(|p| self.has(p)) {
                continue;
            }
            // Only some Debian and Ubuntu releases carry Hyprland: not
            // suggested before the package lists can confirm it.
            if c.id == "hyprland" && self.facts.family == Family::Debian && !listed {
                continue;
            }
            match self.compositor_package(c) {
                Some(p) => offered.push((c, p)),
                None => elsewhere.push(c.label),
            }
        }
        if offered.is_empty() || self.args.yes || self.args.no_deps {
            return self.no_compositor(&offered, None);
        }
        self.say(Level::Info, t("Mandara can install one for you:"));
        for (i, (c, package)) in offered.iter().enumerate() {
            let recommended = if i == 0 { " (recommended)" } else { "" };
            self.say(Level::Info, format!("  {}) {}{recommended} · {package}", i + 1, c.label));
        }
        self.say(Level::Info, format!("  0) {}", t("None: stop here, I'll install one myself")));
        if !elsewhere.is_empty() {
            self.say(Level::Detail, format!("not in {}'s repositories: {}", self.facts.os.display_name(), elsewhere.join(", ")));
        }
        if !listed {
            self.say(Level::Detail, "from Mandara's package table: the package databases aren't downloaded yet");
        }
        const QUESTION: &str = "Install which one?";
        const RECOMMENDED: usize = 1;
        let picked = if self.dry() {
            self.say(Level::Detail, format!("would ask: {QUESTION} [{RECOMMENDED}] (assuming {RECOMMENDED})"));
            Some(RECOMMENDED)
        } else {
            self.host.choose(QUESTION, offered.len(), RECOMMENDED)
        };
        match picked.and_then(|n| n.checked_sub(1)).and_then(|i| offered.get(i).copied()) {
            Some(wanted) => Ok(Some(wanted)),
            None => self.no_compositor(&offered, None),
        }
    }

    /// Whether `c`'s package waits in the next boot's image.
    fn arrives_with_next_boot(&self, c: &Compositor) -> bool {
        c.package(self.facts.family).is_some_and(|package| self.layer.pending.iter().any(|p| p == package))
    }

    /// Why Mandara can't run on `c` as it is, or `None` when it can.
    fn compositor_problem(&mut self, c: &Compositor) -> Option<String> {
        if self.facts.running == Some(c.id) {
            return if c.id == RIVER { self.newer_river() } else { None };
        }
        if !c.installed(|p| self.has(p)) {
            if self.arrives_with_next_boot(c) {
                return None;
            }
            return Some(tf("{compositor} isn't installed.", &[("compositor", &c.label)]));
        }
        match c.id {
            "kwin" => self.plasma_session_hint(),
            RIVER => self.newer_river(),
            _ => None,
        }
    }

    /// Whether this very session is a River without what Mandara needs.
    fn in_newer_river(&mut self) -> bool {
        self.facts.running == Some(RIVER) && self.newer_river().is_some()
    }

    /// River 0.4 and later dropped what Mandara needs; both lines call
    /// their program `river`.
    fn newer_river(&mut self) -> Option<String> {
        let out = self.run(Cmd::new(&["river", "-version"]).io(Io::Capture).bounded(VERSION_TIMEOUT, VERSION_BYTES))?;
        let version = river_version(&out.stdout).or_else(|| river_version(&out.stderr))?;
        (version > RIVER_CLASSIC).then(|| tf("River {version} is installed, but Mandara needs River Classic ({classic}).", &[("version", &format!("{}.{}", version.0, version.1)), ("classic", &format!("{}.{}", RIVER_CLASSIC.0, RIVER_CLASSIC.1))]))
    }

    /// The desktop in use, when Mandara can't run on it: never a supported
    /// compositor's name, whose session this terminal may know only half.
    fn unsupported_desktop(&self) -> Option<String> {
        if self.facts.running.is_some() {
            return None;
        }
        let names: Vec<&str> = self.facts.desktop.split(':').filter(|d| !d.is_empty()).collect();
        let known = names.iter().find_map(|name| DESKTOPS.iter().find(|(id, _)| id.eq_ignore_ascii_case(name)));
        let shown = match known {
            Some((id, _)) if *id == "KDE" && !self.facts.x11 => return None,
            Some((_, shown)) => shown,
            None => *names.last()?,
        };
        let plain = shown.chars().count() <= MAX_DESKTOP_CHARS && shown.chars().all(|c| c.is_alphanumeric() || " -_.()".contains(c));
        (plain && !names.iter().any(|n| !n.eq_ignore_ascii_case("KDE") && compositors::by_name(n).is_some())).then(|| shown.to_string())
    }

    /// What to do about the missing compositor (`named`, or any): let the
    /// installer add one of `offered`, or install one by hand. Then stops,
    /// unless Mandara is here already.
    fn no_compositor(&mut self, offered: &[Wanted], named: Option<&Compositor>) -> Result<Option<Wanted>, String> {
        if let Some((first, package)) = offered.first() {
            if !self.args.no_deps {
                let option = format!("--compositor {}", first.id);
                self.say(Level::Info, tf("To have it installed for you, run the same command again with this at the end: {option}", &[("option", &option)]));
                if offered.len() > 1 {
                    let others: Vec<&str> = offered[1..].iter().map(|(c, _)| c.id).collect();
                    self.say(Level::Info, tf("The others you can name there: {compositors}", &[("compositors", &others.join(", "))]));
                }
            }
            if let Some(command) = self.by_hand(package) {
                self.say(Level::Info, tf("Or install it yourself, then run the same command again: {command}", &[("command", &command)]));
            }
        } else {
            if let Some(c) = named.filter(|_| !self.args.no_deps) {
                self.say(Level::Info, tf("{system}'s own repositories don't have {compositor}.", &[("system", &self.facts.os.display_name()), ("compositor", &c.label)]));
            }
            self.say(Level::Info, t("Install a supported compositor, then run the same command again."));
        }
        self.say(Level::Info, tf("How to get each one: {address}", &[("address", &COMPOSITOR_DOC)]));
        if self.dry() {
            self.say(Level::Warn, t("A real run stops here."));
            return Ok(None);
        }
        if self.paths.binary().exists() {
            self.say(Level::Warn, t("Mandara is installed already, so this goes on."));
            return Ok(None);
        }
        self.say(Level::Info, tf("To install Mandara now and add a compositor later, use {option}.", &[("option", &WITHOUT)]));
        Err(t("Mandara wasn't installed, and nothing was changed.").into())
    }

    /// The command a person would type to install `package` here.
    fn by_hand(&self, package: &str) -> Option<String> {
        let argv = match self.facts.image {
            Some(image) => image.add_argv(&[package])?,
            None => self.package_manager()?.by_hand_argv(package),
        };
        Some(self.root_hint(&argv))
    }

    /// `c`'s package on this system: in the family's table, and in the
    /// repositories when the package manager can say so quickly.
    fn compositor_package(&mut self, c: &Compositor) -> Option<&'static str> {
        let package = c.package(self.facts.family)?;
        // The image's own tool resolves it when the transaction runs.
        if let Some(image) = self.facts.image {
            return image.takes_packages().then_some(package);
        }
        let pm = self.package_manager()?;
        // Databases that were never downloaded can't be asked; they are
        // brought up to date before anything is installed.
        if index::can_be_asked(pm, &self.facts.root)
            && let Some((argv, available)) = index::available_query(pm, package)
            && let Some(out) = self.run(Cmd::from_argv(argv).env("LC_ALL", "C").io(Io::Capture))
        {
            return available(&out).then_some(package);
        }
        Some(package)
    }

    /// Installs `c` (and its desktop portal, when it has one) from the
    /// distribution's own repositories, then points `mandara setup` at it.
    /// Mandara isn't installed without it.
    pub(super) fn install_compositor(&mut self, c: &Compositor, package: &str) -> Result<(), String> {
        self.say(Level::Step, "Installing a compositor");
        let installed = match self.facts.image {
            Some(image) => self.image_compositor(image, c, package),
            None => self.package_manager().is_some_and(|pm| self.as_root(Cmd::from_argv(pm.install_argv(&[package])))),
        };
        if !installed {
            if self.paths.binary().exists() {
                self.say(Level::Warn, tf("{compositor} isn't installed.", &[("compositor", &c.label)]));
                return Ok(());
            }
            return Err(tf("{compositor} couldn't be installed, so Mandara wasn't installed either.", &[("compositor", &c.label)]));
        }
        self.args.compositor = Some(c.id.to_string());
        if self.facts.image.is_some() {
            return Ok(());
        }
        if !self.dry() {
            self.say(Level::Ok, format!("{} ({package})", c.label));
        }
        let Some(pm) = self.package_manager() else { return Ok(()) };
        for portal in packages::portal_packages(self.facts.family, |p| c.programs.contains(&p)) {
            if self.as_root(Cmd::from_argv(pm.install_argv(&[portal])).io(Io::Quiet)) && !self.dry() {
                self.say(Level::Ok, portal);
            }
        }
        self.say(Level::Detail, format!("pick {} on your login screen to start it", c.label));
        Ok(())
    }

    /// How to get to Mandara from a session it can't run on: the last
    /// thing the installer says instead of the command that starts it. Names
    /// a compositor Mandara can run on, as [`Self::required_compositor`]
    /// judges them.
    pub(super) fn where_to_log_in(&mut self) -> Option<String> {
        if self.facts.running.is_some() && !self.in_newer_river() {
            return None;
        }
        let named = self.args.compositor.as_deref().and_then(compositors::by_name);
        let usable = named.or_else(|| compositors::SUPPORTED.iter().find(|c| c.installed(|p| self.has(p)) && self.compositor_problem(c).is_none()));
        let Some(c) = usable else {
            return Some(t("Install a supported compositor, then choose it on your login screen to use Mandara.").to_string());
        };
        let session = if c.id == "kwin" { "Plasma (Wayland)" } else { c.label };
        if let Some(desktop) = self.unsupported_desktop() {
            return Some(tf("You're using {desktop} now, where Mandara can't run. Log out and choose {session} on your login screen.", &[("desktop", &desktop), ("session", &session)]));
        }
        // A nameless X11 session, or the River in use.
        (self.facts.x11 || self.facts.running.is_some()).then(|| tf("Mandara can't run in this session. Log out and choose {session} on your login screen.", &[("session", &session)]))
    }
}

/// `0.4` of `0.4.0-dev`: River prints its version alone.
fn river_version(printed: &str) -> Option<(u32, u32)> {
    let mut parts = printed.split_whitespace().next_back()?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}
