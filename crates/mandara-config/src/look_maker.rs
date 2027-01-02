//! Makes new Looks (Studio → Themes → Looks): a number and your wishes in,
//! a whole Look out.
//!
//! [`make`] is a pure function: the same `seed` and [`Wishes`] always give
//! the same Look, and every seed gives another one, so nothing has to be
//! kept to go back to one you liked. A wish is an answer to a friendly
//! question ([`Mood`], [`Colors`], …) or a value you set yourself
//! ([`Own`]), which wins. What you leave open is drawn from the seed, each
//! part from a draw of its own: answering one question changes what it asks
//! about and leaves the rest of the Look as it was.
//!
//! A made Look starts from the built-in one with the same kind of bar
//! ([`Made::parent`]) and is written as a Look of yours over it
//! ([`Made::look`]), so it takes the same checks, files and code path.
//!
//! Nothing here touches the disk. Trying a made Look on ([`try_on`]) marks
//! your setup as a [`Trial`]: `looks.active` is [`TRIAL_ID`], which can't
//! name a file, so nothing you change meanwhile is kept as a Look until you
//! save it yourself.

mod art;
mod items;
mod voice;

pub use art::{Art, Elements, ORNAMENT_AREA, clock_size};
pub use items::{Fill, Zones};
use voice::Voice;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::bar_styles::BarStyle;
use crate::components::ComponentPreset;
use crate::desktop::DesignLanguage;
use crate::desktop_widgets::{Anchor, ClockFace, DesktopWidget};
use crate::looks::kept::{Changed, Kept, Under};
use crate::looks::{self, LookBar, LookDef, LookDock, LookOptions, LookVisualizer};
use crate::motion::Preset as Motion;
use crate::user_looks::{self, UserLook};
use crate::{BarLayout, BarPosition, ShellConfig};
use mandara_theme::{Color, SchemeVariant, ThemeSource};

/// `looks.active` while a made Look is tried on. Not a valid Look id
/// ([`user_looks::valid_id`]): no file can have it.
pub const TRIAL_ID: &str = "-trying-";

/// How the desktop should feel.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mood {
    Calm,
    Lively,
    Focused,
    Elegant,
    Playful,
    Retro,
}

/// The colours you like.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Colors {
    /// Close to your wallpaper's ([`Wishes::wallpaper`]).
    Wallpaper,
    Blues,
    Greens,
    Golds,
    Reds,
    Purples,
    Grays,
}

/// Where the bar goes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Top,
    Bottom,
    Side,
    /// A tiny pill that hides until the pointer touches its edge.
    Hidden,
}

/// How much the desktop shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Amount {
    Nothing,
    Clock,
    Few,
    Everything,
}

/// The shapes you like.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Corners {
    Sharp,
    Soft,
    Round,
}

/// How things move.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Feel {
    Gentle,
    Quick,
    Bouncy,
}

/// A bar: a plain layout, or a bar style with a look of its own.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Bar {
    Plain(BarLayout),
    Style(BarStyle),
}

impl Bar {
    pub const ALL: [Bar; 16] = [
        Bar::Plain(BarLayout::MinimalEdge),
        Bar::Plain(BarLayout::FloatingPills),
        Bar::Plain(BarLayout::ContiguousIsland),
        Bar::Plain(BarLayout::Notch),
        Bar::Plain(BarLayout::Hairline),
        Bar::Plain(BarLayout::Micro),
        Bar::Style(BarStyle::Expressive),
        Bar::Style(BarStyle::TileDock),
        Bar::Style(BarStyle::Rail),
        Bar::Style(BarStyle::Segmented),
        Bar::Style(BarStyle::SystemMonitor),
        Bar::Style(BarStyle::StanleyBridge),
        Bar::Style(BarStyle::PharosBeam),
        Bar::Style(BarStyle::RamlTram),
        Bar::Style(BarStyle::Taskbar),
        Bar::Style(BarStyle::MontazaPier),
    ];
}

/// The parts of a Look you set yourself; `None` leaves one to the seed and
/// your answers.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Own {
    /// The art direction everything follows.
    pub art: Option<Art>,
    /// `Some(false)`: nothing drawn behind and beside the widgets.
    pub ornament: Option<bool>,
    /// The colour's hue (degrees) and strength (OKLCH chroma).
    pub hue: Option<f32>,
    pub chroma: Option<f32>,
    pub variant: Option<SchemeVariant>,
    pub bar: Option<Bar>,
    /// The edge of a plain bar (a bar style brings its own).
    pub position: Option<BarPosition>,
    /// How full the bar gets.
    pub fill: Option<Fill>,
    /// Another draw of the bar's items with every new number; what else the
    /// Look has stays.
    pub items: u64,
    pub radius: Option<f32>,
    pub components: Option<ComponentPreset>,
    pub motion: Option<Motion>,
    /// `Some(None)`: no clock.
    pub clock: Option<Option<ClockFace>>,
    pub display_font: Option<&'static str>,
    pub music: Option<bool>,
    pub calendar: Option<bool>,
    pub monitor: Option<bool>,
    pub visualizer: Option<LookVisualizer>,
}

/// What you asked for; everything open by default.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Wishes {
    pub mood: Option<Mood>,
    pub colors: Option<Colors>,
    pub dark: Option<bool>,
    /// What everything is made of.
    pub language: Option<DesignLanguage>,
    pub place: Option<Place>,
    pub amount: Option<Amount>,
    pub corners: Option<Corners>,
    pub feel: Option<Feel>,
    /// Your wallpaper's main colour (OKLCH chroma and hue), for
    /// [`Colors::Wallpaper`].
    pub wallpaper: Option<(f32, f32)>,
    /// Your own bar, which then stays as it is: the Look is drawn round it.
    pub your_bar: Option<YourBar>,
    /// Your own desktop widgets stay, and it brings none.
    pub your_widgets: bool,
    pub own: Own,
}

