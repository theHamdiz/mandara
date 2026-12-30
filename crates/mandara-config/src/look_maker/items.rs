//! The items on a made Look's bar.
//!
//! [`ALWAYS`] is on every bar. Every other item has a chance of its own
//! ([`ITEMS`]): what most people look for is nearly always there, the rest
//! turns up now and then, so two bars rarely hold the same. A mood makes
//! the items that suit it likelier, [`Fill`] sets how full the bar gets, and
//! a bar that would get too full loses its least likely items first.
//!
//! These are the Look's own items: the ones you placed yourself stay through
//! every Look ([`crate::bar_items`]).

use super::{Bar, Dice, Mood, Placed};
use crate::BarLayout;
use crate::bar_styles::{BarStyle, TASKBAR};

/// The items of a bar: start, middle, end (top → bottom on a side bar).
pub type Zones = [Vec<&'static str>; 3];

/// How full the bar gets.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Fill {
    Few,
    Some,
    Many,
}

impl Fill {
    pub const ALL: [Fill; 3] = [Fill::Few, Fill::Some, Fill::Many];

    /// `chance` on such a bar. A power of it, so a fuller bar gains rare
    /// items and an emptier one still keeps the common ones.
    fn of(self, chance: f32) -> f32 {
        chance.clamp(0.0, 1.0).powf(match self {
            Fill::Few => 2.2,
            Fill::Some => 1.0,
            Fill::Many => 0.45,
        })
    }
}

/// On every bar: open an app, change workspace, the time, the sound, what
/// arrived, and leave.
pub const ALWAYS: [&str; 6] = ["launcher", "workspaces", "clock", "audio", "notifications", "session"];
/// The same for a bar of one tiny pill.
pub const ALWAYS_TINY: [&str; 4] = ["workspaces", "clock", "audio", "session"];

/// What an item is for: a mood likes some more than others.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Kind {
    Status,
    Now,
    Stats,
    Work,
    Tools,
}

struct Item {
    id: &'static str,
    chance: f32,
    kind: Kind,
    /// Needs the length of a bar along the top or bottom.
    wide: bool,
}

const fn item(id: &'static str, chance: f32, kind: Kind, wide: bool) -> Item {
    Item { id, chance, kind, wide }
}

/// Every item but the ones always there, the likeliest first.
const ITEMS: [Item; 21] = [
    item("tray", 0.9, Kind::Status, false),
    item("network", 0.85, Kind::Status, false),
    item("media", 0.75, Kind::Now, true),
    item("active-window", 0.6, Kind::Now, true),
    item("power", 0.6, Kind::Status, false),
    item("bluetooth", 0.5, Kind::Status, false),
    item("weather", 0.4, Kind::Now, true),
    item("clipboard", 0.3, Kind::Tools, false),
    item("resources", 0.25, Kind::Stats, true),
    item("screenshot", 0.25, Kind::Tools, false),
    item("mini-stats", 0.15, Kind::Stats, true),
    item("wallpaper", 0.15, Kind::Tools, false),
    item("todo", 0.12, Kind::Work, false),
    item("notes", 0.12, Kind::Work, false),
    item("pomodoro", 0.12, Kind::Work, true),
    item("color-picker", 0.1, Kind::Tools, false),
    item("net-speed", 0.1, Kind::Stats, true),
    item("drives", 0.08, Kind::Stats, false),
    item("keybinds", 0.08, Kind::Tools, false),
    item("processes", 0.05, Kind::Stats, true),
    // (Chosen by the bar style made of it only.)
    item(TASKBAR, 0.0, Kind::Now, true),
];

/// The most items in the start, middle and end of a bar along the top or
/// bottom, and of a side bar.
const ROOM: [usize; 3] = [5, 3, 9];
const ROOM_SIDE: [usize; 3] = [4, 2, 7];
/// The items a tiny pill takes in all.
const ROOM_TINY: usize = 6;

