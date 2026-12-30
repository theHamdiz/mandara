//! The compositors Mandara runs on, and where each distribution family
//! ships them: what `mandara install` offers when none is installed, or
//! installs for `--compositor NAME`.
//!
//! Only official repositories: a compositor a family carries only in a
//! third-party source (the AUR, Copr, a PPA, Gentoo's GURU) isn't offered
//! there, and the installer never adds a repository. Names were checked
//! against each family's repositories (Arch extra, Debian sid and Ubuntu
//! 26.04, Fedora 44, openSUSE Tumbleweed, Void, Alpine 3.24, FreeBSD 14's
//! and 15's package catalogues); where a
//! release may lack a package (Debian stable has no Hyprland), the
//! installer also asks the package manager before offering it
//! ([`crate::index::available_query`]).
//!
//! A new compositor (once `mandara setup` supports it) is one more entry
//! in [`SUPPORTED`].

use crate::family::Family;

/// Every supported compositor's name, for a message.
pub fn names() -> String {
    SUPPORTED.iter().map(|c| c.label).collect::<Vec<_>>().join(", ")
}

/// A compositor Mandara supports.
#[derive(Debug)]
pub struct Compositor {
    /// The name `mandara setup --compositor` takes.
    pub id: &'static str,
    /// Other names `--compositor` accepts for it.
    pub aliases: &'static [&'static str],
    /// How it is shown.
    pub label: &'static str,
    /// Programs whose presence means it is installed.
    pub programs: &'static [&'static str],
    /// Its package in each family's official repositories.
    pub packages: &'static [(Family, &'static str)],
}