/// The bar you have, where a Look is to leave it alone.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct YourBar {
    look: LookBar,
    hides: bool,
}

impl YourBar {
    pub fn of(cfg: &ShellConfig) -> Self {
        let bar = cfg.bar();
        Self { look: LookBar::of(bar), hides: bar.auto_hide.mode != crate::desktop::AutoHideMode::default() }
    }

    fn placed(self) -> Placed {
        let bar = match self.look {
            LookBar::Plain { layout, .. } => Bar::Plain(layout),
            LookBar::Style(style) => Bar::Style(style),
        };
        Placed { bar, position: self.look.position(), hides: self.hides }
    }
}

impl Wishes {
    /// What it leaves of yours.
    pub fn kept(&self) -> Kept {
        Kept { bars: self.your_bar.is_some(), widgets: self.your_widgets }
    }

    // An answer replaces what you set yourself for the same part before it:
    // the last thing you asked for counts.

    pub fn answer_mood(&mut self, v: Option<Mood>) {
        self.mood = v;
        self.own.art = None;
    }

    pub fn answer_colors(&mut self, v: Option<Colors>) {
        self.colors = v;
        (self.own.hue, self.own.chroma, self.own.variant) = (None, None, None);
    }

    pub fn answer_place(&mut self, v: Option<Place>) {
        self.place = v;
        (self.own.bar, self.own.position) = (None, None);
    }

    pub fn answer_amount(&mut self, v: Option<Amount>) {
        self.amount = v;
        let own = &mut self.own;
        (own.clock, own.visualizer) = (None, None);
        (own.music, own.calendar, own.monitor) = (None, None, None);
    }

    pub fn answer_corners(&mut self, v: Option<Corners>) {
        self.corners = v;
        (self.own.radius, self.own.components) = (None, None);
    }

    pub fn answer_feel(&mut self, v: Option<Feel>) {
        self.feel = v;
        self.own.motion = None;
    }
}

/// The display faces a made Look picks from (all shipped or offered by
/// Studio; a missing one falls back to the usual display face).
pub const DISPLAY_FONTS: [&str; 5] = ["Alexandria", "Inter", "JetBrains Mono", "Amiri", "Bangers"];

/// The clock faces to choose from: all but the one whose lines you write.
pub fn clock_faces() -> impl Iterator<Item = ClockFace> {
    ClockFace::ALL.into_iter().filter(|f| *f != ClockFace::Template)
}

/// The ranges of what you can set yourself.
pub const HUE_MAX: f32 = 360.0;
pub const CHROMA_MAX: f32 = 0.22;
pub const RADIUS_MAX: f32 = 2.0;

// ── Drawing ─────────────────────────────────────────────────────────────

/// Draws for one part of a Look: the same `seed` and `part` always draw the
/// same values, and parts don't disturb each other.
struct Dice(u64);

impl Dice {
    fn new(seed: u64, part: &str) -> Self {
        Self(seed ^ user_looks::fnv1a(part.as_bytes()))
    }

    /// SplitMix64.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// `0.0..1.0`
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn within(&mut self, (lo, hi): (f32, f32)) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }

    /// One of `from`, those in `liked` [`LIKED_WEIGHT`] times as often.
    fn pick_liked<T: Copy + PartialEq>(&mut self, from: &[T], liked: &[T]) -> T {
        let weight = |t: &T| if liked.contains(t) { LIKED_WEIGHT } else { 1 };
        let total: u64 = from.iter().map(weight).sum();
        let mut at = self.next() % total;
        for t in from {
            let w = weight(t);
            if at < w {
                return *t;
            }
            at -= w;
        }
        from[0]
    }
}

