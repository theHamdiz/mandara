//! The login console's colour, and `mandara greeter prepare-console`.
//!
//! Whenever the login VT is in text mode it shows the colour Mandara Login
//! itself starts from, so moving between the login screen, the desktop and
//! the console never flashes: the solid background of a `solid` login
//! screen, otherwise the look's base surface, else black. Everything that
//! paints the console (the greeter, the session handoff, the shell before
//! signing out or powering off, greetd's drop-in) reads it from the
//! system config, so they all agree.

use std::path::Path;

use mandara_services::vt::Rgb;
use mandara_theme::Color;

use crate::config::{BackgroundMode, GreeterConfig, SYSTEM_CONFIG};

/// The console colour for `cfg`: its solid background with `mode =
/// "solid"`, otherwise the theme's base surface (what the login screen
/// draws first, under any picture or animation).
pub fn fill_for(cfg: &GreeterConfig) -> Rgb {
    let base = crate::view::palette_for(cfg).surface_dim;
    let colour = if cfg.background.mode == BackgroundMode::Solid { Color::from_hex(cfg.background.solid.trim()).unwrap_or(base) } else { base };
    // The console has no alpha: a translucent solid shows over the base
    // surface, as the login screen draws it, and that over black.
    let [r, g, b, _] = colour.over(base).over(Color::from_rgba8(0, 0, 0, 255)).to_rgba8();
    Rgb { r, g, b }
}

/// The console colour of the login screen's config at `path`; black when
/// there is none (another login screen) or it can't be read.
pub fn fill_at(path: &Path) -> Rgb {
    GreeterConfig::load_from(path).map_or(Rgb::BLACK, |cfg| fill_for(&cfg))
}

/// The console colour of the installed login screen
/// ([`SYSTEM_CONFIG`]). A small file read: off the UI thread.
pub fn system_fill() -> Rgb {
    fill_at(Path::new(SYSTEM_CONFIG))
}

/// The VT greetd runs on: `[terminal] vt` when it is a number. `"next"`,
/// `"current"` and `"none"` name no fixed console, so there is nothing to
/// prepare ahead of greetd.
pub fn greetd_vt(config: &str) -> Option<u32> {
    let table: toml::Table = toml::from_str(config).ok()?;
    let vt = table.get("terminal")?.get("vt")?.as_integer()?;
    u32::try_from(vt).ok().filter(|vt| *vt > 0)
}

/// `mandara greeter prepare-console`: greetd's `ExecStartPre=` (as root)
/// blanks its VT in the login screen's colour before it starts, so the
/// boot messages and a cursor never show while the login screen loads.
/// Never fails: greetd must start whatever happens here.
pub fn prepare_console() {
    let Some(vt) = std::fs::read_to_string(crate::install::GREETD_CONFIG).ok().as_deref().and_then(greetd_vt) else { return };
    mandara_services::vt::blank_vt(vt, system_fill());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_solid_login_screen_paints_its_own_colour() {
        let mut cfg = GreeterConfig::default();
        cfg.background.mode = BackgroundMode::Solid;
        cfg.background.solid = "#123456".into();
        assert_eq!(fill_for(&cfg), Rgb { r: 0x12, g: 0x34, b: 0x56 });
        // An unreadable colour falls back to the theme's base surface.
        cfg.background.solid = "not a colour".into();
        let base = fill_for(&cfg);
        cfg.background.mode = BackgroundMode::Aurora;
        assert_eq!(fill_for(&cfg), base);
    }

    #[test]
    fn other_backdrops_take_the_looks_base_surface() {
        for (id, _, _) in crate::config::LOOKS {
            let mut cfg = GreeterConfig::default();
            assert!(cfg.apply_look(id), "{id}");
            let expected = if cfg.background.mode == BackgroundMode::Solid {
                Color::from_hex(cfg.background.solid.trim()).unwrap_or(crate::view::palette_for(&cfg).surface_dim)
            } else {
                crate::view::palette_for(&cfg).surface_dim
            };
            let base = crate::view::palette_for(&cfg).surface_dim;
            let [r, g, b, _] = expected.over(base).over(Color::from_rgba8(0, 0, 0, 255)).to_rgba8();
            assert_eq!(fill_for(&cfg), Rgb { r, g, b }, "{id}");
        }
    }

    /// A transparent solid shows the base surface underneath, as the login
    /// screen draws it, never black.
    #[test]
    fn a_translucent_solid_sits_on_the_base_surface() {
        let mut cfg = GreeterConfig::default();
        cfg.background.mode = BackgroundMode::Aurora;
        let base = fill_for(&cfg);
        assert_ne!(base, Rgb::BLACK, "the default theme's base isn't black");
        cfg.background.mode = BackgroundMode::Solid;
        cfg.background.solid = "#ffffff00".into();
        assert_eq!(fill_for(&cfg), base);
        // Half white over the base lands between the two.
        cfg.background.solid = "#ffffff80".into();
        let half = fill_for(&cfg);
        assert!(half.r > base.r && half.g > base.g && half.b > base.b);
    }

    #[test]
    fn meridian_fills_the_console_with_its_field() {
        let mut cfg = GreeterConfig::default();
        assert!(cfg.apply_look("meridian"));
        assert_eq!(cfg.background.mode, BackgroundMode::Solid);
        let [r, g, b, _] = Color::from_hex(cfg.background.solid.trim()).unwrap().to_rgba8();
        assert_eq!(fill_for(&cfg), Rgb { r, g, b });
    }

    #[test]
    fn no_login_screen_config_means_black() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(fill_at(&dir.path().join("greeter.toml")), Rgb::BLACK);
        let path = dir.path().join("broken.toml");
        std::fs::write(&path, "[background\nmode = ").unwrap();
        assert_eq!(fill_at(&path), Rgb::BLACK);
        std::fs::write(&path, "[background]\nmode = \"solid\"\nsolid = \"#0a0b0c\"\n").unwrap();
        assert_eq!(fill_at(&path), Rgb { r: 0x0a, g: 0x0b, b: 0x0c });
    }

    #[test]
    fn greetd_vt_is_a_fixed_console_only() {
        assert_eq!(greetd_vt("[terminal]\nvt = 1\n"), Some(1));
        assert_eq!(greetd_vt("[terminal]\nvt = 7\n[default_session]\ncommand = \"x\"\n"), Some(7));
        assert_eq!(greetd_vt("[terminal]\nvt = \"next\"\n"), None);
        assert_eq!(greetd_vt("[terminal]\nvt = \"current\"\n"), None);
        assert_eq!(greetd_vt("[terminal]\nvt = 0\n"), None);
        assert_eq!(greetd_vt("[terminal]\nvt = -2\n"), None);
        assert_eq!(greetd_vt("[default_session]\ncommand = \"x\"\n"), None);
        assert_eq!(greetd_vt("not toml ["), None);
    }
}