/// Every supported compositor, in the order the installer recommends them
/// (the first one available is the default choice).
pub const SUPPORTED: &[Compositor] = &[
    // Plasma is an existing desktop session, not an extra standalone
    // compositor package the installer offers to add to another desktop.
    Compositor {
        id: "kwin",
        aliases: &["kde", "plasma"],
        label: "KWin (Plasma)",
        programs: &["kwin_wayland"],
        packages: &[],
    },
    Compositor {
        id: "mango",
        aliases: &["mangowm"],
        label: "MangoWM",
        programs: &["mango"],
        packages: &[(Family::Arch, "mangowm"), (Family::Alpine, "mangowm")],
    },
    Compositor {
        id: "niri",
        aliases: &[],
        label: "Niri",
        programs: &["niri"],
        packages: &[
            (Family::Arch, "niri"),
            (Family::Fedora, "niri"),
            (Family::Suse, "niri"),
            (Family::Void, "niri"),
            (Family::Alpine, "niri"),
            (Family::FreeBSD, "niri"),
        ],
    },
    Compositor {
        id: "hyprland",
        aliases: &["hypr"],
        label: "Hyprland",
        programs: &["Hyprland", "hyprland"],
        packages: &[
            (Family::Arch, "hyprland"),
            (Family::Debian, "hyprland"),
            (Family::Suse, "hyprland"),
            (Family::Alpine, "hyprland"),
            (Family::FreeBSD, "hyprland"),
        ],
    },
    Compositor {
        id: "sway",
        aliases: &[],
        label: "Sway",
        programs: &["sway"],
        packages: &[
            (Family::Arch, "sway"),
            (Family::Debian, "sway"),
            (Family::Fedora, "sway"),
            (Family::Suse, "sway"),
            (Family::Void, "sway"),
            (Family::Alpine, "sway"),
            (Family::FreeBSD, "sway"),
        ],
    },
    // River's classic line (0.3): Arch packages it as `river-classic`;
    // elsewhere `river` may be 0.4+, which Mandara can't drive.
    Compositor {
        id: "river",
        aliases: &[],
        label: "River Classic",
        programs: &["river"],
        packages: &[
            (Family::Arch, "river-classic"),
            (Family::FreeBSD, "river-classic"),
        ],
    },
    // Not packaged by any distribution yet: supported once installed.
    Compositor {
        id: "umbriel",
        aliases: &[],
        label: "Umbriel",
        programs: &["umbriel"],
        packages: &[],
    },
    // Only in its own packages (the AUR, a local Fedora build): supported
    // once installed. Mandara writes nothing into its configuration.
    Compositor {
        id: "aqueous",
        aliases: &[],
        label: "Aqueous",
        programs: &["aqueous"],
        packages: &[],
    },
    // Workspaces need labwc 0.8.3 or later (ext-workspace); Debian 13 has
    // 0.8.3. The installer writes nothing into its configuration.
    Compositor {
        id: "labwc",
        aliases: &[],
        label: "labwc",
        programs: &["labwc"],
        packages: &[
            (Family::Arch, "labwc"),
            (Family::Debian, "labwc"),
            (Family::Fedora, "labwc"),
            (Family::Suse, "labwc"),
            (Family::Void, "labwc"),
            (Family::Alpine, "labwc"),
            (Family::FreeBSD, "labwc"),
        ],
    },
    // COSMIC is a desktop session, like Plasma: supported where it is
    // installed, never added as a lone compositor.
    Compositor {
        id: "cosmic",
        aliases: &["cosmic-comp"],
        label: "COSMIC",
        programs: &["cosmic-comp"],
        packages: &[],
    },
    // DriftWM is installed by its own packages. The installer writes nothing
    // into its configuration.
    Compositor {
        id: "driftwm",
        aliases: &["drift"],
        label: "DriftWM",
        programs: &["driftwm"],
        packages: &[],
    },
    // Jay is in the AUR and CachyOS's repositories, not in Arch's own:
    // supported once installed. Mandara writes nothing into its
    // configuration.
    Compositor {
        id: "jay",
        aliases: &[],
        label: "Jay",
        programs: &["jay"],
        packages: &[],
    },
    // Pinnacle is built from source: supported once installed. Its config is
    // the user's own program, which Mandara never touches.
    Compositor {
        id: "pinnacle",
        aliases: &[],
        label: "Pinnacle",
        programs: &["pinnacle"],
        packages: &[],
    },
    // In the AUR (`sway-scroll`), Terra and overlays, not in a
    // distribution's own repositories: supported once installed. Another
    // program is called `scroll` too, so its message tool says it is here.
    Compositor {
        id: "scroll",
        aliases: &[],
        label: "scroll",
        programs: &["scrollmsg"],
        packages: &[],
    },
    // Set up by building it from your own config.h, so few distributions
    // package it (Alpine only in its testing repository). Mandara writes
    // nothing for it.
    Compositor {
        id: "dwl",
        aliases: &[],
        label: "dwl",
        programs: &["dwl"],
        packages: &[(Family::FreeBSD, "dwl")],
    },
    // Comes with PikaOS and as packages of its own project, in no
    // distribution's official repositories: supported once installed. Its
    // config is the user's own program, which Mandara never touches.
    Compositor {
        id: "zoolander",
        aliases: &[],
        label: "Zoolander",
        programs: &["zoolander"],
        packages: &[],
    },
];

impl Compositor {
    /// Its package on `family`, when an official repository carries it.
    pub fn package(&self, family: Family) -> Option<&'static str> {
        self.packages
            .iter()
            .find(|(f, _)| *f == family)
            .map(|(_, p)| *p)
    }

    /// Whether one of its programs is installed.
    pub fn installed(&self, has_program: impl Fn(&str) -> bool) -> bool {
        self.programs.iter().any(|p| has_program(p))
    }
}

/// The compositor `--compositor` names (its id or an alias).
pub fn by_name(name: &str) -> Option<&'static Compositor> {
    let name = name.to_ascii_lowercase();
    SUPPORTED
        .iter()
        .find(|c| c.id == name || c.aliases.contains(&name.as_str()))
}

