//! The inputs that require rebuilding plugin slots, rather than repainting them.

use mandara_config::ShellConfig;

use crate::sidebar_tabs::SidebarTabs;

/// Plugin membership and factory generation captured when shell slots are built.
/// Appearance and dimensions are excluded so those edits reuse existing views.
pub(super) struct Placement {
    pub zones: [Vec<String>; 3],
    pub sides: [Vec<String>; 6],
    pub notifications_tab: bool,
    cards: Vec<(String, Vec<String>)>,
    disabled: Vec<String>,
    enabled: Vec<String>,
    removed: Vec<String>,
    widgets: Vec<String>,
    generation: u64,
    vertical: bool,
}

/// The custom bar widgets switched on, in id order.
fn widget_ids(cfg: &ShellConfig) -> impl Iterator<Item = &String> {
    cfg.bar_widgets.iter().filter(|(_, w)| w.enabled).map(|(id, _)| id)
}

/// Side bars that don't show on `output` instantiate no plugins there,
/// regardless of their saved lists. Hidden items count as not placed.
fn side_groups<'a>(cfg: &'a ShellConfig, output: &str) -> [impl Iterator<Item = &'a String> + use<'a>; 6] {
    let on = [false, true].map(|right| cfg.side_bar_on_output(right, output));
    std::array::from_fn(|k| {
        let side = cfg.side_bars.side(k / 3 == 1);
        side.shown(if on[k / 3] { side.zones()[k % 3] } else { &[] })
    })
}

/// The bar's three zones, without its hidden items.
fn bar_zones(cfg: &ShellConfig) -> [impl Iterator<Item = &String>; 3] {
    let bar = cfg.bar();
    [&bar.left, &bar.center, &bar.right].map(|zone| bar.shown(zone))
}

impl Placement {
    /// Captures effective placements, omitting plugins on side bars that don't
    /// show on `output`.
    /// `generation` identifies the registry factories used to build the slots.
    pub fn new(cfg: &ShellConfig, output: &str, generation: u64) -> Self {
        Self {
            zones: bar_zones(cfg).map(|zone| zone.cloned().collect()),
            sides: side_groups(cfg, output).map(|group| group.cloned().collect()),
            notifications_tab: cfg.sidebar.notifications_tab,
            cards: SidebarTabs::key(&cfg.sidebar.tabs),
            disabled: cfg.plugins.disabled.clone(),
            enabled: cfg.plugins.enabled.clone(),
            removed: cfg.plugins.removed.clone(),
            widgets: widget_ids(cfg).cloned().collect(),
            generation,
            vertical: cfg.bar().position.is_vertical(),
        }
    }

