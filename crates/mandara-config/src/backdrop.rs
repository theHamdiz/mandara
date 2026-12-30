use crate::ShellConfig;
use crate::surfaces::ranges;

pub const OPAQUE_ALPHA: f32 = 0.999;
pub const BLUR_FROM_ALPHA: f32 = 0.5;
pub const SEAM_OVERLAP_PX: f32 = 1.0;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BackdropCaps {
    pub live_blur: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BackdropMode {
    LiveBlur,
    WallpaperFrost,
    Translucent,
    Solid,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlareFill {
    SameAsBody,
    HostBar,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WallpaperFrostUsage {
    Active,
    SupersededByLiveBlur,
    Unused,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FrostDemand {
    pub menu: bool,
    pub side_bars: bool,
    pub menu_texture: bool,
    pub side_bars_texture: bool,
    pub usage: WallpaperFrostUsage,
}

impl FrostDemand {
    pub const fn any(self) -> bool {
        self.menu || self.side_bars
    }

    pub const fn any_texture(self) -> bool {
        self.menu_texture || self.side_bars_texture
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelSource {
    pub is_main_menu: bool,
    pub attached: bool,
    pub floating_frame: bool,
    pub over_sidebar: bool,
    pub bar_blur: bool,
    pub bar_opacity: f32,
    pub frame_alpha: f32,
    pub fade: f32,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelBackdrop {
    pub mode: BackdropMode,
    pub body_alpha: f32,
    pub flare_fill: FlareFill,
    pub tab_alpha: f32,
    pub blur_panel: bool,
    pub blur_tab: bool,
    pub panel_seam: f32,
    pub tab_seam: f32,
}

impl PanelBackdrop {
    pub const fn uses_frost(self) -> bool {
        matches!(self.mode, BackdropMode::WallpaperFrost)
    }

    pub const fn flare_alpha(self, bar_alpha: f32) -> f32 {
        match self.flare_fill {
            FlareFill::SameAsBody => self.body_alpha,
            FlareFill::HostBar => bar_alpha,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SideBarBackdrop {
    pub mode: BackdropMode,
    pub alpha: f32,
    pub blur: bool,
}

impl SideBarBackdrop {
    pub const fn uses_frost(self) -> bool {
        matches!(self.mode, BackdropMode::WallpaperFrost)
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BackdropPolicy {
    caps: BackdropCaps,
    bar_blur: bool,
    bar_opacity: f32,
    panels_opacity: f32,
    sidebar_opacity: f32,
    menu_translucent: bool,
    menu_opacity: f32,
    separate_side_bar_active: bool,
    side_glass: bool,
    side_opacity: f32,
}

impl BackdropPolicy {
    pub fn for_output(cfg: &ShellConfig, output: &str, caps: BackdropCaps) -> Self {
        let separate_side_bar_active = cfg.bar_on_output(output)
            && !cfg.side_bars_join_on(output)
            && (cfg.side_bar_on_output(false, output) || cfg.side_bar_on_output(true, output));
        Self::build(cfg, caps, separate_side_bar_active)
    }

    pub fn for_session(cfg: &ShellConfig, caps: BackdropCaps) -> Self {
        let separate_side_bar_active = !cfg.side_bars_join()
            && (cfg.side_bar_shows_somewhere(false) || cfg.side_bar_shows_somewhere(true));
        Self::build(cfg, caps, separate_side_bar_active)
    }

    fn build(cfg: &ShellConfig, caps: BackdropCaps, separate_side_bar_active: bool) -> Self {
        Self {
            caps,
            bar_blur: cfg.bar().blur,
            bar_opacity: clamp_opacity(cfg.bar().opacity),
            panels_opacity: clamp_opacity(cfg.panels.opacity),
            sidebar_opacity: clamp_opacity(cfg.sidebar.look.opacity),
            menu_translucent: cfg.panels.menu_translucent,
            menu_opacity: clamp_opacity(cfg.panels.menu_opacity),
            separate_side_bar_active,
            side_glass: cfg.side_bars.glass,
            side_opacity: clamp_opacity(cfg.side_bars.opacity()),
        }
    }

    pub const fn caps(self) -> BackdropCaps {
        self.caps
    }

    pub fn frost_demand(self) -> FrostDemand {
        let menu_live_blur = self.menu_translucent && self.bar_blur && self.caps.live_blur;
        let menu = self.menu_translucent && !menu_live_blur;
        let side_bars = self.separate_side_bar_active && self.side_glass;
        let menu_texture = menu && self.menu_opacity.min(self.panels_opacity) < OPAQUE_ALPHA;
        let side_bars_texture = side_bars && self.side_opacity < OPAQUE_ALPHA;
        let usage = if menu || side_bars {
            WallpaperFrostUsage::Active
        } else if menu_live_blur {
            WallpaperFrostUsage::SupersededByLiveBlur
        } else {
            WallpaperFrostUsage::Unused
        };
        FrostDemand {
            menu,
            side_bars,
            menu_texture,
            side_bars_texture,
            usage,
        }
    }

    pub fn any_live_blur_visible(self) -> bool {
        if !self.bar_blur {
            return false;
        }
        self.bar_opacity < 1.0
            || self.panels_opacity < 1.0
            || self.sidebar_opacity < 1.0
            || (self.menu_translucent && self.menu_opacity < 1.0)
            || (self.separate_side_bar_active && !self.side_glass && self.side_opacity < 1.0)
    }

    pub fn resolve_panel(self, src: PanelSource, frost_ready: bool) -> PanelBackdrop {
        let frame_alpha = clamp_unit(src.frame_alpha, 1.0);
        let bar_opacity = clamp_opacity(src.bar_opacity);
        let bar_alpha = frame_alpha * bar_opacity;
        let fade = clamp_unit(src.fade, 1.0);
        let live_blur_available = src.bar_blur && self.caps.live_blur;
        let can_seam_bar =
            src.attached && !src.floating_frame && bar_alpha >= OPAQUE_ALPHA && fade >= OPAQUE_ALPHA;

        if src.over_sidebar {
            return PanelBackdrop {
                mode: BackdropMode::Solid,
                body_alpha: 1.0,
                flare_fill: FlareFill::SameAsBody,
                tab_alpha: 1.0,
                blur_panel: false,
                blur_tab: false,
                panel_seam: if can_seam_bar { SEAM_OVERLAP_PX } else { 0.0 },
                tab_seam: if fade >= OPAQUE_ALPHA { SEAM_OVERLAP_PX } else { 0.0 },
            };
        }

        if src.is_main_menu && self.menu_translucent {
            let menu_target = self.menu_opacity.min(self.panels_opacity);
            if live_blur_available {
                let effective = if src.attached {
                    bar_opacity.min(menu_target)
                } else {
                    menu_target
                };
                return self.resolve_non_frosted(
                    frame_alpha * effective,
                    true,
                    fade,
                    can_seam_bar,
                );
            }
            if frost_ready {
                let body_alpha = frame_alpha * menu_target;
                let is_translucent = body_alpha < OPAQUE_ALPHA;
                let mode = if is_translucent {
                    BackdropMode::WallpaperFrost
                } else {
                    BackdropMode::Solid
                };
                let flare_fill = if is_translucent && src.attached {
                    FlareFill::HostBar
                } else {
                    FlareFill::SameAsBody
                };
                let tab_alpha = if is_translucent {
                    frame_alpha
                } else {
                    body_alpha
                };
                let panel_seam = if can_seam_bar && !is_translucent {
                    SEAM_OVERLAP_PX
                } else {
                    0.0
                };
                let tab_seam = if tab_alpha >= OPAQUE_ALPHA && fade >= OPAQUE_ALPHA {
                    SEAM_OVERLAP_PX
                } else {
                    0.0
                };
                return PanelBackdrop {
                    mode,
                    body_alpha,
                    flare_fill,
                    tab_alpha,
                    blur_panel: false,
                    blur_tab: false,
                    panel_seam,
                    tab_seam,
                };
            }
        }

        let effective = if src.attached {
            bar_opacity.min(self.panels_opacity)
        } else {
            self.panels_opacity
        };
        self.resolve_non_frosted(
            frame_alpha * effective,
            live_blur_available,
            fade,
            can_seam_bar,
        )
    }

    pub fn resolve_separate_side_bar(self, frame_alpha: f32, frost_ready: bool) -> SideBarBackdrop {
        let frame_alpha = clamp_unit(frame_alpha, 1.0);
        let alpha = frame_alpha * self.side_opacity;
        let is_translucent = alpha < OPAQUE_ALPHA;
        if !is_translucent {
            return SideBarBackdrop {
                mode: BackdropMode::Solid,
                alpha,
                blur: false,
            };
        }
        if self.side_glass && frost_ready {
            return SideBarBackdrop {
                mode: BackdropMode::WallpaperFrost,
                alpha,
                blur: false,
            };
        }
        let live = self.bar_blur && self.caps.live_blur;
        SideBarBackdrop {
            mode: if live {
                BackdropMode::LiveBlur
            } else {
                BackdropMode::Translucent
            },
            alpha,
            blur: live,
        }
    }

    fn resolve_non_frosted(
        self,
        alpha: f32,
        live_blur_available: bool,
        fade: f32,
        can_seam_bar: bool,
    ) -> PanelBackdrop {
        let is_translucent = alpha < OPAQUE_ALPHA;
        let mode = if !is_translucent {
            BackdropMode::Solid
        } else if live_blur_available {
            BackdropMode::LiveBlur
        } else {
            BackdropMode::Translucent
        };
        let blur = matches!(mode, BackdropMode::LiveBlur) && fade >= BLUR_FROM_ALPHA;
        let opaque_settled = !is_translucent && fade >= OPAQUE_ALPHA;
        PanelBackdrop {
            mode,
            body_alpha: alpha,
            flare_fill: FlareFill::SameAsBody,
            tab_alpha: alpha,
            blur_panel: blur,
            blur_tab: blur,
            panel_seam: if can_seam_bar && opaque_settled {
                SEAM_OVERLAP_PX
            } else {
                0.0
            },
            tab_seam: if opaque_settled { SEAM_OVERLAP_PX } else { 0.0 },
        }
    }
}

fn clamp_opacity(value: f32) -> f32 {
    ranges::OPACITY.clamp(value, 1.0)
}

fn clamp_unit(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE_BLUR_COMPOSITORS: &[&str] = &["hyprland-0.57+", "niri-26.04+", "kwin-6.7+"];
    const NO_BLUR_COMPOSITORS: &[&str] = &[
        "mangowm",
        "sway",
        "river",
        "umbriel",
        "scroll",
        "labwc",
        "cosmic",
        "aqueous",
        "driftwm",
        "jay",
        "pinnacle",
        "dwl",
    ];

    fn attached_menu_source(bar_blur: bool, bar_opacity: f32) -> PanelSource {
        PanelSource {
            is_main_menu: true,
            attached: true,
            floating_frame: false,
            over_sidebar: false,
            bar_blur,
            bar_opacity,
            frame_alpha: 1.0,
            fade: 1.0,
        }
    }

    #[test]
    fn live_blur_supersedes_wallpaper_frost_on_all_blur_capable_compositors() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 0.45;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.46;

        for compositor in LIVE_BLUR_COMPOSITORS {
            let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
            let demand = policy.frost_demand();
            assert!(!demand.menu, "{compositor}: menu must not load frost");
            assert!(!demand.any(), "{compositor}: frost cache should be evictable");
            assert_eq!(demand.usage, WallpaperFrostUsage::SupersededByLiveBlur);

            let res = policy.resolve_panel(attached_menu_source(true, 0.45), true);
            assert_eq!(res.mode, BackdropMode::LiveBlur, "{compositor}");
            assert!(!res.uses_frost(), "{compositor}");
            assert!(res.blur_panel, "{compositor}");
            assert!(res.blur_tab, "{compositor}");
            assert_eq!(res.flare_fill, FlareFill::SameAsBody, "{compositor}");
            assert!((res.body_alpha - 0.45).abs() < 1e-6, "{compositor}: blends with 0.45 bar, not 0.207");
            assert!((res.tab_alpha - 0.45).abs() < 1e-6, "{compositor}");
            assert_eq!(res.panel_seam, 0.0, "{compositor}");
            assert_eq!(res.tab_seam, 0.0, "{compositor}");
        }
    }

    #[test]
    fn non_blur_compositors_use_wallpaper_frost_with_bar_matched_flares_and_opaque_tab() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 1.0;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.62;

        for compositor in NO_BLUR_COMPOSITORS {
            let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: false });
            let demand = policy.frost_demand();
            assert!(demand.menu, "{compositor}: needs wallpaper frost fallback");
            assert!(demand.any(), "{compositor}");
            assert_eq!(demand.usage, WallpaperFrostUsage::Active);

            let res = policy.resolve_panel(attached_menu_source(true, 1.0), true);
            assert_eq!(res.mode, BackdropMode::WallpaperFrost, "{compositor}");
            assert!(res.uses_frost(), "{compositor}");
            assert!(!res.blur_panel, "{compositor}");
            assert!(!res.blur_tab, "{compositor}");
            assert_eq!(res.flare_fill, FlareFill::HostBar, "{compositor}");
            assert!((res.flare_alpha(1.0) - 1.0).abs() < 1e-6, "{compositor}");
            assert!((res.body_alpha - 0.62).abs() < 1e-6, "{compositor}");
            assert!((res.tab_alpha - 1.0).abs() < 1e-6, "{compositor}: tab never leaks raw desktop");
            assert_eq!(res.panel_seam, 0.0, "{compositor}: translucent body must not overlap opaque bar");
            assert_eq!(res.tab_seam, SEAM_OVERLAP_PX, "{compositor}: opaque tab seals against frosted panel");
        }
    }

    #[test]
    fn wallpaper_frost_never_multiplies_by_bar_opacity() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = false;
        cfg.bar_mut().opacity = 0.45;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.46;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let res = policy.resolve_panel(attached_menu_source(false, 0.45), true);
        assert_eq!(res.mode, BackdropMode::WallpaperFrost);
        assert!((res.body_alpha - 0.46).abs() < 1e-6);
        assert_eq!(res.flare_fill, FlareFill::HostBar);
        assert!((res.flare_alpha(0.45) - 0.45).abs() < 1e-6);
        assert!((res.tab_alpha - 1.0).abs() < 1e-6);
    }

    #[test]
    fn attached_live_blur_menu_respects_lower_menu_opacity_without_compounding() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 0.70;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.35;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let res = policy.resolve_panel(attached_menu_source(true, 0.70), false);
        assert_eq!(res.mode, BackdropMode::LiveBlur);
        assert!((res.body_alpha - 0.35).abs() < 1e-6);
        assert!(res.blur_panel);
        assert!(res.blur_tab);
    }

    #[test]
    fn floating_live_blur_menu_uses_menu_opacity_independently_of_bar_opacity() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 0.45;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.62;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let mut src = attached_menu_source(true, 0.45);
        src.attached = false;
        let res = policy.resolve_panel(src, true);
        assert_eq!(res.mode, BackdropMode::LiveBlur);
        assert!((res.body_alpha - 0.62).abs() < 1e-6);
        assert!(res.blur_panel);
        assert_eq!(res.panel_seam, 0.0);
    }

    #[test]
    fn attached_normal_panel_inherits_translucent_bar_without_double_multiplying() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 0.45;
        cfg.panels.opacity = 0.46;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let mut src = attached_menu_source(true, 0.45);
        src.is_main_menu = false;
        let res = policy.resolve_panel(src, false);
        assert_eq!(res.mode, BackdropMode::LiveBlur);
        assert!((res.body_alpha - 0.45).abs() < 1e-6);
        assert_eq!(res.panel_seam, 0.0);
        assert_eq!(res.tab_seam, 0.0);
    }

    #[test]
    fn missing_frost_falls_back_cleanly_to_solid_with_default_panels_opacity() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = false;
        cfg.bar_mut().opacity = 1.0;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.62;
        cfg.panels.opacity = 1.0;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: false });
        let res = policy.resolve_panel(attached_menu_source(false, 1.0), false);
        assert_eq!(res.mode, BackdropMode::Solid);
        assert!((res.body_alpha - 1.0).abs() < 1e-6);
        assert!(!res.blur_panel);
        assert_eq!(res.panel_seam, SEAM_OVERLAP_PX);
        assert_eq!(res.tab_seam, SEAM_OVERLAP_PX);
    }

    #[test]
    fn sidebar_overlap_always_forces_solid_opaque_with_no_blur_or_frost() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 0.45;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.46;

        for live_blur in [false, true] {
            let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur });
            let mut src = attached_menu_source(true, 0.45);
            src.over_sidebar = true;
            let res = policy.resolve_panel(src, true);
            assert_eq!(res.mode, BackdropMode::Solid);
            assert_eq!(res.body_alpha, 1.0);
            assert_eq!(res.tab_alpha, 1.0);
            assert!(!res.blur_panel);
            assert!(!res.blur_tab);
            assert!(!res.uses_frost());
            assert_eq!(res.panel_seam, 0.0, "translucent bar still cannot overlap");
            assert_eq!(res.tab_seam, SEAM_OVERLAP_PX);
        }
    }

    #[test]
    fn sliding_fade_gates_blur_and_seams() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.bar_mut().opacity = 1.0;
        cfg.panels.opacity = 1.0;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 0.62;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let mut src = attached_menu_source(true, 1.0);
        src.fade = 0.3;
        let fading_blur = policy.resolve_panel(src, false);
        assert_eq!(fading_blur.mode, BackdropMode::LiveBlur);
        assert!(!fading_blur.blur_panel);
        assert!(!fading_blur.blur_tab);

        src.is_main_menu = false;
        let fading_solid = policy.resolve_panel(src, false);
        assert_eq!(fading_solid.mode, BackdropMode::Solid);
        assert_eq!(fading_solid.panel_seam, 0.0);
        assert_eq!(fading_solid.tab_seam, 0.0);
    }

    #[test]
    fn separate_glass_side_bars_retain_frost_demand_even_when_menu_uses_live_blur() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.panels.menu_translucent = true;
        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = false;
        cfg.side_bars.glass = true;
        cfg.side_bars.opacity = 0.65;
        cfg.side_bars.left.enabled = true;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let demand = policy.frost_demand();
        assert!(!demand.menu);
        assert!(demand.side_bars);
        assert!(demand.any());
        assert!(!demand.menu_texture);
        assert!(demand.side_bars_texture);
        assert!(demand.any_texture());
        assert_eq!(demand.usage, WallpaperFrostUsage::Active);

        let sb = policy.resolve_separate_side_bar(1.0, true);
        assert_eq!(sb.mode, BackdropMode::WallpaperFrost);
        assert!(sb.uses_frost());
        assert!(!sb.blur);

        cfg.side_bars.glass = false;
        let policy_no_glass = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let sb_no_glass = policy_no_glass.resolve_separate_side_bar(1.0, true);
        assert_eq!(sb_no_glass.mode, BackdropMode::LiveBlur);
        assert!(sb_no_glass.blur);
    }

    #[test]
    fn opaque_surfaces_and_hidden_bar_outputs_do_not_demand_frost_textures() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = false;
        cfg.panels.menu_translucent = true;
        cfg.panels.menu_opacity = 1.0;
        cfg.panels.opacity = 1.0;
        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = false;
        cfg.side_bars.glass = true;
        cfg.side_bars.opacity = 1.0;
        cfg.side_bars.left.enabled = true;

        let opaque_demand =
            BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: false }).frost_demand();
        assert_eq!(opaque_demand.usage, WallpaperFrostUsage::Active);
        assert!(!opaque_demand.menu_texture);
        assert!(!opaque_demand.side_bars_texture);
        assert!(!opaque_demand.any_texture());

        cfg.bar_mut().blur = true;
        cfg.side_bars.opacity = 0.65;
        cfg.bar_mut().monitors = "HDMI-A-1".into();
        let hidden_output =
            BackdropPolicy::for_output(&cfg, "DP-1", BackdropCaps { live_blur: true })
                .frost_demand();
        assert!(!hidden_output.side_bars);
        assert!(!hidden_output.side_bars_texture);
        assert!(!hidden_output.any_texture());

        let shown_output =
            BackdropPolicy::for_output(&cfg, "HDMI-A-1", BackdropCaps { live_blur: true })
                .frost_demand();
        assert!(shown_output.side_bars);
        assert!(shown_output.side_bars_texture);
    }

    #[test]
    fn live_blur_visibility_tracks_glass_menu_and_non_glass_side_bars() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        assert!(
            BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true })
                .any_live_blur_visible()
        );

        cfg.panels.menu_translucent = false;
        assert!(
            !BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true })
                .any_live_blur_visible()
        );

        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = false;
        cfg.side_bars.glass = false;
        cfg.side_bars.opacity = 0.7;
        cfg.side_bars.left.enabled = true;
        assert!(
            BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true })
                .any_live_blur_visible()
        );

        cfg.side_bars.glass = true;
        assert!(
            !BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true })
                .any_live_blur_visible()
        );
    }

    #[test]
    fn full_cartesian_matrix_never_violates_mutual_exclusion_or_seam_invariants() {
        for live_blur in [false, true] {
            for bar_blur in [false, true] {
                for menu_translucent in [false, true] {
                    for is_main_menu in [false, true] {
                        for attached in [false, true] {
                            for floating_frame in [false, true] {
                                for over_sidebar in [false, true] {
                                    for frost_ready in [false, true] {
                                        for (bar_op, panel_op, menu_op) in [
                                            (1.0, 1.0, 1.0),
                                            (1.0, 1.0, 0.62),
                                            (0.45, 1.0, 0.46),
                                            (0.45, 0.70, 0.35),
                                            (0.80, 0.50, 0.90),
                                        ] {
                                            let mut cfg = ShellConfig::default();
                                            cfg.bar_mut().blur = bar_blur;
                                            cfg.bar_mut().opacity = bar_op;
                                            cfg.panels.opacity = panel_op;
                                            cfg.panels.menu_translucent = menu_translucent;
                                            cfg.panels.menu_opacity = menu_op;

                                            let policy = BackdropPolicy::for_session(
                                                &cfg,
                                                BackdropCaps { live_blur },
                                            );
                                            let res = policy.resolve_panel(
                                                PanelSource {
                                                    is_main_menu,
                                                    attached,
                                                    floating_frame,
                                                    over_sidebar,
                                                    bar_blur,
                                                    bar_opacity: bar_op,
                                                    frame_alpha: 1.0,
                                                    fade: 1.0,
                                                },
                                                frost_ready,
                                            );

                                            assert!(!(res.uses_frost() && res.blur_panel));
                                            assert!(!(res.uses_frost() && res.blur_tab));
                                            assert!((0.0..=1.0).contains(&res.body_alpha));
                                            assert!((0.0..=1.0).contains(&res.tab_alpha));
                                            if res.body_alpha < OPAQUE_ALPHA {
                                                assert_eq!(res.panel_seam, 0.0);
                                            }
                                            if res.tab_alpha < OPAQUE_ALPHA {
                                                assert_eq!(res.tab_seam, 0.0);
                                            }
                                            if !attached || floating_frame || bar_op < OPAQUE_ALPHA {
                                                assert_eq!(res.panel_seam, 0.0);
                                            }
                                            if res.uses_frost() && attached {
                                                assert_eq!(res.flare_fill, FlareFill::HostBar);
                                                assert!(res.tab_alpha >= OPAQUE_ALPHA);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn non_finite_inputs_clamp_safely() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().blur = true;
        cfg.panels.menu_opacity = f32::NAN;
        cfg.panels.opacity = f32::INFINITY;

        let policy = BackdropPolicy::for_session(&cfg, BackdropCaps { live_blur: true });
        let res = policy.resolve_panel(
            PanelSource {
                is_main_menu: true,
                attached: true,
                floating_frame: false,
                over_sidebar: false,
                bar_blur: true,
                bar_opacity: f32::NAN,
                frame_alpha: f32::NAN,
                fade: f32::NAN,
            },
            false,
        );
        assert!(res.body_alpha.is_finite());
        assert!(res.tab_alpha.is_finite());
        assert!(res.panel_seam.is_finite());
        assert!(res.tab_seam.is_finite());
    }
}
