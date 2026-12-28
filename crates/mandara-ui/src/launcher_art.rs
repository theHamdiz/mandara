//! Colour launcher artwork, embedded as SVG and decoded only when drawn.

use std::path::Path;

/// A shipped alternative to the phoenix launcher button.
pub struct LauncherIcon {
    /// Stable configuration value, separate from system icon-theme names.
    pub spec: &'static str,
    /// Descriptive file name shown in the chooser.
    pub name: &'static str,
    /// Embedded resource key understood by the sized icon decoder.
    pub path: &'static str,
    bytes: &'static [u8],
}

macro_rules! icon {
    ($name:literal) => {
        LauncherIcon {
            spec: concat!("mandara:", $name),
            name: $name,
            path: concat!("bundled-launcher/", $name, ".svg"),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/launcher-icons/", $name, ".svg")),
        }
    };
}

/// The chooser's alternatives; reading this table does not decode any image.
pub const ICONS: &[LauncherIcon] = &[
    icon!("amethyst-medallion"),
    icon!("violet-woven-diamond"),
    icon!("violet-clover"),
    icon!("golden-sunwheel"),
    icon!("scarlet-quatrefoil"),
    icon!("leaf-pinwheel"),
    icon!("teal-hourglass"),
    icon!("coral-knot"),
    icon!("blue-whorl"),
    icon!("golden-rosette"),
    icon!("pink-rosette"),
    icon!("turquoise-weave"),
    icon!("lilac-lattice"),
];

/// Sized resource key for the existing phoenix artwork.
pub const PHOENIX_PATH: &str = "bundled-launcher/phoenix.png";

/// An app Mandara works with, and its project's own icon (see COPYRIGHT.md):
/// it shows where the app isn't installed, or was installed without it.
pub struct PartnerApp {
    /// The icon name in its desktop entry, which is its windows' app id too.
    pub id: &'static str,
    /// Sized resource key for the icon.
    pub path: &'static str,
    bytes: &'static [u8],
    /// Text that means this app in English settings and release notes.
    mention: &'static str,
}

impl PartnerApp {
    /// Whether an English text (a setting's, a release note's) names the app.
    pub fn named_in(&self, text: &str) -> bool {
        text.contains(self.mention)
    }
}

macro_rules! partner {
    ($id:literal, $file:literal, $mention:literal) => {
        PartnerApp {
            id: $id,
            path: concat!("bundled-app/", $file),
            bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/apps/", $file)),
            mention: $mention,
        }
    };
}

/// The Files app; its index, skwird, counts as a mention of it.
pub const SKWIR: PartnerApp = partner!("org.skwir.skwir", "skwir.svg", "skwir");
/// The Music app.
pub const PLAYHEAD: PartnerApp = partner!("playhead", "playhead.png", "Playhead");
/// con, a terminal. Its name alone is an everyday word, so its project's
/// address is the mention.
pub const CON: PartnerApp = partner!("co.nowledge.con", "con.png", "nowledge-co/con-terminal");

/// Every app whose icon Mandara carries.
pub const PARTNER_APPS: [PartnerApp; 3] = [SKWIR, PLAYHEAD, CON];

/// The carried icon for an icon name or app id.
pub(crate) fn partner_icon(name: &str) -> Option<&'static str> {
    PARTNER_APPS.iter().find(|app| app.id.eq_ignore_ascii_case(name)).map(|app| app.path)
}

/// Bytes of a carried app icon.
pub(crate) fn partner_asset(path: &Path) -> Option<&'static [u8]> {
    PARTNER_APPS.iter().find(|app| path == Path::new(app.path)).map(|app| app.bytes)
}

/// Resolves a configuration value without allocating or consulting the disk.
pub fn find(spec: &str) -> Option<&'static LauncherIcon> {
    ICONS.iter().find(|icon| icon.spec == spec)
}

/// Bytes for a sized embedded resource; ordinary paths keep the file loader.
pub(crate) fn asset(path: &Path) -> Option<&'static [u8]> {
    let path = path.to_str()?;
    if path == PHOENIX_PATH {
        return Some(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brand/mandara-256.png")));
    }
    if let Some(bytes) = partner_asset(Path::new(path)) {
        return Some(bytes);
    }
    ICONS.iter().find(|icon| icon.path == path).map(|icon| icon.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partner_apps_are_found_by_id_and_by_mention() {
        for app in &PARTNER_APPS {
            assert_eq!(partner_icon(&app.id.to_uppercase()), Some(app.path));
            assert_eq!(asset(Path::new(app.path)), Some(app.bytes));
        }
        assert!(partner_icon("con").is_none(), "too common a name to claim");
        let named = |text: &str| PARTNER_APPS.iter().filter(|app| app.named_in(text)).map(|app| app.id).collect::<Vec<_>>();
        assert_eq!(named("Files finds skwir and Music finds Playhead"), ["org.skwir.skwir", "playhead"]);
        assert_eq!(named("[con](https://github.com/nowledge-co/con-terminal) follows your colors"), ["co.nowledge.con"]);
        assert!(named("Icons, containers and connections").is_empty());
    }

    #[test]
    fn alternatives_are_distinct_self_contained_drawings() {
        for (i, icon) in ICONS.iter().enumerate() {
            assert!(!icon.name.to_ascii_lowercase().contains("pik"));
            assert_eq!(find(icon.spec).unwrap().path, icon.path);
            assert_eq!(asset(Path::new(icon.path)), Some(icon.bytes));
            for previous in &ICONS[..i] {
                assert_ne!(icon.spec, previous.spec);
                assert_ne!(icon.bytes, previous.bytes, "duplicate artwork: {}", icon.name);
            }
            let tree = usvg::Tree::from_data(icon.bytes, &usvg::Options::default()).unwrap();
            assert!(tree.root().has_children(), "{} is empty", icon.name);
            assert!(!std::str::from_utf8(icon.bytes).unwrap().contains("href="), "{} references another file", icon.name);
        }
        assert!(find("mandara:missing").is_none());
        assert!(asset(Path::new("/tmp/phoenix.png")).is_none());
    }
}