/// How much likelier `mood` makes an item of `kind`.
fn liking(mood: Option<Mood>, kind: Kind) -> f32 {
    match (mood, kind) {
        (Some(Mood::Focused), Kind::Work) => 3.5,
        (Some(Mood::Focused), Kind::Now) => 0.6,
        (Some(Mood::Lively | Mood::Playful), Kind::Now | Kind::Tools) => 1.5,
        (Some(Mood::Retro), Kind::Stats) => 3.0,
        (Some(Mood::Calm | Mood::Elegant), Kind::Stats | Kind::Tools | Kind::Work) => 0.5,
        _ => 1.0,
    }
}

/// The likeliest an item other than the ones always there gets.
const CHANCE_MAX: f32 = 0.97;

fn draw_fill(dice: &mut Dice, mood: Option<Mood>) -> Fill {
    let liked: &[Fill] = match mood {
        Some(Mood::Calm | Mood::Elegant) => &[Fill::Few],
        Some(Mood::Lively | Mood::Playful) => &[Fill::Many],
        _ => &[Fill::Some],
    };
    dice.pick_liked(&Fill::ALL, liked)
}

/// Where the clock and the workspaces go on a plain bar.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Order {
    /// The clock in the middle.
    Classic,
    /// The clock at the end, by the status items.
    MenuBar,
    /// The clock first, the workspaces in the middle.
    ClockFirst,
}

/// The items `seed` puts on the bar `placed`. `dock`: the dock has the
/// middle, so everything is to either side of it.
pub(super) fn draw(seed: u64, placed: Placed, mood: Option<Mood>, fill: Option<Fill>, dock: bool) -> Zones {
    let mut dice = Dice::new(seed, "items");
    // (Drawn whatever you set, so setting one thing leaves the rest.)
    let drawn = draw_fill(&mut dice, mood);
    let fill = fill.unwrap_or(drawn);
    let order = dice.pick(&[Order::Classic, Order::Classic, Order::Classic, Order::MenuBar, Order::ClockFirst]);
    let tools = dice.pick(&[0, 2]);
    let tiny = placed.bar == Bar::Plain(BarLayout::Micro);
    let side = placed.position.is_vertical();
    let style = match placed.bar {
        Bar::Style(style) => Some(style),
        Bar::Plain(_) => None,
    };
    // One shape in the middle of the edge needs its clock there.
    let order = match placed.bar {
        Bar::Plain(BarLayout::Notch | BarLayout::ContiguousIsland | BarLayout::Micro) => Order::Classic,
        _ if dock && order == Order::Classic => Order::MenuBar,
        _ => order,
    };
    let always: &[&str] = if tiny { &ALWAYS_TINY } else { &ALWAYS };
    let signature = style.map(BarStyle::signature).unwrap_or([&[], &[], &[]]);
    let made_of = |id: &str| signature.iter().any(|z| z.contains(&id));
    let chance = |id: &str| -> f32 {
        if always.contains(&id) || made_of(id) {
            return 1.0;
        }
        match ITEMS.iter().find(|i| i.id == id) {
            Some(i) if side && i.wide => 0.0,
            Some(i) => fill.of((i.chance * liking(mood, i.kind)).min(CHANCE_MAX)),
            // A tiny pill's others.
            None => fill.of(0.5),
        }
    };
    // What the style's rail holds isn't on its bar too.
    let railed = |id: &str| style.and_then(BarStyle::rail).is_some_and(|r| r.iter().any(|z| z.contains(&id)));
    let mut zones = Zones::default();
    for id in ALWAYS.into_iter().chain(ITEMS.iter().map(|i| i.id)) {
        let chance = chance(id);
        // (Every item draws, so one of them never changes another's luck.)
        let lucky = dice.unit() < chance;
        if lucky && !railed(id) {
            let at = if tiny { 1 } else { zone(id, style, order, tools) };
            zones[if dock && at == 1 { 0 } else { at }].push(id);
        }
    }
    let room = if tiny { [0, ROOM_TINY, 0] } else if side { ROOM_SIDE } else { ROOM };
    for (at, (zone, room)) in zones.iter_mut().zip(room).enumerate() {
        while zone.len() > room {
            let Some(least) = (0..zone.len()).filter(|&n| chance(zone[n]) < 1.0).min_by(|&a, &b| chance(zone[a]).total_cmp(&chance(zone[b]))) else { break };
            zone.remove(least);
        }
        zone.sort_by_key(|id| rank(id, at));
    }
    zones
}

