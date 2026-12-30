//! Studio refinements reuse the shell's control definitions and ranges.

use mandara_config::backdrop::{BackdropCaps, BackdropPolicy, WallpaperFrostUsage};
use mandara_config::studio::ranges;
use mandara_config::surfaces::SurfaceBlur;
use mandara_i18n::tk;

use super::{Control, Section, Setting, s, span};

pub(crate) const GROUP: &str = tk("Studio design");

thread_local! {
    static CLIENT_CONTROLS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static BLUR: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

pub(super) fn set_client_controls(client: bool) {
    CLIENT_CONTROLS.with(|value| value.set(client));
}

pub(super) fn set_blur_support(on: bool) {
    BLUR.with(|value| value.set(on));
}

pub(super) fn locked(path: &str, cfg: &mandara_config::ShellConfig) -> Option<&'static str> {
    locked_with_blur(path, cfg, BLUR.with(std::cell::Cell::get))
}

fn locked_with_blur(
    path: &str,
    cfg: &mandara_config::ShellConfig,
    blur_supported: bool,
) -> Option<&'static str> {
    if matches!(
        path,
        "/bar/blur" | "/studio/frame/blur" | "/studio/frame/sidebar_blur"
    ) && !blur_supported
    {
        return Some(tk("Your compositor doesn't offer blur to apps"));
    }
    if path == "/panels/menu_opacity" && !cfg.panels.menu_translucent {
        return Some(tk("Turn on Glass menu first"));
    }
    if matches!(path, "/panels/surface_blur" | "/panels/blur_intensity") {
        let demand = BackdropPolicy::for_session(
            cfg,
            BackdropCaps {
                live_blur: blur_supported,
            },
        )
        .frost_demand();
        match demand.usage {
            WallpaperFrostUsage::SupersededByLiveBlur => {
                return Some(tk(
                    "Your compositor blurs the glass menu live; this only adjusts the frosted wallpaper fallback",
                ));
            }
            WallpaperFrostUsage::Unused => {
                return Some(tk(
                    "Turn on Glass menu or Frosted glass side bars first",
                ));
            }
            WallpaperFrostUsage::Active
                if path == "/panels/blur_intensity"
                    && cfg.panels.surface_blur != SurfaceBlur::Frost =>
            {
                return Some(tk("Choose Custom under Glass blur first"));
            }
            WallpaperFrostUsage::Active => {}
        }
    }
    if matches!(
        path,
        "/studio/frame/header_accent"
            | "/studio/frame/title_height"
            | "/studio/frame/controls_at_start"
    ) && !CLIENT_CONTROLS.with(std::cell::Cell::get)
    {
        Some(tk("Your compositor draws Studio's title bar."))
    } else {
        None
    }
}

/// A blur that is on but has nothing to show through, in place of its help.
pub(super) fn note(path: &str, cfg: &mandara_config::ShellConfig) -> Option<&'static str> {
    let clear = |opacity: f32| opacity < 1.0;
    let frame = cfg.studio.as_deref().map(|s| &s.frame);
    match path {
        "/bar/blur"
            if cfg.bar().blur
                && !BackdropPolicy::for_session(cfg, BackdropCaps { live_blur: true })
                    .any_live_blur_visible() =>
        {
            Some(tk(
                "Lower the bar's or the panels' opacity to see the blur through them",
            ))
        }
        "/studio/frame/blur" if frame.is_some_and(|f| f.blur && !clear(f.opacity)) => {
            Some(tk("Lower the window opacity to see the blur through it"))
        }
        "/studio/frame/sidebar_blur"
            if frame.is_some_and(|f| f.sidebar_blur && !clear(f.sidebar_opacity)) =>
        {
            Some(tk("Lower the sidebar opacity to see the blur through it"))
        }
        _ => None,
    }
}

/// Only settings used inside Studio are mirrored; desktop-only controls stay out.
const MIRRORS: &[(&str, &str)] = &[
    ("/style/radius_scale", "/studio/style/radius_scale"),
    ("/style/shadows", "/studio/style/shadows"),
    ("/style/ink/outline", "/studio/style/ink/outline"),
    ("/style/ink/shadow", "/studio/style/ink/shadow"),
    ("/style/ink/texture", "/studio/style/ink/texture"),
    ("/style/slider_design", "/studio/style/slider_design"),
    ("/style/slider_handle", "/studio/style/slider_handle"),
    ("/style/button_design", "/studio/style/button_design"),
    ("/style/toggle_design", "/studio/style/toggle_design"),
    ("/style/input_design", "/studio/style/input_design"),
    ("/style/chip_design", "/studio/style/chip_design"),
    ("/style/progress_design", "/studio/style/progress_design"),
    ("/style/surface_corners", "/studio/style/surface_corners"),
    ("/style/card_style", "/studio/style/card_style"),
    ("/theme/mode", "/studio/theme/mode"),
    ("/theme/source/variant", "/studio/theme/variant"),
    (
        "/theme/adjustments/chroma_scale",
        "/studio/theme/adjustments/chroma_scale",
    ),
    (
        "/theme/adjustments/hue_shift",
        "/studio/theme/adjustments/hue_shift",
    ),
    (
        "/theme/adjustments/lightness_shift",
        "/studio/theme/adjustments/lightness_shift",
    ),
    (
        "/theme/adjustments/rim_intensity",
        "/studio/theme/adjustments/rim_intensity",
    ),
    ("/theme/transition_ms", "/studio/theme/transition_ms"),
    (
        "/typography/display_font",
        "/studio/typography/display_font",
    ),
    ("/typography/arabic_font", "/studio/typography/arabic_font"),
    ("/typography/mono_font", "/studio/typography/mono_font"),
    ("/typography/fallback_fonts", "/studio/typography/fallback_fonts"),
    ("/typography/studio_font", "/studio/typography/studio_font"),
    ("/typography/weight", "/studio/typography/weight"),
    ("/motion/stiffness", "/studio/motion/stiffness"),
    ("/motion/damping", "/studio/motion/damping"),
    ("/motion/mass", "/studio/motion/mass"),
    ("/motion/reduce_motion", "/studio/motion/reduce_motion"),
];