/// To two digits: what a slider would have set.
fn rounded(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// How much likelier a mood makes the parts that suit it.
const LIKED_WEIGHT: u64 = 6;
/// How often a Look is dark when you don't say.
const DARK_CHANCE: f32 = 0.65;

/// The seed of variation `n` of the Look made from `seed`.
pub fn variation(seed: u64, n: u64) -> u64 {
    Dice(seed.rotate_left(17) ^ n.wrapping_mul(0xd6e8_feb8_6659_fd93)).next()
}

// ── Colour ──────────────────────────────────────────────────────────────

/// Below this chroma a colour reads as gray.
const GRAY_CHROMA: f32 = 0.025;
/// How far a hue strays from your wallpaper's (degrees).
const WALLPAPER_STRAY: f32 = 14.0;

fn draw_color(seed: u64, w: &Wishes, art: &Voice) -> ((f32, f32, f32), SchemeVariant) {
    let mut dice = Dice::new(seed, "color");
    let hue = match w.colors {
        Some(Colors::Blues) => dice.within((195.0, 262.0)),
        Some(Colors::Greens) => dice.within((128.0, 178.0)),
        Some(Colors::Golds) => dice.within((64.0, 102.0)),
        Some(Colors::Reds) => dice.within((14.0, 52.0)),
        Some(Colors::Purples) => dice.within((290.0, 358.0)),
        Some(Colors::Wallpaper) => {
            let at = w.wallpaper.map_or(0.0, |(_, h)| h);
            at + dice.within((-WALLPAPER_STRAY, WALLPAPER_STRAY))
        }
        Some(Colors::Grays) => dice.within((0.0, HUE_MAX)),
        None => match art.hues {
            [] => dice.within((0.0, HUE_MAX)),
            hues => {
                let hues = dice.pick(hues);
                dice.within(hues)
            }
        },
    };
    let strength = match w.mood {
        Some(Mood::Calm) => (0.04, 0.09),
        Some(Mood::Focused) => (0.03, 0.09),
        Some(Mood::Elegant) => (0.05, 0.11),
        Some(Mood::Retro) => (0.09, 0.16),
        Some(Mood::Lively | Mood::Playful) => (0.13, 0.2),
        None => (0.05, 0.18),
    };
    let strength = if w.colors.is_none() { art.chroma } else { strength };
    let strength = dice.within(strength);
    let chroma = match w.colors {
        Some(Colors::Grays) => dice.within((0.0, GRAY_CHROMA)),
        Some(Colors::Wallpaper) => w.wallpaper.map_or(strength, |(c, _)| c.clamp(0.0, CHROMA_MAX)),
        _ => strength,
    };
    let light = dice.within((0.54, 0.76));
    let own = &w.own;
    let gray = own.chroma.unwrap_or(chroma) < GRAY_CHROMA && own.hue.is_none();
    use SchemeVariant as V;
    let variant = own.variant.unwrap_or_else(|| {
        let mut dice = Dice::new(seed, "variant");
        // Expressive and Fruit Salad turn the hue away from the colour they
        // start from, so only a Look whose colour you left open takes them.
        let asked = w.colors.is_some() || own.hue.is_some();
        if gray {
            V::Monochrome
        } else if own.chroma.is_some() {
            // The one that keeps the strength you set.
            V::Fidelity
        } else {
            if art.material() && !asked {
                return dice.pick(&[V::TonalSpot, V::TonalSpot, V::Vibrant, V::Expressive, V::Content, V::Rainbow]);
            }
            let liked = art.variants;
            let from: &[V] = if asked {
                &[V::TonalSpot, V::Vibrant, V::Fidelity]
            } else {
                &[V::TonalSpot, V::Vibrant, V::Fidelity, V::Expressive, V::FruitSalad]
            };
            dice.pick_liked(from, liked)
        }
    });
    let hue = own.hue.unwrap_or(hue).rem_euclid(HUE_MAX);
    ((light, own.chroma.unwrap_or(chroma).clamp(0.0, CHROMA_MAX), hue), variant)
}

// ── The bar ─────────────────────────────────────────────────────────────

/// A bar, its edge, and whether it hides.
#[derive(Copy, Clone, PartialEq)]
struct Placed {
    bar: Bar,
    position: BarPosition,
    hides: bool,
}

fn draw_bar(seed: u64, w: &Wishes, art: &Voice) -> Placed {
    if let Some(yours) = w.your_bar {
        return yours.placed();
    }
    let mut dice = Dice::new(seed, "bar");
    let edges = |place: Option<Place>, dice: &mut Dice| match place {
        Some(Place::Top | Place::Hidden) => BarPosition::Top,
        Some(Place::Bottom) => BarPosition::Bottom,
        Some(Place::Side) => dice.pick(&[BarPosition::Left, BarPosition::Right]),
        None => dice.pick(&[BarPosition::Top, BarPosition::Top, BarPosition::Bottom, BarPosition::Left, BarPosition::Right]),
    };
    let drawn = edges(w.place, &mut dice);
    let position = w.own.position.unwrap_or(drawn);
    if let Some(bar) = w.own.bar {
        return Placed {
            bar,
            position: match bar {
                Bar::Style(style) => style.position(),
                // A side bar has one shape: a layout you pick is for the
                // top or bottom unless you also pick the edge.
                Bar::Plain(_) if w.own.position.is_none() && position.is_vertical() => BarPosition::Top,
                Bar::Plain(_) => position,
            },
            hides: false,
        };
    }
    if w.place == Some(Place::Hidden) && w.own.position.is_none() {
        return Placed { bar: Bar::Plain(BarLayout::Micro), position, hides: true };
    }
    use BarLayout as L;
    let plain = |l| Bar::Plain(l);
    // A bar style sits on its own edge: only the ones on this one. An edge
    // you set yourself is a plain bar's.
    let mut from: Vec<Bar> = if position.is_vertical() {
        vec![plain(L::MinimalEdge)]
    } else {
        [L::MinimalEdge, L::FloatingPills, L::ContiguousIsland, L::Notch, L::Hairline, L::Micro].map(plain).to_vec()
    };
    if w.own.position.is_none() {
        from.extend(BarStyle::ALL.into_iter().filter(|s| s.position() == position).map(Bar::Style));
    }
    let liked = art.bars;
    Placed { bar: dice.pick_liked(&from, liked), position, hides: false }
}

/// The built-in Look a made one starts from: the same bar style, or the
/// same edge for a plain bar (a bottom bar's has no dock to sit on it).
fn parent_of(placed: Placed) -> &'static LookDef {
    let id = match placed.bar {
        Bar::Style(style) => match style {
            BarStyle::Expressive => "corniche-frame",
            BarStyle::TileDock => "souk-tiles",
            BarStyle::Rail => "lighthouse-rail",
            BarStyle::Segmented => "sea-glass",
            BarStyle::SystemMonitor => "phosphor",
            BarStyle::StanleyBridge => "stanley-arches",
            BarStyle::PharosBeam => "pharos-lantern",
            BarStyle::RamlTram => "raml-line",
            BarStyle::Taskbar => "redmond",
            BarStyle::MontazaPier => "antoniadis-garden",
        },
        Bar::Plain(_) if placed.hides => "zen",
        Bar::Plain(_) if placed.position.is_vertical() => "night-frame",
        Bar::Plain(_) if placed.position == BarPosition::Bottom => "library-desk",
        Bar::Plain(BarLayout::Hairline) => "pharos-ink",
        Bar::Plain(BarLayout::Micro) => "anfushi-wave",
        Bar::Plain(_) => "corniche-dusk",
    };
    looks::find(id).unwrap_or(&looks::LOOKS[0])
}

