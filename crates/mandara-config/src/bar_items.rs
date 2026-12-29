//! Whose bar items are whose: a bar preset or a Look lays out *its* items
//! on the bars, and the items you added yourself stay through every switch.
//!
//! Provenance is recorded, not guessed, wherever it can be:
//!
//! * [`crate::BarConfig::layout_items`] — the items the last preset or Look
//!   laid out (zone and place). The next one takes exactly those away.
//! * [`crate::bar_styles::StyleItems::added`] — what a bar style put in
//!   while keeping your items.
//! * [`crate::BarConfig::yours`] — items you placed or moved yourself
//!   (Studio's layout designer marks them).
//!
//! An item is **yours** when you placed or moved it, or when no preset or
//! Look put it where it is. A config written before any of this was
//! recorded (`layout_items` unset) counts the shipped bar and side bars,
//! the active Look's and the active bar style's own items as theirs, and
//! everything else as yours.
//!
//! On a switch ([`lay_out`]) the new layout's zones are filled with its own
//! items, then yours come back, never twice: an item already shown (the
//! new layout has it too) is skipped, and a plugin you removed stays away.
//! Your items keep their zone: the bar's zones always exist; an item on a
//! side bar stays there, unless that side bar showed before the switch and
//! no longer does, when it moves to the bar's zone in the same place
//! (top → start, middle → middle, bottom → end). In the start and middle
//! zones your items follow the layout's own; in the end zone they come
//! before them, so the layout's last items (the session button) keep the
//! far end. Switching back and forth is stable: nothing accumulates.

use crate::ShellConfig;
use crate::bar_styles::{ItemPlace, ItemZone};

/// A layout's items: the bar's three zones and, for a style with a rail,
/// the left rail's three groups (`None`: the rail is left as it is).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub bar: [Vec<String>; 3],
    pub rail: Option<[Vec<String>; 3]>,
}