    /// Whether existing slots can be reused for this configuration and registry.
    /// Compares membership and sidebar cards in place; matching frames clone nothing.
    /// A match preserves view ownership, not geometry: callers still lay out
    /// the retained slots using the current dimensions and appearance.
    pub fn matches(&self, cfg: &ShellConfig, output: &str, generation: u64, tabs: &SidebarTabs) -> bool {
        self.generation == generation
            && self.vertical == cfg.bar().position.is_vertical()
            && self.notifications_tab == cfg.sidebar.notifications_tab
            && self.zones.iter().zip(bar_zones(cfg)).all(|(cached, live)| live.eq(cached))
            && self.sides.iter().zip(side_groups(cfg, output)).all(|(cached, live)| live.eq(cached))
            && tabs.matches(&cfg.sidebar.tabs, &self.cards)
            && self.disabled == cfg.plugins.disabled
            && self.enabled == cfg.plugins.enabled
            && self.removed == cfg.plugins.removed
            && widget_ids(cfg).eq(self.widgets.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::{BarLayout, BarPosition};

    const GENERATION: u64 = 1;
    const OUTPUT: &str = "DP-1";

    fn matches(key: &Placement, cfg: &ShellConfig) -> bool {
        key.matches(cfg, OUTPUT, GENERATION, &SidebarTabs::new())
    }

    #[test]
    fn appearance_and_geometry_edits_reuse_the_live_slots() {
        let cfg = ShellConfig::default();
        let key = Placement::new(&cfg, OUTPUT, GENERATION);
        let edits: [fn(&mut ShellConfig); 6] = [
            |c| c.theme.mode = c.theme.mode.toggled(),
            |c| c.bar_mut().height += 1.0,
            |c| c.sidebar.width += 1.0,
            |c| c.panels.width_scale += 0.1,
            |c| c.appearance.launcher_icon = "grid".into(),
            |c| c.bar_mut().position = BarPosition::Bottom,
        ];
        for edit in edits {
            let mut changed = cfg.clone();
            edit(&mut changed);
            assert!(matches(&key, &changed));
        }
        for layout in [
            BarLayout::MinimalEdge,
            BarLayout::FloatingPills,
            BarLayout::ContiguousIsland,
            BarLayout::Hairline,
            BarLayout::Micro,
            BarLayout::Notch,
        ] {
            let mut changed = cfg.clone();
            changed.bar_mut().layout = layout;
            assert!(
                matches(&key, &changed),
                "{layout:?}: shape changes repaint the same plugin views"
            );
        }
    }

    #[test]
    fn hidden_items_get_no_slot_and_leave_the_others_alone() {
        let cfg = ShellConfig::default();
        let shown = Placement::new(&cfg, OUTPUT, GENERATION);
        let mut hidden = cfg.clone();
        let id = cfg.bar().right[0].clone();
        hidden.bar_mut().hidden_items.push(id.clone());
        assert!(!matches(&shown, &hidden), "hiding an item rebuilds the slots");
        let key = Placement::new(&hidden, OUTPUT, GENERATION);
        assert!(matches(&key, &hidden));
        assert_eq!(key.zones[2], cfg.bar().right[1..]);
        assert_eq!(key.zones[0], cfg.bar().left);
        hidden.bar_mut().hidden_items.clear();
        assert!(!matches(&key, &hidden) && matches(&shown, &hidden), "shown again where it was");

        let mut side = cfg.clone();
        side.side_bars.enabled = true;
        side.side_bars.left.enabled = true;
        side.side_bars.left.top = vec!["clock".into(), "audio".into()];
        side.side_bars.left.hidden_items = vec!["clock".into()];
        assert!(side.side_bar_on(false), "fixture: the left side bar shows");
        assert_eq!(Placement::new(&side, OUTPUT, GENERATION).sides[0], ["audio"]);
    }

    /// A bar that takes the left edge of one display leaves the side bar of
    /// the other one its items.
    #[test]
    fn a_side_bar_keeps_its_items_where_no_bar_takes_its_edge() {
        let mut cfg = ShellConfig::default();
        cfg.side_bars.enabled = true;
        cfg.side_bars.left.enabled = true;
        cfg.side_bars.left.top = vec!["clock".into()];
        cfg.bar_mut().position = BarPosition::Left;
        cfg.bar_mut().monitors = OUTPUT.into();
        assert!(!cfg.side_bar_on_output(false, OUTPUT) && cfg.side_bar_on_output(false, "HDMI-A-1"), "fixture");
        let (here, there) = (Placement::new(&cfg, OUTPUT, GENERATION), Placement::new(&cfg, "HDMI-A-1", GENERATION));
        assert!(here.sides[0].is_empty());
        assert_eq!(there.sides[0], ["clock"]);
        assert!(there.matches(&cfg, "HDMI-A-1", GENERATION, &SidebarTabs::new()) && !there.matches(&cfg, OUTPUT, GENERATION, &SidebarTabs::new()));
    }

    #[test]
    fn axis_and_factory_changes_rebuild_slots() {
        let cfg = ShellConfig::default();
        let key = Placement::new(&cfg, OUTPUT, GENERATION);
        assert!(!key.matches(&cfg, OUTPUT, GENERATION + 1, &SidebarTabs::new()));
        for position in [BarPosition::Left, BarPosition::Right] {
            let mut changed = cfg.clone();
            changed.bar_mut().position = position;
            assert!(!matches(&key, &changed));
        }
    }

    #[test]
    fn geometry_retargets_without_rebuilding_membership_on_either_output() {
        use crate::bar::layout::Metrics;
        let cfg = ShellConfig::default();
        let slots = Placement::new(&cfg, OUTPUT, GENERATION);
        let widths = [120.0, 300.0, 240.0];
        for surface in [(1920.0, 1080.0), (2560.0, 1440.0)] {
            let before = crate::shell::layout_key(widths, Metrics::of(&cfg, 1.0), surface, surface.1);
            let edits: [fn(&mut ShellConfig); 3] = [
                |c| c.bar_mut().height += 1.0,
                |c| c.bar_mut().position = BarPosition::Bottom,
                |c| c.bar_mut().layout = BarLayout::Notch,
            ];
            for edit in edits {
                let mut changed = cfg.clone();
                edit(&mut changed);
                assert!(matches(&slots, &changed));
                assert_ne!(
                    crate::shell::layout_key(widths, Metrics::of(&changed, 1.0), surface, surface.1),
                    before
                );
            }
            assert_ne!(
                crate::shell::layout_key(
                    widths,
                    Metrics::of(&cfg, 1.0),
                    (surface.0 + 1.0, surface.1),
                    surface.1
                ),
                before
            );
            assert!(matches(&slots, &cfg));
        }
    }

    #[test]
    fn every_plugin_switch_including_unplaced_removals_rebuilds_slots() {
        let cfg = ShellConfig::default();
        let key = Placement::new(&cfg, OUTPUT, GENERATION);
        let edits: [fn(&mut ShellConfig); 4] = [
            |c| c.plugins.disabled.push("notifications".into()),
            |c| c.plugins.enabled.push("notes".into()),
            |c| c.plugins.removed.push("notifications".into()),
            |c| c.sidebar.notifications_tab = !c.sidebar.notifications_tab,
        ];
        for edit in edits {
            let mut changed = cfg.clone();
            edit(&mut changed);
            assert!(!matches(&key, &changed));
        }
    }

    #[test]
    fn all_bar_and_sidebar_lists_follow_their_live_configuration() {
        let cfg = ShellConfig::default();
        let key = Placement::new(&cfg, OUTPUT, GENERATION);
        let edits: [fn(&mut ShellConfig); 5] = [
            |c| c.bar_mut().left.push("notes".into()),
            |c| c.bar_mut().center.push("notes".into()),
            |c| c.bar_mut().right.push("notes".into()),
            |c| c.sidebar.tabs[0].cards.push("notes".into()),
            |c| c.sidebar.tabs[0].id.push_str("-new"),
        ];
        for edit in edits {
            let mut changed = cfg.clone();
            edit(&mut changed);
            assert!(!matches(&key, &changed));
        }
        let mut renamed = cfg;
        renamed.sidebar.tabs[0].name.push_str(" renamed");
        renamed.sidebar.tabs[0].icon = "note".into();
        assert!(
            matches(&key, &renamed),
            "tab labels and icons are read directly when drawing"
        );
        let mut reordered = renamed;
        let mut other = reordered.sidebar.tabs[0].clone();
        other.id = "other".into();
        reordered.sidebar.tabs.push(other);
        assert!(!matches(&key, &reordered));
        let ordered = Placement::new(&reordered, OUTPUT, GENERATION);
        reordered.sidebar.tabs.reverse();
        assert!(!matches(&ordered, &reordered));
    }

    #[test]
    fn side_groups_rebuild_only_while_their_side_is_active() {
        let mut cfg = ShellConfig::default();
        cfg.side_bars.enabled = true;
        cfg.side_bars.left.enabled = true;
        cfg.side_bars.right.enabled = true;
        let key = Placement::new(&cfg, OUTPUT, GENERATION);
        for index in 0..6 {
            let mut changed = cfg.clone();
            let side = if index < 3 {
                &mut changed.side_bars.left
            } else {
                &mut changed.side_bars.right
            };
            match index % 3 {
                0 => &mut side.top,
                1 => &mut side.middle,
                _ => &mut side.bottom,
            }
            .push("notes".into());
            assert!(!matches(&key, &changed), "group {index}");
        }
        cfg.side_bars.left.enabled = false;
        assert!(!matches(&key, &cfg));
        let disabled = Placement::new(&cfg, OUTPUT, GENERATION);
        cfg.side_bars.left.top.push("notes".into());
        assert!(matches(&disabled, &cfg));
        cfg.side_bars.left.enabled = true;
        assert!(!matches(&disabled, &cfg));
        cfg.side_bars.enabled = false;
        let disabled = Placement::new(&cfg, OUTPUT, GENERATION);
        cfg.side_bars.right.bottom.push("notes".into());
        assert!(matches(&disabled, &cfg));
    }
}