// ── The desktop ─────────────────────────────────────────────────────────

/// What the desktop holds, before each part has its place.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Desk {
    clock: Option<ClockFace>,
    music: bool,
    calendar: bool,
    monitor: bool,
    visualizer: LookVisualizer,
}

fn draw_desk(seed: u64, w: &Wishes, art: &Voice) -> Desk {
    let mut dice = Dice::new(seed, "desk");
    let amount = w.amount.unwrap_or_else(|| {
        let from: &[Amount] = match w.mood {
            Some(Mood::Calm | Mood::Focused) => &[Amount::Clock, Amount::Clock, Amount::Few],
            Some(Mood::Lively) => &[Amount::Few, Amount::Everything],
            _ => &[Amount::Clock, Amount::Few, Amount::Few, Amount::Everything],
        };
        dice.pick(from)
    });
    let strip = dice.pick(&[LookVisualizer::Wave, LookVisualizer::Mirrored, LookVisualizer::Framed]);
    let mut desk = Desk {
        clock: (amount != Amount::Nothing).then(|| draw_clock(seed, art)),
        music: false,
        calendar: false,
        monitor: false,
        visualizer: LookVisualizer::None,
    };
    match amount {
        Amount::Nothing | Amount::Clock => {}
        Amount::Few => match dice.pick(&[0, 1, 2, 3, 4]) {
            0 => (desk.music, desk.calendar) = (true, true),
            1 => desk.visualizer = strip,
            2 => (desk.monitor, desk.music) = (true, true),
            3 => (desk.calendar, desk.visualizer) = (true, strip),
            _ => desk.music = true,
        },
        Amount::Everything => {
            (desk.music, desk.calendar) = (true, true);
            // A monitor or a visualizer: both would crowd a small display.
            if dice.chance(0.5) {
                desk.monitor = true;
            } else {
                desk.visualizer = strip;
            }
        }
    }
    if w.your_widgets {
        return Desk { clock: None, music: false, calendar: false, monitor: false, visualizer: LookVisualizer::None };
    }
    let own = &w.own;
    desk.clock = own.clock.unwrap_or(desk.clock);
    desk.music = own.music.unwrap_or(desk.music);
    desk.calendar = own.calendar.unwrap_or(desk.calendar);
    desk.monitor = own.monitor.unwrap_or(desk.monitor);
    desk.visualizer = own.visualizer.unwrap_or(desk.visualizer);
    desk
}

/// One of the direction's own faces. (The Arabic face is a choice of your
/// own, never a surprise.)
fn draw_clock(seed: u64, art: &Voice) -> ClockFace {
    Dice::new(seed, "clock").pick(art.clocks)
}

/// Where a clock face looks right, best first.
fn clock_places(face: ClockFace) -> &'static [Anchor] {
    use Anchor::{Center, Left, Right, Top, TopLeft, TopRight};
    use ClockFace as F;
    match face {
        // A column between rules, and lines of text.
        F::Greeting => &[Left, Right, Center],
        F::Headline | F::Minimal | F::Pixel | F::Classic | F::DayBlock | F::DotMatrix | F::Hud => &[TopLeft, TopRight, Top, Center],
        F::Analog | F::Stack | F::SplitFlap | F::Nixie | F::Binary => &[TopRight, TopLeft, Center],
        _ => &[Center],
    }
}

/// A line of text low enough to sit above a system monitor's column.
fn is_low(face: ClockFace) -> bool {
    face == ClockFace::Headline
}

/// Taller than this (reference px), a clock in a corner leaves no room under it.
const TALL_CLOCK: f32 = 250.0;

/// Each part's place, so that none covers another.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Arranged {
    clock: Option<Anchor>,
    monitor: Option<Anchor>,
    calendar: Option<Anchor>,
    music: Option<Anchor>,
}

impl Arranged {
    fn fits(&self, desk: &Desk) -> bool {
        use Anchor::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
        let places = [self.clock, self.monitor, self.calendar, self.music];
        let held = |a: Anchor| places.contains(&Some(a));
        let twice = places.iter().enumerate().any(|(i, a)| a.is_some() && places[..i].contains(a));
        // The visualizers keep to the bottom: a strip along the whole edge,
        // the framed box in its corner.
        let bottom = match desk.visualizer {
            LookVisualizer::None => false,
            LookVisualizer::Framed => held(BottomLeft),
            LookVisualizer::Wave | LookVisualizer::Mirrored => held(BottomLeft) || held(BottomRight) || held(Bottom),
        };
        // A monitor's column reaches into the corners of its side; the
        // music card below it is the one part it makes room for.
        let column = self.monitor.is_some_and(|side| {
            let (top, low) = if side == Left { (TopLeft, BottomLeft) } else { (TopRight, BottomRight) };
            let over = self.calendar == Some(top) || (self.clock == Some(top) && !desk.clock.is_some_and(is_low));
            let under = self.calendar == Some(low) || (side == Left && desk.visualizer == LookVisualizer::Framed);
            over || under
        });
        // A calendar over a card of the same side.
        let stacked = self.music == Some(Right) && (self.calendar == Some(TopRight) || self.calendar == Some(BottomRight))
            || self.music == Some(Left) && self.calendar == Some(TopLeft);
        // A card in the middle of the top edge, beside a clock in a corner.
        let beside = self.music == Some(Top) && matches!(self.clock, Some(TopLeft | TopRight));
        // A tall clock in a corner reaches what is in the middle of its side.
        let tall = desk.clock.is_some_and(|f| clock_size(f).1 > TALL_CLOCK);
        let reaches = tall && matches!((self.clock, self.music), (Some(TopLeft), Some(Left)) | (Some(TopRight), Some(Right)));
        !(twice || bottom || column || stacked || beside || reaches)
    }
}