/// The zone `id` goes to: where the bar's style has it, else by what it is.
fn zone(id: &str, style: Option<BarStyle>, order: Order, tools: usize) -> usize {
    if let Some(at) = style.and_then(|s| s.zones().iter().position(|z| z.contains(&id))) {
        return at;
    }
    // The clock's own neighbours follow it.
    let clock = match style {
        Some(style) => style.zones().iter().position(|z| z.contains(&"clock")).unwrap_or(1),
        None => match order {
            Order::Classic => 1,
            Order::MenuBar => 2,
            Order::ClockFirst => 0,
        },
    };
    match id {
        "clock" => clock,
        "workspaces" if style.is_none() && order == Order::ClockFirst => 1,
        "launcher" | "workspaces" | "active-window" => 0,
        // The taskbar has the middle to itself.
        "weather" | "media" | "pomodoro" if style == Some(BarStyle::Taskbar) => 0,
        "weather" => clock,
        "media" | "pomodoro" => 1,
        _ if ITEMS.iter().any(|i| i.id == id && matches!(i.kind, Kind::Tools | Kind::Work)) => tools,
        _ => 2,
    }
}

/// The order of items within a zone.
const SEQUENCE: [&str; 27] = [
    "launcher", "workspaces", TASKBAR, "active-window", "processes", "screenshot", "clipboard", "color-picker", "wallpaper", "keybinds", "todo", "notes", "weather", "clock", "media", "pomodoro", "mini-stats", "resources",
    "net-speed", "drives", "tray", "network", "bluetooth", "audio", "power", "notifications", "session",
];