impl Layout {
    pub fn from_ids(bar: [&[&str]; 3], rail: Option<[&[&str]; 3]>) -> Self {
        let own =
            |z: [&[&str]; 3]| z.map(|ids| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        Layout {
            bar: own(bar),
            rail: rail.map(own),
        }
    }
}

/// Whether `id` sits in any of the zones (shown or not).
fn anywhere(cfg: &ShellConfig, id: &str) -> bool {
    ItemZone::ALL
        .iter()
        .any(|z| z.get(cfg).iter().any(|x| x == id))
}

/// Whether `id` sits in a zone that shows.
fn shown(cfg: &ShellConfig, id: &str) -> bool {
    ItemZone::ALL
        .iter()
        .any(|z| z.shows(cfg) && z.get(cfg).iter().any(|x| x == id))
}

/// Items a config with nothing recorded counts as the presets': the shipped
/// bar and side bars, the active Look's and the active bar style's own.
fn unrecorded_theirs(cfg: &ShellConfig) -> Vec<String> {
    let bar = crate::BarConfig::default();
    let side = crate::side_bars::SideBarsConfig::default();
    let mut out: Vec<String> = [&bar.left, &bar.center, &bar.right]
        .into_iter()
        .chain(side.left.zones())
        .chain(side.right.zones())
        .flatten()
        .cloned()
        .collect();
    if let Some(look) = crate::looks::find(&cfg.looks.active) {
        out.extend(
            look.zones
                .iter()
                .flat_map(|z| z.iter())
                .map(|s| s.to_string()),
        );
    }
    if let Some(style) = cfg.bar().style {
        out.extend(
            style
                .zones()
                .iter()
                .chain(style.rail().iter().flatten())
                .flat_map(|z| z.iter())
                .map(|s| s.to_string()),
        );
    }
    out
}

/// Every item on the bars that is yours, where it is, in zone order.
pub fn yours(cfg: &ShellConfig) -> Vec<ItemPlace> {
    let theirs = if cfg.bar().layout_items.is_none() {
        unrecorded_theirs(cfg)
    } else {
        Vec::new()
    };
    let is_yours = |id: &String| {
        if cfg.bar().yours.contains(id) {
            return true;
        }
        if cfg.bar().style_items.added.iter().any(|a| a.id == *id)
            || cfg.bar().preset_kept.contains(id)
        {
            return false;
        }
        match &cfg.bar().layout_items {
            Some(placed) => !placed.iter().any(|p| p.id == *id),
            None => !theirs.contains(id),
        }
    };
    let mut out = Vec::new();
    for zone in ItemZone::ALL {
        for (index, id) in zone.get(cfg).iter().enumerate() {
            if is_yours(id) {
                out.push(ItemPlace {
                    id: id.clone(),
                    zone,
                    index,
                });
            }
        }
    }
    out
}

/// Which zones show now, in [`ItemZone::ALL`] order.
pub fn showing(cfg: &ShellConfig) -> [bool; 9] {
    ItemZone::ALL.map(|z| z.shows(cfg))
}

/// Brings `mine` (from [`yours`] before a switch, with [`showing`] then)
/// back after it: each where it was, or on the bar when its side bar
/// stopped showing; never twice; never a plugin you removed.
pub fn bring_back(cfg: &mut ShellConfig, mine: &[ItemPlace], shown_before: [bool; 9]) {
    // Your items in the end zone go before the layout's own, in order.
    let mut end_at = 0;
    for m in mine {
        if cfg.plugins.is_removed(&m.id) {
            continue;
        }
        let i = ItemZone::ALL.iter().position(|z| *z == m.zone).unwrap_or(0);
        let mut zone = m.zone;
        if !zone.shows(cfg) && shown_before[i] {
            // Its side bar went with the switch: onto the bar.
            zone.list(cfg).retain(|x| *x != m.id);
            zone = zone.on_bar();
        } else if zone.get(cfg).contains(&m.id) {
            continue;
        }
        if shown(cfg, &m.id) || (!zone.shows(cfg) && anywhere(cfg, &m.id)) {
            continue;
        }
        let list = zone.list(cfg);
        if zone == ItemZone::End {
            list.insert(end_at.min(list.len()), m.id.clone());
            end_at += 1;
        } else {
            list.push(m.id.clone());
        }
    }
    let present: Vec<String> = cfg
        .bar()
        .yours
        .iter()
        .filter(|id| anywhere(cfg, id))
        .cloned()
        .collect();
    cfg.bar_mut().yours = present;
}

/// The items hidden on the bars before a switch ([`hidden`]).
pub struct Hidden {
    /// The hidden list of each place ([`PLACES`]).
    lists: [Vec<String>; 3],
    /// The hidden items that show nowhere, each with the places that show
    /// it hidden.
    ids: Vec<(String, [bool; 3])>,
}

/// The bar and the two side bars, each with its own hidden items.
const PLACES: [[ItemZone; 3]; 3] = [ItemZone::BAR, ItemZone::RAIL, ItemZone::RIGHT];

/// Whether `id` sits on a bar that shows.
fn on_place(cfg: &ShellConfig, place: usize, id: &String) -> bool {
    PLACES[place]
        .iter()
        .any(|z| z.shows(cfg) && z.get(cfg).contains(id))
}

/// What you hid, before a Look, preset or style moves items
/// ([`Hidden::keep`] after it).
pub fn hidden(cfg: &ShellConfig) -> Hidden {
    let lists = [
        &cfg.bar().hidden_items,
        &cfg.side_bars.left.hidden_items,
        &cfg.side_bars.right.hidden_items,
    ]
    .map(Clone::clone);
    let mut ids: Vec<(String, [bool; 3])> = Vec::new();
    for id in lists.iter().flatten() {
        let on = [0, 1, 2].map(|p| on_place(cfg, p, id));
        let visible = (0..PLACES.len()).any(|p| !lists[p].contains(id) && on[p]);
        if !visible && !ids.iter().any(|(x, _)| x == id) {
            ids.push((id.clone(), on));
        }
    }
    Hidden { lists, ids }
}

impl Hidden {
    /// Hiding an item is your choice, whoever lays the bars out: an item
    /// that moved to another bar is hidden there instead, and one the new
    /// layout leaves out is still hidden when it comes back.
    pub fn keep(self, cfg: &mut ShellConfig) {
        let Hidden { mut lists, ids } = self;
        for (id, before) in &ids {
            let here = [0, 1, 2].map(|p| on_place(cfg, p, id));
            if !here.contains(&true) {
                continue;
            }
            for (place, (list, here)) in lists.iter_mut().zip(here).enumerate() {
                if !here {
                    // It moved away, unless it only waits on a side bar that
                    // was off all along: hidden there for when it comes on.
                    if before[place] || !PLACES[place].iter().any(|z| z.get(cfg).contains(id)) {
                        list.retain(|x| x != id);
                    }
                } else if !list.contains(id) {
                    list.push(id.clone());
                }
            }
        }
        let [bar, left, right] = lists;
        cfg.bar_mut().hidden_items = bar;
        cfg.side_bars.left.hidden_items = left;
        cfg.side_bars.right.hidden_items = right;
    }
}

/// Lays `layout` out on the bars: what the last preset or Look laid out
/// goes, the layout's zones get its items (skipping a plugin you removed
/// and an item of yours that still shows elsewhere), your items come back
/// ([`bring_back`]) and the layout's items are recorded. Set the side
/// bars' on / off state (a style's rail) before calling. Returns the ids
/// it placed.
pub fn lay_out(
    cfg: &mut ShellConfig,
    layout: &Layout,
    shown_before: [bool; 9],
    mine: &[ItemPlace],
) -> Vec<String> {
    let redefined: Vec<ItemZone> = ItemZone::BAR
        .into_iter()
        .chain(
            layout
                .rail
                .as_ref()
                .map(|_| ItemZone::RAIL)
                .into_iter()
                .flatten(),
        )
        .collect();
    let mut placed = Vec::new();
    match cfg.bar_mut().layout_items.take() {
        Some(prev) => {
            for p in prev {
                if !cfg.bar().yours.contains(&p.id) {
                    p.zone.list(cfg).retain(|x| *x != p.id);
                }
            }
        }
        // The first recorded layout: what sits in the zones it leaves alone
        // and isn't yours (a side bar's shipped items) stays the presets',
        // so it never turns into yours.
        None => {
            for zone in ItemZone::ALL.into_iter().filter(|z| !redefined.contains(z)) {
                let ids: Vec<String> = zone
                    .get(cfg)
                    .iter()
                    .filter(|id| !mine.iter().any(|m| m.id == **id))
                    .cloned()
                    .collect();
                cfg.bar_mut().preset_kept.extend(ids);
            }
        }
    }
    // Yours that stay where they are (a zone this layout leaves alone).
    let kept_elsewhere = |cfg: &ShellConfig, id: &str| {
        mine.iter().any(|m| {
            m.id == id
                && !redefined.contains(&m.zone)
                && m.zone.shows(cfg)
                && m.zone.get(cfg).iter().any(|x| x == id)
        })
    };
    let zones = ItemZone::BAR.into_iter().zip(layout.bar.iter()).chain(
        layout
            .rail
            .iter()
            .flat_map(|r| ItemZone::RAIL.into_iter().zip(r.iter())),
    );
    let zones: Vec<(ItemZone, &Vec<String>)> = zones.collect();
    for (zone, _) in &zones {
        zone.list(cfg).clear();
    }
    for (zone, ids) in zones {
        for id in ids {
            if cfg.plugins.is_removed(id)
                || anywhere_in(cfg, &redefined, id)
                || kept_elsewhere(cfg, id)
            {
                continue;
            }
            let list = zone.list(cfg);
            let index = list.len();
            list.push(id.clone());
            placed.push(ItemPlace {
                id: id.clone(),
                zone,
                index,
            });
        }
    }
    let ids = placed.iter().map(|p| p.id.clone()).collect();
    // An item of yours the layout has too stays yours.
    for m in mine {
        if placed.iter().any(|p| p.id == m.id) {
            mark_yours(cfg, &m.id);
        }
    }
    cfg.bar_mut().layout_items = Some(placed);
    bring_back(cfg, mine, shown_before);
    ids
}

/// Puts `items` on the bar in place of a layout's own (a rail keeps its), and
/// records them as the layout's: a Look being written holds them, never as
/// items of yours.
pub(crate) fn replace_bar(cfg: &mut ShellConfig, items: &[Vec<&'static str>; 3]) {
    let mut placed = cfg.bar_mut().layout_items.take().unwrap_or_default();
    placed.retain(|p| !ItemZone::BAR.contains(&p.zone));
    for (zone, ids) in ItemZone::BAR.into_iter().zip(items) {
        *zone.list(cfg) = ids.iter().map(|id| id.to_string()).collect();
        placed.extend(ids.iter().enumerate().map(|(index, id)| ItemPlace { id: id.to_string(), zone, index }));
    }
    cfg.bar_mut().layout_items = Some(placed);
}

fn anywhere_in(cfg: &ShellConfig, zones: &[ItemZone], id: &str) -> bool {
    zones.iter().any(|z| z.get(cfg).iter().any(|x| x == id))
}

/// Marks `id` as yours (you placed or moved it).
pub fn mark_yours(cfg: &mut ShellConfig, id: &str) {
    if !cfg.bar().yours.iter().any(|x| x == id) {
        cfg.bar_mut().yours.push(id.to_string());
    }
}

/// Forgets `id` as yours (you took it off every bar).
pub fn unmark_yours(cfg: &mut ShellConfig, id: &str) {
    if !anywhere(cfg, id) {
        cfg.bar_mut().yours.retain(|x| x != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    fn all(cfg: &ShellConfig) -> Vec<String> {
        ItemZone::ALL
            .iter()
            .filter(|z| z.shows(cfg))
            .flat_map(|z| z.get(cfg).iter().cloned())
            .collect()
    }

    fn on_bar(cfg: &ShellConfig, id: &String) -> bool {
        ItemZone::BAR.iter().any(|z| z.get(cfg).contains(id))
    }

    fn switch(cfg: &mut ShellConfig, layout: &Layout) {
        let (mine, before) = (yours(cfg), showing(cfg));
        lay_out(cfg, layout, before, &mine);
    }

    /// An item hidden on the bar stays hidden on a style's rail and back on
    /// the bar; one shown on the rail comes back shown.
    #[test]
    fn a_hidden_item_stays_hidden_where_a_style_moves_it() {
        use crate::bar_styles::{BarStyle, clear};
        let workspaces = "workspaces".to_string();
        let mine = {
            let mut c = ShellConfig::default();
            c.bar_mut().hidden_items = vec![workspaces.clone(), "gone".into()];
            c
        };
        assert!(on_bar(&mine, &workspaces));
        let mut c = mine.clone();
        BarStyle::RamlTram.apply(&mut c);
        assert!(c.side_bars.left.zones().iter().any(|z| z.contains(&workspaces)) && !on_bar(&c, &workspaces), "fixture: the rail takes them");
        assert!(!c.side_bars.left.shows_item(&workspaces));
        assert_eq!(c.bar().hidden_items, ["gone"], "an item on no bar keeps its entry");
        let mut back = c.clone();
        clear(&mut back);
        assert!(on_bar(&back, &workspaces) && !back.bar().shows_item(&workspaces));
        assert!(back.side_bars.left.hidden_items.is_empty());
        c.side_bars.left.hidden_items.clear();
        clear(&mut c);
        assert!(c.bar().shows_item(&workspaces), "you showed it since");
    }

    /// Hidden on the bar and on a side bar that is off, an item stays hidden
    /// on both through a style, also for a style that fits its items late.
    #[test]
    fn a_hidden_item_stays_hidden_on_a_side_bar_that_is_off() {
        use crate::bar_styles::{BarStyle, upgrade};
        let mut c = ShellConfig::default();
        let clock = "clock".to_string();
        assert!(on_bar(&c, &clock) && !c.side_bars.enabled, "fixture");
        c.side_bars.right.middle = ids(&["clock"]);
        c.side_bars.right.hidden_items = ids(&["clock"]);
        c.bar_mut().hidden_items = ids(&["clock"]);
        BarStyle::TileDock.apply(&mut c);
        assert_eq!(c.side_bars.right.hidden_items, ["clock"]);
        c.side_bars.enabled = true;
        c.side_bars.right.enabled = true;
        assert!(!c.side_bars.right.shows_item(&clock));

        // A style picked before styles fitted the items they keep.
        let mut old = ShellConfig::default();
        old.bar_mut().hidden_items = ids(&["workspaces"]);
        BarStyle::RamlTram.apply_look(&mut old);
        old.bar_mut().style_items = Default::default();
        for zone in ItemZone::RAIL {
            zone.list(&mut old).clear();
        }
        assert!(upgrade(&mut old));
        assert!(old.side_bars.left.zones().iter().any(|z| z.contains(&"workspaces".to_string())), "fixture: the rail takes them");
        assert!(!old.side_bars.left.shows_item("workspaces"));
        assert!(old.bar().hidden_items.is_empty());
    }

    /// A weather item on a side bar that is on asks for forecasts; a hidden
    /// one, or one on a side bar that is off, doesn't.
    #[test]
    fn a_side_bars_weather_counts_while_it_shows() {
        let weather = "weather";
        let mut c = ShellConfig::default();
        c.take_plugin_places(weather);
        c.wallpaper.show_weather = false;
        c.desktop.widgets.items.clear();
        c.side_bars.right.bottom = ids(&[weather]);
        c.side_bars.right.enabled = true;
        assert!(!c.shows_weather(), "the side bars are off");
        c.side_bars.enabled = true;
        assert!(c.shows_weather());
        // A bar of its own on that edge takes the side bar's place, on the
        // displays it shows on.
        c.bar_mut().position = crate::BarPosition::Right;
        assert!(!c.shows_weather());
        c.bar_mut().displays = crate::outputs::ScreenSet { show_on: crate::outputs::ScreenChoice::Selected, outputs: ids(&["DP-1"]) };
        assert!(c.shows_weather(), "the side bar shows on the other displays");
        c.bar_mut().position = crate::BarPosition::Top;
        c.side_bars.right.hidden_items = ids(&[weather]);
        assert!(!c.shows_weather());
        // Removing the plugin forgets that it was hidden.
        c.take_plugin_places(weather);
        assert!(c.side_bars.right.hidden_items.is_empty());
    }

    #[test]
    fn an_unrecorded_config_counts_only_what_you_added_as_yours() {
        let mut cfg = ShellConfig::default();
        assert!(yours(&cfg).is_empty(), "the shipped bar is nobody's own");
        cfg.bar_mut().right.insert(0, "pomodoro".into());
        cfg.bar_mut().left.push("my-plugin".into());
        let mine: Vec<String> = yours(&cfg).into_iter().map(|m| m.id).collect();
        assert_eq!(mine, ["my-plugin", "pomodoro"]);
    }

    #[test]
    fn your_items_survive_a_layout_and_come_once() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().left.push("my-plugin".into());
        cfg.bar_mut().right.insert(0, "pomodoro".into());
        let layout = Layout::from_ids([&["launcher"], &["clock"], &["pomodoro", "session"]], None);
        switch(&mut cfg, &layout);
        assert_eq!(cfg.bar().left, ["launcher", "my-plugin"]);
        assert_eq!(cfg.bar().center, ["clock"]);
        assert_eq!(
            cfg.bar().right,
            ["pomodoro", "session"],
            "pomodoro is the layout's too: once"
        );
        // Back and forth: stable.
        let other = Layout::from_ids([&["workspaces"], &[], &["audio"]], None);
        switch(&mut cfg, &other);
        let after_other = cfg.bar().clone();
        assert_eq!(cfg.bar().left, ["workspaces", "my-plugin"]);
        assert_eq!(
            cfg.bar().right,
            ["pomodoro", "audio"],
            "pomodoro was yours before the first layout"
        );
        for _ in 0..3 {
            switch(&mut cfg, &layout);
            switch(&mut cfg, &other);
        }
        assert_eq!(*cfg.bar(), after_other, "no drift");
    }

    #[test]
    fn an_item_you_moved_is_yours_and_one_you_removed_stays_away() {
        let mut cfg = ShellConfig::default();
        let layout = Layout::from_ids(
            [&["launcher", "workspaces"], &["clock"], &["session"]],
            None,
        );
        switch(&mut cfg, &layout);
        mark_yours(&mut cfg, "clock");
        cfg.bar_mut().center.clear();
        cfg.bar_mut().right.insert(0, "clock".into());
        cfg.bar_mut().left.push("weather".into());
        cfg.plugins.removed.push("weather".into());
        let other = Layout::from_ids([&["launcher"], &[], &["audio"]], None);
        switch(&mut cfg, &other);
        assert_eq!(cfg.bar().right, ["clock", "audio"]);
        assert!(!all(&cfg).iter().any(|i| i == "weather"));
    }

    #[test]
    fn a_side_bar_item_moves_to_the_bar_when_its_side_bar_goes() {
        let mut cfg = ShellConfig::default();
        cfg.side_bars.enabled = true;
        cfg.side_bars.left.enabled = true;
        cfg.side_bars.left.bottom = ids(&["my-plugin"]);
        let (mine, before) = (yours(&cfg), showing(&cfg));
        cfg.side_bars.enabled = false;
        lay_out(
            &mut cfg,
            &Layout::from_ids([&["launcher"], &[], &["session"]], None),
            before,
            &mine,
        );
        assert!(cfg.side_bars.left.bottom.is_empty());
        assert_eq!(cfg.bar().right, ["my-plugin", "session"]);
        // A side bar that wasn't showing keeps its items.
        let mut off = ShellConfig::default();
        off.side_bars.left.top = ids(&["my-plugin"]);
        switch(&mut off, &Layout::from_ids([&["launcher"], &[], &[]], None));
        assert_eq!(off.side_bars.left.top, ["my-plugin"]);
        assert_eq!(off.bar().left, ["launcher"]);
    }
}