pub(super) fn entries(shell: &[Setting]) -> Vec<Setting> {
    use Control::{Choice, Text, Toggle};
    let mut entries: Vec<_> = MIRRORS
        .iter()
        .map(|&(from, to)| {
            let mut setting = shell
                .iter()
                .find(|s| s.path == from)
                .expect("Studio mirror has a shell setting")
                .clone();
            setting.section = Section::Themes;
            setting.group = GROUP;
            setting.path = to;
            setting.help = tk("Changes Studio only. Desktop Looks keep their own settings.");
            if matches!(setting.control, Control::Font { .. }) {
                setting.control = Control::Font { follows: None };
            }
            setting
        })
        .collect();
    let entry = |path, label, control| {
        s(
            Section::Themes,
            GROUP,
            path,
            label,
            tk("Changes Studio only. Desktop Looks keep their own settings."),
            control,
        )
    };
    entries.extend([
        entry(
            "/studio/theme/color",
            tk("Accent color"),
            Text {
                placeholder: "#57aabb",
            },
        ),
        entry(
            "/studio/frame/design",
            tk("Window design"),
            Choice(
                const {
                    &[
                        ("classic", tk("Classic")),
                        ("glass", tk("Glass")),
                        ("header", tk("Header bar")),
                        ("chassis", tk("Chassis")),
                        ("console", tk("Control desk")),
                        ("comic", tk("Comic")),
                        ("editorial", tk("Paper")),
                        ("terminal", tk("Terminal")),
                    ]
                },
            ),
        ),
        entry("/studio/frame/header_accent", tk("Tint the header"), Toggle),
        entry(
            "/studio/frame/opacity",
            tk("Window opacity"),
            span(ranges::OPACITY, ""),
        ),
        s(
            Section::Themes,
            GROUP,
            "/studio/frame/blur",
            tk("Blur behind the window"),
            tk("Softens what shows through. Your compositor draws the blur."),
            Toggle,
        ),
        s(
            Section::Themes,
            GROUP,
            "/studio/frame/sidebar_opacity",
            tk("Sidebar opacity"),
            tk("The sidebar's own, apart from the window's."),
            span(ranges::OPACITY, ""),
        ),
        s(
            Section::Themes,
            GROUP,
            "/studio/frame/sidebar_blur",
            tk("Blur behind the sidebar"),
            tk("Softens what shows through. Your compositor draws the blur."),
            Toggle,
        ),
        entry(
            "/studio/frame/controls_at_start",
            tk("Window buttons at start"),
            Toggle,
        ),
        s(
            Section::Themes,
            GROUP,
            "/studio/frame/inset",
            tk("Window inset"),
            tk("Space inside the window frame."),
            span(ranges::INSET, " px"),
        ),
        entry(
            "/studio/frame/radius",
            tk("Window corners"),
            span(ranges::RADIUS, " px"),
        ),
        entry(
            "/studio/frame/border",
            tk("Window border"),
            span(ranges::BORDER, " px"),
        ),
        entry(
            "/studio/frame/title_height",
            tk("Title bar height"),
            span(ranges::TITLE_HEIGHT, " px"),
        ),
        entry(
            "/studio/frame/sidebar_width",
            tk("Sidebar width"),
            span(ranges::SIDEBAR_WIDTH, " px"),
        ),
        entry(
            "/studio/frame/sidebar_inset",
            tk("Sidebar inset"),
            span(ranges::INSET, " px"),
        ),
        entry(
            "/studio/frame/nav_height",
            tk("Navigation row height"),
            span(ranges::NAV_HEIGHT, " px"),
        ),
        entry(
            "/studio/frame/nav_radius",
            tk("Navigation corners"),
            span(ranges::RADIUS, " px"),
        ),
        entry(
            "/studio/frame/card_radius",
            tk("Card radius"),
            span(mandara_config::surfaces::ranges::CARD_RADIUS, " px"),
        ),
        entry(
            "/studio/frame/card_padding",
            tk("Card padding"),
            span(mandara_config::surfaces::ranges::CARD_PADDING, " px"),
        ),
    ]);
    let defaults = serde_json::to_value(mandara_config::studio::StudioAppearance::default())
        .expect("Studio appearance serializes");
    for setting in &mut entries {
        let pointer = setting
            .path
            .strip_prefix("/studio")
            .expect("Studio setting path");
        setting.default = Some(Box::new(
            defaults
                .pointer(pointer)
                .expect("Studio setting has a default")
                .clone(),
        ));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::{ShellConfig, studio::StudioLook};

    #[test]
    fn studio_controls_write_only_the_independent_snapshot() {
        let base = ShellConfig {
            studio: Some(Box::new(StudioLook::Mandara.appearance())),
            ..Default::default()
        };
        for setting in super::super::settings().iter().filter(|s| s.group == GROUP) {
            let current = super::super::get(&base, setting);
            assert!(!current.is_null(), "{} must be a real field", setting.path);
            let next = super::super::set(&base, setting, current.clone()).unwrap();
            assert_eq!(super::super::get(&next, setting), current);
            assert_eq!(base.style, next.style);
            assert_eq!(base.theme, next.theme);
            assert_eq!(base.typography, next.typography);
        }
    }

    #[test]
    fn blur_says_why_it_would_show_nothing() {
        let paths = [
            "/bar/blur",
            "/studio/frame/blur",
            "/studio/frame/sidebar_blur",
        ];
        let mut cfg = ShellConfig {
            studio: Some(Box::new(StudioLook::Mandara.appearance())),
            ..Default::default()
        };
        set_blur_support(false);
        assert!(paths.iter().all(|path| locked(path, &cfg).is_some()));
        set_blur_support(true);
        assert!(paths.iter().all(|path| locked(path, &cfg).is_none()));
        assert!(paths.iter().all(|path| note(path, &cfg).is_none()), "off");
        let frame = &mut cfg.studio.as_mut().unwrap().frame;
        (frame.blur, frame.sidebar_blur, frame.opacity) = (true, true, 0.8);
        assert!(note("/studio/frame/blur", &cfg).is_none());
        assert!(
            note("/studio/frame/sidebar_blur", &cfg).is_some(),
            "the sidebar is still opaque"
        );
        cfg.bar_mut().blur = true;
        assert!(note("/bar/blur", &cfg).is_none(), "the glass menu shows it");
        cfg.panels.menu_translucent = false;
        assert!(note("/bar/blur", &cfg).is_some());
        cfg.panels.opacity = 0.9;
        assert!(note("/bar/blur", &cfg).is_none(), "the panels show it");
    }

    #[test]
    fn menu_glass_blur_controls_lock_when_live_blur_handles_the_menu() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.panels.menu_translucent = true;
        cfg.panels.surface_blur = SurfaceBlur::Frost;

        assert!(locked_with_blur("/panels/surface_blur", &cfg, true).is_some());
        assert!(locked_with_blur("/panels/blur_intensity", &cfg, true).is_some());
        assert!(locked_with_blur("/panels/menu_opacity", &cfg, true).is_none());

        assert!(locked_with_blur("/panels/surface_blur", &cfg, false).is_none());
        assert!(locked_with_blur("/panels/blur_intensity", &cfg, false).is_none());

        cfg.panels.surface_blur = SurfaceBlur::Solid;
        assert!(locked_with_blur("/panels/surface_blur", &cfg, false).is_none());
        assert!(locked_with_blur("/panels/blur_intensity", &cfg, false).is_some());

        cfg.panels.surface_blur = SurfaceBlur::Frost;
        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = false;
        cfg.side_bars.glass = true;
        cfg.side_bars.left.enabled = true;
        assert!(locked_with_blur("/panels/surface_blur", &cfg, true).is_none());
        assert!(locked_with_blur("/panels/blur_intensity", &cfg, true).is_none());

        cfg.panels.menu_translucent = false;
        cfg.side_bars.glass = false;
        assert!(locked_with_blur("/panels/menu_opacity", &cfg, true).is_some());
        assert!(locked_with_blur("/panels/surface_blur", &cfg, false).is_some());
        assert!(locked_with_blur("/panels/blur_intensity", &cfg, false).is_some());
    }

    #[test]
    fn native_window_chrome_locks_only_the_controls_the_compositor_owns() {
        let cfg = ShellConfig::default();
        set_client_controls(false);
        for path in [
            "/studio/frame/header_accent",
            "/studio/frame/title_height",
            "/studio/frame/controls_at_start",
        ] {
            assert!(locked(path, &cfg).is_some(), "{path}");
        }
        for path in [
            "/studio/frame/design",
            "/studio/frame/sidebar_width",
            "/studio/style/button_design",
        ] {
            assert!(locked(path, &cfg).is_none(), "{path}");
        }
        set_client_controls(true);
        assert!(locked("/studio/frame/title_height", &cfg).is_none());
    }
}