/// Each part's place; `centred`: the clock is framed in the middle.
fn arrange(desk: &Desk, centred: bool) -> Arranged {
    use Anchor::{BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
    fn options(on: bool, places: &[Anchor]) -> Vec<Option<Anchor>> {
        if on { places.iter().copied().map(Some).collect() } else { vec![None] }
    }
    let clocks = desk.clock.map_or(vec![None], |f| options(true, if centred { &[Anchor::Center] } else { clock_places(f) }));
    let monitors = options(desk.monitor, &[Left, Right]);
    let calendars = options(desk.calendar, &[TopRight, BottomRight, TopLeft]);
    let music = options(desk.music, &[BottomLeft, BottomRight, Left, Right, Top]);
    let mut first = None;
    for &calendar in &calendars {
        for &music in &music {
            for &monitor in &monitors {
                for &clock in &clocks {
                    let at = Arranged { clock, monitor, calendar, music };
                    if at.fits(desk) {
                        return at;
                    }
                    first.get_or_insert(at);
                }
            }
        }
    }
    // There is always a way (the tests go through every combination).
    first.unwrap_or_default()
}

// ── Shapes, motion, type ────────────────────────────────────────────────

fn draw_shapes(seed: u64, w: &Wishes, art: &Voice) -> (f32, ComponentPreset) {
    use ComponentPreset as P;
    let mut dice = Dice::new(seed, "shapes");
    let corners = w.corners.unwrap_or(art.corners);
    let (radius, from): (_, &[P]) = match corners {
        Corners::Sharp => ((0.2, 0.55), &[P::Minimal, P::BrutalistSoft, P::Hairline, P::Blocks]),
        Corners::Soft => ((0.8, 1.1), &[P::Classic, P::MaterialYou, P::Glass, P::SoftTouch, P::Minimal]),
        Corners::Round => ((1.25, 1.6), &[P::Expressive, P::Playful, P::MaterialYou, P::SoftTouch, P::Glass]),
    };
    // In steps of the setting's own slider.
    let radius = (dice.within(radius) * 20.0).round() / 20.0;
    let own = &w.own;
    (own.radius.map_or(radius, |r| r.clamp(0.0, RADIUS_MAX)), own.components.unwrap_or_else(|| dice.pick(if w.corners.is_none() { art.components } else { from })))
}

fn draw_motion(seed: u64, w: &Wishes, art: &Voice) -> Motion {
    use Motion as M;
    if let Some(own) = w.own.motion {
        return own;
    }
    let mut dice = Dice::new(seed, "motion");
    // Material's own spring, but where the mood asks for another.
    if art.material() && w.feel.is_none() && (art.art == Art::Tonal || dice.chance(0.7)) {
        return M::Expressive;
    }
    let feel = w.feel.unwrap_or_else(|| {
        let liked: &[Feel] = match w.mood {
            Some(Mood::Calm | Mood::Elegant) => &[Feel::Gentle],
            Some(Mood::Focused | Mood::Retro) => &[Feel::Quick],
            Some(Mood::Lively | Mood::Playful) => &[Feel::Bouncy],
            None => &[],
        };
        dice.pick_liked(&[Feel::Gentle, Feel::Quick, Feel::Bouncy], liked)
    });
    dice.pick(match feel {
        Feel::Gentle => &[M::Smooth, M::Subtle, M::Tide, M::Felucca][..],
        Feel::Quick => &[M::Snappy, M::Magnetic, M::Lighthouse],
        Feel::Bouncy => &[M::Bouncy, M::Raindrop, M::Mercury],
    })
}

/// The text's face and the headings'.
fn draw_fonts(seed: u64, w: &Wishes, art: &Voice) -> (&'static str, &'static str) {
    let (ui, display) = Dice::new(seed, "type").pick(art.fonts);
    // Left as shipped, they are Material's own.
    let (ui, display) = if art.material() && ui == display && ui == "Inter" { ("Inter", "Alexandria") } else { (ui, display) };
    match w.own.display_font {
        // Monospace text goes with monospace headings, and only there.
        Some(own) => (if own == "JetBrains Mono" { ui } else { "Inter" }, own),
        None => (ui, display),
    }
}

// ── The name ────────────────────────────────────────────────────────────

/// The second word: something you can picture.
const THINGS: [&str; 96] = [
    // By the water.
    "Harbor", "Lagoon", "Lighthouse", "Regatta", "Promenade", "Driftwood", "Seashell", "Current", "Tide", "Cove", "Reef", "Delta",
    "Ferry", "Anchor", "Sail", "Shoreline",
    // In the sky.
    "Horizon", "Aurora", "Comet", "Eclipse", "Meridian", "Equinox", "Solstice", "Daybreak", "Twilight", "Monsoon", "Drizzle",
    "Cloudburst", "Breeze", "Constellation", "Afterglow", "Moonrise",
    // Outdoors.
    "Orchard", "Meadow", "Canyon", "Summit", "Glacier", "Oasis", "Dune", "Grove", "Jasmine", "Lotus", "Cypress", "Bamboo",
    "Heron", "Kingfisher", "Swallow", "Gazelle",
    // In town.
    "Balcony", "Courtyard", "Terrace", "Veranda", "Rooftop", "Skylight", "Arcade", "Bazaar", "Teahouse", "Bookshop", "Carousel",
    "Tramline", "Lantern", "Archway", "Fountain", "Boulevard",
    // Made by hand.
    "Mosaic", "Porcelain", "Filigree", "Marquetry", "Tapestry", "Papyrus", "Almanac", "Atlas", "Compass", "Gramophone", "Kite",
    "Loom", "Kiln", "Origami", "Hourglass", "Postcard",
    // Heard and felt.
    "Nocturne", "Serenade", "Cadence", "Prelude", "Sonata", "Ballad", "Echo", "Whisper", "Reverie", "Daydream", "Mirage", "Ember",
    "Hearth", "Voyage", "Caravan", "Encore",
];
/// First words for a dark Look and for a light one that isn't named after
/// its color.
const DARK_TONES: [&str; 16] = [
    "Midnight", "Velvet", "Starlit", "Moonlit", "Hushed", "Smoky", "Inky", "Nightfall", "Shadowed", "Late", "Deep", "Lamplit", "Slumbering",
    "Hidden", "Silent", "Wandering",
];
const LIGHT_TONES: [&str; 16] = [
    "Sunlit", "Morning", "Airy", "Silken", "Linen", "Paper", "Breezy", "Early", "Gentle", "Quiet", "Drifting", "Dewy", "Sunday", "Clear",
    "Floating", "Feathered",
];
/// How often the first word is the color.
const COLOR_WORD_CHANCE: f32 = 0.6;

/// What a color is called, by its hue.
fn color_words(accent: Color, dark: bool) -> &'static [&'static str] {
    if accent.chroma() < GRAY_CHROMA {
        return if dark { &["Slate", "Charcoal", "Basalt", "Graphite", "Pewter"] } else { &["Chalk", "Pearl", "Limestone", "Ivory", "Silver"] };
    }
    match accent.hue().rem_euclid(HUE_MAX) {
        h if h < 12.0 => &["Rose", "Hibiscus", "Raspberry", "Blush"],
        h if h < 40.0 => &["Coral", "Brick", "Pomegranate", "Poppy", "Scarlet"],
        h if h < 64.0 => &["Copper", "Apricot", "Terracotta", "Cinnamon", "Tangerine"],
        h if h < 100.0 => &["Amber", "Honey", "Saffron", "Marigold", "Golden"],
        h if h < 128.0 => &["Olive", "Citron", "Pistachio", "Moss"],
        h if h < 160.0 => &["Fern", "Mint", "Emerald", "Basil", "Clover"],
        h if h < 195.0 => &["Jade", "Turquoise", "Seafoam", "Malachite"],
        h if h < 230.0 => &["Teal", "Lapis", "Azure", "Cerulean"],
        h if h < 270.0 => &["Cobalt", "Indigo", "Sapphire", "Denim"],
        h if h < 310.0 => &["Violet", "Iris", "Lavender", "Amethyst", "Lilac"],
        h if h < 340.0 => &["Orchid", "Mulberry", "Plum", "Heather"],
        _ => &["Fuchsia", "Peony", "Magenta", "Bougainvillea"],
    }
}