fn rank(id: &str, zone: usize) -> usize {
    let at = |id: &str| SEQUENCE.iter().position(|s| *s == id).unwrap_or(SEQUENCE.len()) * 2;
    match (id, zone) {
        // First thing on the bar after the launcher, or last before what
        // arrived.
        ("clock", 0) => at("launcher") + 1,
        ("clock", 2) => at("power") + 1,
        _ => at(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BarPosition;

    fn bar(bar: Bar) -> Placed {
        let position = match bar {
            Bar::Style(s) => s.position(),
            Bar::Plain(_) => BarPosition::Top,
        };
        Placed { bar, position, hides: false }
    }

    fn all(z: &Zones) -> Vec<&'static str> {
        z.iter().flatten().copied().collect()
    }

    /// Whatever the seed, bar and mood: what is always there is there (on
    /// the bar or its rail), nothing twice, and never more than fits.
    #[test]
    fn every_bar_has_its_constants_once_and_fits() {
        let side = Placed { bar: Bar::Plain(BarLayout::MinimalEdge), position: BarPosition::Left, hides: false };
        for placed in Bar::ALL.map(bar).into_iter().chain([side]) {
            let rail: Vec<&str> = match placed.bar {
                Bar::Style(s) => s.rail().iter().flatten().flat_map(|z| z.iter().copied()).collect(),
                Bar::Plain(_) => Vec::new(),
            };
            let tiny = placed.bar == Bar::Plain(BarLayout::Micro);
            for seed in 0..300 {
                for mood in [None, Some(Mood::Lively), Some(Mood::Calm)] {
                    let zones = draw(seed, placed, mood, None, false);
                    let got = all(&zones);
                    let mut once = got.clone();
                    once.sort_unstable();
                    once.dedup();
                    assert_eq!(once.len(), got.len(), "{got:?}");
                    for id in if tiny { &ALWAYS_TINY[..] } else { &ALWAYS[..] } {
                        assert!(got.contains(id) != rail.contains(id), "{id}: {got:?} with {rail:?}");
                    }
                    let room = if placed.position.is_vertical() { ROOM_SIDE } else { ROOM };
                    assert!(tiny || zones.iter().zip(room).all(|(z, r)| z.len() <= r), "{zones:?}");
                    assert!(!placed.position.is_vertical() || !got.iter().any(|id| ITEMS.iter().any(|i| i.id == *id && i.wide)), "{got:?}");
                }
            }
        }
    }

    /// With the dock in the middle nothing else is there, and nothing that
    /// belongs on every bar is lost.
    #[test]
    fn a_dock_between_the_pills_has_the_middle_to_itself() {
        let placed = Placed { position: BarPosition::Bottom, ..bar(Bar::Plain(BarLayout::FloatingPills)) };
        for seed in 0..300 {
            let zones = draw(seed, placed, None, None, true);
            assert!(zones[1].is_empty(), "{zones:?}");
            assert!(ALWAYS.iter().all(|id| zones.iter().any(|z| z.contains(id))), "{zones:?}");
        }
    }

    /// The more an item matters, the more bars have it, and no chance is
    /// just for show.
    #[test]
    fn what_matters_more_turns_up_more() {
        let placed = bar(Bar::Plain(BarLayout::MinimalEdge));
        let bars: Vec<_> = (0..4000).map(|seed| all(&draw(seed, placed, None, Some(Fill::Some), false))).collect();
        let share = |id: &str| bars.iter().filter(|b| b.contains(&id)).count() as f32 / bars.len() as f32;
        for i in &ITEMS {
            assert!((share(i.id) - i.chance).abs() < 0.06, "{}: {} for {}", i.id, share(i.id), i.chance);
        }
        assert!(ITEMS.windows(2).all(|w| w[0].chance >= w[1].chance), "the likeliest first");
        let mut different = bars.clone();
        different.sort();
        different.dedup();
        assert!(different.len() > bars.len() / 4, "only {} different bars", different.len());
    }

    #[test]
    fn a_fuller_bar_and_a_mood_change_the_odds() {
        let placed = bar(Bar::Plain(BarLayout::MinimalEdge));
        let share = |id: &str, mood, fill| (0..1500).filter(|&s| all(&draw(s, placed, mood, fill, false)).contains(&id)).count();
        let size = |fill| (0..500).map(|s| all(&draw(s, placed, None, Some(fill), false)).len()).sum::<usize>();
        assert!(size(Fill::Few) < size(Fill::Some) && size(Fill::Some) < size(Fill::Many));
        let some = Some(Fill::Some);
        assert!(share("todo", Some(Mood::Focused), some) > 2 * share("todo", None, some));
        assert!(share("resources", Some(Mood::Retro), some) > 2 * share("resources", None, some));
        assert!(share("tray", None, Some(Fill::Few)) > 1000, "even a bare bar mostly keeps the tray");
    }

    /// The items a style is made of come with it, in their place.
    #[test]
    fn a_style_keeps_what_it_is_made_of() {
        for style in BarStyle::ALL {
            for seed in 0..100 {
                let zones = draw(seed, bar(Bar::Style(style)), None, Some(Fill::Few), false);
                for (got, own) in zones.iter().zip(style.signature()) {
                    assert!(own.iter().all(|id| got.contains(id)), "{style:?}: {zones:?}");
                }
            }
        }
    }

    #[test]
    fn every_item_has_its_place_in_the_order() {
        for id in ALWAYS.into_iter().chain(ITEMS.iter().map(|i| i.id)) {
            assert_eq!(SEQUENCE.iter().filter(|s| **s == id).count(), 1, "{id}");
        }
        assert_eq!(SEQUENCE.len(), ALWAYS.len() + ITEMS.len());
    }
}
