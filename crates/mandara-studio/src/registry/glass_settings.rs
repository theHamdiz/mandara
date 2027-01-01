//! What liquid glass takes over: while a surface is made of it,
//! `[style.glass]` decides how clear it is, and the surface's own opacity,
//! blur and material wait for another design language.

use mandara_config::ShellConfig;
use mandara_config::desktop::{DesignLanguage, GlassStyle, WallpaperFill, effective_wallpaper};
use mandara_i18n::tk;

/// Shown in place of such a setting.
pub const DECIDES: &str = tk("Liquid glass decides how clear this is: Themes → Liquid glass");

/// Whether the surfaces `made` picks are drawn as glass under `cfg`. Without a
/// wallpaper to bend, or over a tiled one, they keep what was set for them.
pub fn covers(cfg: &ShellConfig, made: impl Fn(&GlassStyle) -> bool) -> bool {
    let w = &cfg.wallpaper;
    cfg.style.language == DesignLanguage::LiquidGlass
        && made(&cfg.style.glass)
        && w.enabled
        && w.fill != WallpaperFill::Tile
        && effective_wallpaper(w.path.as_ref(), &w.variants, None, cfg.theme.mode.is_dark()).is_some()
}

pub(super) fn locked(path: &str, cfg: &ShellConfig) -> Option<&'static str> {
    let taken = match path {
        "/bar/opacity" | "/side_bars/opacity" | "/side_bars/glass" | "/dock/opacity" | "/dock/blur" | "/dock/material" | "/dock/gloss" | "/dock/refraction" => covers(cfg, |glass| glass.bars),
        "/panels/opacity" | "/panels/menu_translucent" | "/panels/menu_opacity" | "/sidebar/look/opacity" | "/notifications/opacity" | "/osd/opacity" | "/desktop/menu/opacity" => covers(cfg, |glass| glass.panels),
        // Both of them show it.
        "/bar/blur" | "/panels/surface_blur" | "/panels/blur_intensity" => covers(cfg, |glass| glass.bars && glass.panels),
        _ => false,
    };
    taken.then_some(DECIDES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_waits_only_while_the_surface_is_glass() {
        let mut cfg = ShellConfig::default();
        cfg.wallpaper.path = Some("/one.png".into());
        assert_eq!(locked("/bar/opacity", &cfg), None, "another language");
        cfg.style.language = DesignLanguage::LiquidGlass;
        for path in ["/bar/opacity", "/dock/opacity", "/panels/opacity", "/osd/opacity", "/bar/blur"] {
            assert_eq!(locked(path, &cfg), Some(DECIDES), "{path}");
        }
        assert_eq!(locked("/bar/height", &cfg), None);
        cfg.style.glass.panels = false;
        assert_eq!((locked("/panels/opacity", &cfg), locked("/bar/blur", &cfg)), (None, None));
        assert_eq!(locked("/bar/opacity", &cfg), Some(DECIDES));
        cfg.wallpaper.fill = WallpaperFill::Tile;
        assert_eq!(locked("/bar/opacity", &cfg), None, "nothing to bend");
    }
}