/// Two words for a Look whose accent is `accent`; another `roll`, another
/// name.
pub fn two_words(roll: u64, accent: Color, dark: bool) -> String {
    let mut dice = Dice::new(roll, "name");
    let first = if dice.chance(COLOR_WORD_CHANCE) {
        dice.pick(color_words(accent, dark))
    } else {
        dice.pick(if dark { &DARK_TONES } else { &LIGHT_TONES })
    };
    format!("{first} {}", dice.pick(&THINGS))
}

/// [`two_words`] that none of `taken` nor a built-in Look is called,
/// starting from `roll`.
pub fn free_two_words(roll: u64, accent: Color, dark: bool, taken: &[String]) -> String {
    let used = |name: &str| taken.iter().any(|t| t.trim().eq_ignore_ascii_case(name)) || looks::LOOKS.iter().any(|l| l.name.eq_ignore_ascii_case(name));
    (0..NAME_TRIES)
        .map(|n| two_words(if n == 0 { roll } else { variation(roll, n) }, accent, dark))
        .find(|name| !used(name))
        .unwrap_or_else(|| user_looks::free_name(&two_words(roll, accent, dark), taken))
}

/// How many names are tried before one gets a number.
const NAME_TRIES: u64 = 64;

// ── The Look ────────────────────────────────────────────────────────────

/// A Look made by [`make`], nowhere saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    /// The Look as a whole, for previews and for [`Made::look`].
    pub def: LookDef,
    /// The built-in Look it is written over.
    pub parent: &'static LookDef,
    /// The bar it got ([`Own::bar`] shows it as chosen).
    pub bar: Bar,
    /// The items on it. (`def.zones` is the parent's: a built-in Look's are
    /// fixed.)
    pub items: Zones,
    /// Its desktop widgets. (`def.widgets()` are the same parts before the
    /// art direction dressed them and drew its scene.)
    pub widgets: Vec<DesktopWidget>,
    /// The art direction it follows.
    pub art: Art,
    /// That direction in its design language.
    voice: Voice,
    /// What it leaves of yours.
    pub kept: Kept,
    /// The single elements it has besides its component designs.
    pub elements: Elements,
    /// The number it was made from.
    pub seed: u64,
    /// A suggested name.
    pub name: String,
}