/// Whether any supported compositor is installed.
pub fn any_installed(has_program: impl Fn(&str) -> bool) -> bool {
    SUPPORTED.iter().any(|c| c.installed(&has_program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setup_name_is_a_compositor() {
        for name in crate::args::COMPOSITORS {
            assert!(by_name(name).is_some(), "{name}");
        }
        for c in SUPPORTED {
            assert!(crate::args::COMPOSITORS.contains(&c.id), "{}", c.id);
            assert!(
                c.aliases
                    .iter()
                    .all(|a| crate::args::COMPOSITORS.contains(a)),
                "{}",
                c.id
            );
        }
        assert_eq!(by_name("HYPR").map(|c| c.id), Some("hyprland"));
        assert!(by_name("weston").is_none());
    }

    #[test]
    fn package_map() {
        let names = |family| {
            SUPPORTED
                .iter()
                .filter_map(|c| c.package(family).map(|p| (c.id, p)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(Family::Arch),
            [
                ("mango", "mangowm"),
                ("niri", "niri"),
                ("hyprland", "hyprland"),
                ("sway", "sway"),
                ("river", "river-classic"),
                ("labwc", "labwc")
            ]
        );
        assert_eq!(
            names(Family::Alpine),
            [
                ("mango", "mangowm"),
                ("niri", "niri"),
                ("hyprland", "hyprland"),
                ("sway", "sway"),
                ("labwc", "labwc")
            ]
        );
        assert_eq!(
            names(Family::Debian),
            [
                ("hyprland", "hyprland"),
                ("sway", "sway"),
                ("labwc", "labwc")
            ]
        );
        assert_eq!(
            names(Family::Fedora),
            [("niri", "niri"), ("sway", "sway"), ("labwc", "labwc")]
        );
        assert_eq!(
            names(Family::Suse),
            [
                ("niri", "niri"),
                ("hyprland", "hyprland"),
                ("sway", "sway"),
                ("labwc", "labwc")
            ]
        );
        assert_eq!(
            names(Family::Void),
            [("niri", "niri"), ("sway", "sway"), ("labwc", "labwc")]
        );
        assert_eq!(
            names(Family::FreeBSD),
            [
                ("niri", "niri"),
                ("hyprland", "hyprland"),
                ("sway", "sway"),
                ("river", "river-classic"),
                ("labwc", "labwc"),
                ("dwl", "dwl")
            ]
        );
        // Overlays and hand-built systems: nothing offered.
        for f in [
            Family::Gentoo,
            Family::Solus,
            Family::NixOS,
            Family::Unknown,
        ] {
            assert!(names(f).is_empty(), "{f}");
        }
    }

    #[test]
    fn the_message_names_every_compositor() {
        let names = super::names();
        for c in SUPPORTED {
            assert!(names.split(", ").any(|name| name == c.label), "{}: {names}", c.label);
        }
        assert!(names.ends_with("Jay, Pinnacle, scroll, dwl, Zoolander"), "{names}");
    }

    #[test]
    fn detection() {
        assert!(!any_installed(|_| false));
        assert!(any_installed(|p| p == "Hyprland"));
        assert!(any_installed(|p| p == "umbriel"));
        assert!(any_installed(|p| p == "kwin_wayland"));
        assert!(any_installed(|p| p == "aqueous"));
        assert!(any_installed(|p| p == "labwc"));
        assert!(any_installed(|p| p == "cosmic-comp"));
        assert!(any_installed(|p| p == "scrollmsg") && any_installed(|p| p == "dwl"));
        assert!(!any_installed(|p| p == "scroll"), "another program has that name");
        assert_eq!(
            by_name("labwc").unwrap().package(Family::Debian),
            Some("labwc")
        );
        assert_eq!(by_name("cosmic-comp").unwrap().id, "cosmic");
        assert!(
            by_name("COSMIC").unwrap().package(Family::Arch).is_none(),
            "a desktop session, not a lone compositor"
        );
        assert!(
            by_name("Aqueous").unwrap().package(Family::Arch).is_none(),
            "not in an official repository"
        );
        assert_eq!(by_name("plasma").unwrap().id, "kwin");
        assert!(by_name("hyprland").unwrap().installed(|p| p == "hyprland"));
        assert!(!by_name("niri").unwrap().installed(|p| p == "mango"));
    }
}