/// The Look `seed` gives under `wishes` (see the module docs).
pub fn make(seed: u64, wishes: &Wishes) -> Made {
    let voice = Voice::draw(seed, wishes);
    let art = &voice;
    let placed = draw_bar(seed, wishes, art);
    let parent = parent_of(placed);
    let (color, variant) = draw_color(seed, wishes, art);
    let dark = wishes.dark.or(art.dark).unwrap_or_else(|| Dice::new(seed, "dark").chance(DARK_CHANCE));
    let desk = draw_desk(seed, wishes, art);
    let open = arrange(&desk, false);
    let scene = if wishes.your_widgets { None } else { art::draw_scene(seed, art, &desk, &open, placed, wishes) };
    let at = if scene.is_some_and(art::Scene::centred) { arrange(&desk, true) } else { open };
    let (radius_scale, components) = draw_shapes(seed, wishes, art);
    let (ui_font, display_font) = draw_fonts(seed, wishes, art);
    let bar = match placed.bar {
        _ if let Some(yours) = wishes.your_bar => yours.look,
        Bar::Style(_) => parent.bar,
        Bar::Plain(layout) => {
            let mut dice = Dice::new(seed, "glass");
            let side = placed.position.is_vertical();
            LookBar::Plain {
                layout: if side { BarLayout::MinimalEdge } else { layout },
                position: placed.position,
                screen_frame: side && dice.chance(0.6),
                opacity: if matches!(layout, BarLayout::FloatingPills | BarLayout::ContiguousIsland | BarLayout::Micro) {
                    (dice.within((0.86, 1.0)) * 100.0).round() / 100.0
                } else {
                    1.0
                },
                capsules: !side && layout == BarLayout::MinimalEdge && dice.chance(0.35),
                height: art.material().then_some(crate::language::MATERIAL_BAR_PX),
            }
        }
    };
    let zones = match placed.bar {
        Bar::Plain(_) if placed.position.is_vertical() => parent.zones,
        Bar::Plain(layout) => looks::plain_zones(layout),
        Bar::Style(_) => parent.zones,
    };
    let clock = desk.clock.zip(at.clock);
    let def = LookDef {
        id: "",
        name: "",
        blurb: "",
        seed: color,
        variant,
        dark,
        bar,
        zones,
        ui_font,
        display_font,
        radius_scale,
        now_playing: at.music,
        calendar: at.calendar,
        visualizer: desk.visualizer,
        clock,
        depth: clock == Some((ClockFace::Stacked, Anchor::Center)),
        monitor: at.monitor,
        decoration: None,
        components,
        motion: Some(draw_motion(seed, wishes, art)),
        ink: art::ink(art, seed),
        // Between the pills of a bottom bar there is room for a dock
        // (its items leave the middle to it).
        dock: if shares_edge(seed, placed) { LookDock::On { magnification: false } } else { parent.dock },
        inked_widgets: false,
        launcher: Some(Dice::new(seed, "launcher").pick(&crate::workflow::LAUNCHER_LOOKS).id),
        ..*parent
    };
    let accent = accent_of(&def);
    let widgets = if wishes.your_widgets { Vec::new() } else { art::desktop(&def, art, scene, seed, wishes) };
    Made { name: two_words(seed, accent, dark), seed, art: voice.art, voice, kept: wishes.kept(), elements: Elements::draw(seed, art, wishes), widgets, def, parent, bar: placed.bar, items: items::draw(seed ^ wishes.own.items, placed, wishes.mood, wishes.own.fill, shares_edge(seed, placed)) }
}

/// Whether the dock sits between the pills of a bottom bar.
fn shares_edge(seed: u64, placed: Placed) -> bool {
    placed.position == BarPosition::Bottom && placed.bar == Bar::Plain(BarLayout::FloatingPills) && Dice::new(seed, "dock").chance(0.6)
}

/// The color a Look shows: a scheme may turn it away from the one it starts
/// from.
fn accent_of(def: &LookDef) -> Color {
    mandara_theme::material::palette_from_seed(def.seed_color(), def.variant, def.dark).primary
}

impl Made {
    /// What it is drawn for.
    pub fn language(&self) -> DesignLanguage {
        self.voice.language
    }

    /// What the desktop is made of with it on, where your own component
    /// designs stay (`keep_components`) or not.
    pub fn worn(&self, keep_components: bool) -> DesignLanguage {
        if self.voice.worn(keep_components) { self.voice.language } else { DesignLanguage::default() }
    }

    fn shares_edge(&self) -> bool {
        matches!(self.def.bar, LookBar::Plain { layout: BarLayout::FloatingPills, position: BarPosition::Bottom, .. }) && self.def.dock == LookDock::On { magnification: false }
    }

    /// Another name for it that nothing in `taken` has.
    pub fn another_name(&self, roll: u64, taken: &[String]) -> String {
        free_two_words(roll, accent_of(&self.def), self.def.dark, taken)
    }

    /// This Look as one of yours called `name` (its id is [`TRIAL_ID`] until
    /// it is saved). `keep_components`: you keep your own component designs
    /// whatever Look is on, so it brings none.
    pub fn look(&self, name: &str, keep_components: bool, created: &str) -> UserLook {
        // Over the default setup, read from left to right: nothing of yours
        // goes into it.
        let mut plain = ShellConfig::default();
        plain.general.locale = crate::schema::Locale::English;
        plain.looks.keep_components = keep_components;
        let mut applied = self.def.apply(&plain, LookOptions::default());
        crate::bar_items::replace_bar(&mut applied, &self.items);
        art::finish(&mut applied, &self.def, &self.voice, self.seed);
        self.elements.dress(&mut applied);
        applied.dock.share_bar_edge = self.shares_edge() && applied.dock_inline_blocker(None).is_none();
        applied.looks.widgets = looks::merge_widgets(&mut applied, self.widgets.clone());
        // It says what the whole desktop looks like, also where that is the
        // default: nothing of the Look before it shines through.
        applied.looks.whole_desktop = true;
        applied.looks.kept = self.kept;
        let mut look = UserLook::child(self.parent, user_looks::delta_with_held(self.parent, &applied, None), &[], created);
        look.name = user_looks::clean_name(name).unwrap_or_else(|| self.name.clone());
        look.id = TRIAL_ID.into();
        look
    }
}

// ── Trying one on ───────────────────────────────────────────────────────

/// A made Look you are trying on: what is needed to save it, and to go back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trial {
    /// The built-in Look it is written over.
    pub parent: String,
    /// What it is called so far.
    pub name: String,
    /// The Look you had on before (empty: your own setup).
    pub back: String,
    /// The displays each of its widgets was on (a Look says nothing about
    /// them), when one wasn't on all.
    pub displays: Vec<Vec<String>>,
    /// The desktop as it was with that Look on, whatever happens to the
    /// Look's own file meanwhile, and where its colours came from.
    pub setup: Option<UserLook>,
    pub colors: Option<ThemeSource>,
    /// Where that Look left your bars or widgets alone: those.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub under: Option<Under>,
    /// What you changed meanwhile on what a Look on trial left alone.
    #[serde(skip_serializing_if = "Changed::nothing")]
    pub changed: Changed,
}

/// What [`put_back`] needs of `cfg`, for the Look `look` tried on over it.
fn trial_over(cfg: &ShellConfig, look: &UserLook) -> Trial {
    let back = cfg.looks.active.clone();
    let mut trial = Trial { parent: look.parent.clone(), name: look.name.clone(), back, displays: Vec::new(), setup: None, colors: None, under: None, changed: Changed::default() };
    if !trial.back.is_empty() {
        let own = user_looks::find(&trial.back);
        let parent = looks::find(&trial.back).or_else(|| own.as_ref()?.parent()).unwrap_or(&looks::LOOKS[0]);
        let mut setup = user_looks::whole_setup(parent, cfg, &[], "");
        setup.id.clone_from(&trial.back);
        trial.setup = Some(setup);
        trial.under = cfg.looks.kept.any().then(|| Under::of(cfg));
        trial.colors = Some(cfg.theme.source.clone());
        trial.displays = user_looks::portable_widgets(&mut cfg.clone()).map(|w| std::mem::take(&mut w.place.displays)).collect();
        if trial.displays.iter().all(Vec::is_empty) {
            trial.displays.clear();
        }
    }
    trial
}

/// `cfg` with `look` tried on. Nothing is saved; [`put_back`] undoes it.
pub fn try_on(look: &UserLook, cfg: &ShellConfig) -> Result<ShellConfig> {
    // What it leaves alone is yours, not that of the one you tried before it.
    // (What that one left alone too is yours as it is now.)
    let on = cfg.looks.kept;
    let both = Kept { bars: look.kept.bars && on.bars, widgets: look.kept.widgets && on.widgets };
    let yours = (look.kept != both && trying(cfg).is_some())
        .then(|| {
            let mut yours = put_back(cfg)?;
            both.stay(&mut yours, cfg);
            anyhow::Ok(yours)
        })
        .transpose()?;
    let mut next = look.apply(yours.as_ref().unwrap_or(cfg), LookOptions::default())?;
    next.looks.active = TRIAL_ID.into();
    next.looks.trial = Some(match &cfg.looks.trial {
        // Another one after the last: you still go back to what you had.
        Some(trial) => {
            let mut trial = Trial { parent: look.parent.clone(), name: look.name.clone(), ..trial.clone() };
            if cfg.looks.active == TRIAL_ID {
                trial.changed.note(cfg, on, look.kept);
            }
            trial
        }
        None => trial_over(cfg, look),
    });
    Ok(next)
}

/// Whether a made Look is being tried on.
pub fn trying(cfg: &ShellConfig) -> Option<&Trial> {
    cfg.looks.trial.as_ref().filter(|_| cfg.looks.active == TRIAL_ID)
}

/// `cfg` as it was before the Look you are trying on: the Look you had, or
/// your own setup.
pub fn put_back(cfg: &ShellConfig) -> Result<ShellConfig> {
    let trial = trying(cfg).context("no look is being tried on")?;
    if let Some(setup) = &trial.setup {
        let mut from = cfg.clone();
        if let Some(under) = &trial.under {
            under.put_back(setup.kept, &mut from);
        }
        let mut next = setup.apply(&from, LookOptions::default())?;
        if let Some(under) = &trial.under {
            under.recorded(&mut next.looks);
        }
        match (&mut next.theme.source, &trial.colors) {
            // Your own pick of the wallpaper's colours, not the Look's.
            (ThemeSource::Wallpaper { variant, seed, .. }, Some(ThemeSource::Wallpaper { variant: was_variant, seed: was_seed, .. })) => (*variant, *seed) = (*was_variant, *was_seed),
            (_, None | Some(ThemeSource::Wallpaper { .. })) => {}
            (now, Some(was)) => now.clone_from(was),
        }
        for (w, displays) in user_looks::portable_widgets(&mut next).zip(&trial.displays) {
            w.place.displays.clone_from(displays);
        }
        // (Seen from the Look as it was: what you changed since is a change
        // to it.)
        next.looks.print = user_looks::owned_print(&next);
        // What it left alone is as you have it now.
        let left = cfg.looks.kept;
        left.stay(&mut next, cfg);
        if left.widgets {
            (next.looks.widgets, next.looks.mirrored) = (cfg.looks.widgets.clone(), cfg.looks.mirrored);
        }
        trial.changed.put(&mut next);
        // Deleted meanwhile: the desktop stays, as when a Look that is on is
        // deleted.
        if looks::find(&trial.back).is_none() && user_looks::find(&trial.back).is_none() {
            looks::aside::no_look(&mut next);
        }
        return Ok(next);
    }
    let before = crate::profiles::find(looks::BEFORE_PROFILE).context("your setup from before isn't saved")?;
    let mut mine = looks::restore(cfg, &before)?;
    trial.changed.put(&mut mine);
    Ok(mine)
}

#[cfg(test)]
mod tests;
