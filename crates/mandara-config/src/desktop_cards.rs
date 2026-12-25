//! Interactive desktop cards and the GPU audio visualizers on small
//! surfaces, as [`crate::desktop_widgets`] items of kind `card`:
//!
//! ```toml
//! [[desktop.widgets.items]]
//! id = "card-1"
//! kind = "card"
//! card = "now-playing"
//! [desktop.widgets.items.options]
//! width = 360
//! lyric_lines = 3
//! [desktop.widgets.items.place]
//! anchor = "bottom-left"
//! x = 0.03
//! y = -0.05
//! ```
//!
//! Every piece is **off by default** (no item, nothing at all) and costs
//! nothing while off: each one owns its own small layer surface on the
//! Bottom layer, sized to the piece (never the whole output), created only
//! while it is visible and destroyed when it hides. Placement is the shared
//! [`Placement`] (anchor, offset as fractions of the display, displays,
//! scale, opacity); the full-width strips (wave, mirrored bars) use only the
//! anchor's top / bottom edge.
//!
//! `[visualizers]` holds the pacing every GPU visualizer shares.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::desktop_widgets::{Anchor, CardWidget, DesktopWidget, Placement, WidgetKind};
use crate::surfaces::Span;

/// Card ids (`card = "…"`).
pub const NOW_PLAYING: &str = "now-playing";
pub const CALENDAR: &str = "calendar";
pub const WAVE: &str = "wave";
pub const FRAMED_BARS: &str = "framed-bars";
pub const MIRRORED_BARS: &str = "mirrored-bars";
/// The games, playable on the desktop (their plugins' ids too).
pub const SUDOKU: &str = "sudoku";
pub const TILES: &str = "2048";
pub const PICTURE_PUZZLE: &str = "picture-puzzle";
pub const NUMBER_SLIDE: &str = "number-slide";
pub const MINESWEEPER: &str = "minesweeper";
pub const GAMES: [&str; 5] = [SUDOKU, TILES, PICTURE_PUZZLE, NUMBER_SLIDE, MINESWEEPER];
/// Every card the shell's card host draws.
pub const ALL: [&str; 10] = [NOW_PLAYING, CALENDAR, WAVE, FRAMED_BARS, MIRRORED_BARS, SUDOKU, TILES, PICTURE_PUZZLE, NUMBER_SLIDE, MINESWEEPER];

/// Bounds of every numeric option (logical px unless noted).
pub mod ranges {
    use super::Span;

    pub const NOW_PLAYING_WIDTH: Span = Span::new(280.0, 520.0, 4.0);
    pub const CALENDAR_WIDTH: Span = Span::new(240.0, 420.0, 4.0);
    /// Lyric lines under the title (0 hides the lyrics).
    pub const LYRIC_LINES: Span = Span::new(0.0, 4.0, 1.0);
    /// Seconds a stopped / closed player's card lingers before it fades out.
    pub const CARD_GRACE_S: Span = Span::new(0.0, 60.0, 1.0);
    /// Height of the glowing wave.
    pub const WAVE_HEIGHT: Span = Span::new(40.0, 320.0, 4.0);
    /// Height of the mirrored strip.
    pub const STRIP_HEIGHT: Span = Span::new(24.0, 200.0, 2.0);
    /// The framed bar box.
    pub const BOX_WIDTH: Span = Span::new(160.0, 720.0, 4.0);
    pub const BOX_HEIGHT: Span = Span::new(60.0, 360.0, 4.0);
    pub const BARS: Span = Span::new(8.0, 96.0, 1.0);
    /// Frames per second while audio plays.
    pub const FPS: Span = Span::new(15.0, 60.0, 1.0);
    /// Seconds of silence after which a visualizer stops sampling and drawing.
    pub const SILENCE_S: Span = Span::new(1.0, 60.0, 1.0);
    /// Opacity of a visualizer's fill (0–1).
    pub const OPACITY: Span = Span::new(0.1, 1.0, 0.05);
    /// A plugin's desktop widget.
    pub const PLUGIN_CARD_WIDTH: Span = Span::new(120.0, 720.0, 4.0);
    pub const PLUGIN_CARD_HEIGHT: Span = Span::new(60.0, 640.0, 4.0);
    /// A game's width (its height follows).
    pub const GAME_WIDTH: Span = Span::new(260.0, 640.0, 4.0);
}

/// Shipped defaults.
pub mod defaults {
    pub const NOW_PLAYING_WIDTH_PX: f32 = 360.0;
    pub const CALENDAR_WIDTH_PX: f32 = 300.0;
    pub const LYRIC_LINES: u32 = 3;
    pub const CARD_GRACE_S: u32 = 8;
    pub const WAVE_HEIGHT_PX: f32 = 140.0;
    pub const STRIP_HEIGHT_PX: f32 = 56.0;
    pub const BOX_WIDTH_PX: f32 = 360.0;
    pub const BOX_HEIGHT_PX: f32 = 150.0;
    pub const BOX_BARS: u32 = 24;
    pub const STRIP_BARS: u32 = 64;
    pub const FPS: u32 = 30;
    pub const SILENCE_S: u32 = 5;
    pub const OPACITY: f32 = 0.85;
    /// Offset of a new card from its anchored corner (fraction of the
    /// display's width / height).
    pub const CARD_OFFSET: (f32, f32) = (0.03, 0.05);
    /// A plugin's desktop widget until the plugin or the user sizes it.
    pub const PLUGIN_CARD_WIDTH_PX: f32 = 320.0;
    pub const PLUGIN_CARD_HEIGHT_PX: f32 = 180.0;
    pub const SUDOKU_WIDTH_PX: f32 = 360.0;
    pub const TILES_WIDTH_PX: f32 = 320.0;
    pub const PICTURE_PUZZLE_WIDTH_PX: f32 = 480.0;
    pub const NUMBER_SLIDE_WIDTH_PX: f32 = 340.0;
    pub const MINESWEEPER_WIDTH_PX: f32 = 360.0;
}

fn count(v: u32, span: Span, fallback: u32) -> u32 {
    span.clamp(v as f32, fallback as f32).round() as u32
}

/// `card = "now-playing"`: album art, title / artist, a wavy progress line,
/// transport buttons and optional lyric lines. Shown only while a player is
/// active; fades out `grace_s` after it stops.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NowPlayingOptions {
    pub width: f32,
    /// Lyric lines under the title, current line highlighted (0 = none).
    pub lyric_lines: u32,
    /// A gently waving progress line (off: a straight one).
    pub squiggle: bool,
    /// Seconds a stopped player's card stays before fading out.
    pub grace_s: u32,
}

impl Default for NowPlayingOptions {
    fn default() -> Self {
        Self { width: defaults::NOW_PLAYING_WIDTH_PX, lyric_lines: defaults::LYRIC_LINES, squiggle: true, grace_s: defaults::CARD_GRACE_S }
    }
}

impl NowPlayingOptions {
    pub fn width(&self) -> f32 {
        ranges::NOW_PLAYING_WIDTH.clamp(self.width, defaults::NOW_PLAYING_WIDTH_PX)
    }
    pub fn lyric_lines(&self) -> u32 {
        count(self.lyric_lines, ranges::LYRIC_LINES, defaults::LYRIC_LINES)
    }
    pub fn grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(count(self.grace_s, ranges::CARD_GRACE_S, defaults::CARD_GRACE_S) as u64)
    }
}

/// `card = "calendar"`: a month grid with today highlighted, month
/// navigation and an optional next-event line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarOptions {
    pub width: f32,
    /// The next calendar event under the grid (`[calendar]` sources).
    pub agenda: bool,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        Self { width: defaults::CALENDAR_WIDTH_PX, agenda: true }
    }
}

impl CalendarOptions {
    pub fn width(&self) -> f32 {
        ranges::CALENDAR_WIDTH.clamp(self.width, defaults::CALENDAR_WIDTH_PX)
    }
}

/// How a game is drawn on the desktop.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GameStyle {
    /// Frosted glass, like the other cards.
    #[default]
    Glass,
    /// An opaque card in the theme's surface colour.
    Solid,
    /// No card: the board and its controls float on the wallpaper.
    Minimal,
}

impl GameStyle {
    pub const ALL: [GameStyle; 3] = [Self::Glass, Self::Solid, Self::Minimal];
}

/// `card = "sudoku"` / `card = "2048"`: the game, played right on the
/// desktop. Width (the height follows the game's layout) and look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameCardOptions {
    /// 0 (or missing): the game's own default width.
    pub width: f32,
    pub style: GameStyle,
}

impl Default for GameCardOptions {
    fn default() -> Self {
        Self { width: 0.0, style: GameStyle::Glass }
    }
}

impl GameCardOptions {
    /// The width of `card`'s board card.
    pub fn width(&self, card: &str) -> f32 {
        let default = match card {
            TILES => defaults::TILES_WIDTH_PX,
            PICTURE_PUZZLE => defaults::PICTURE_PUZZLE_WIDTH_PX,
            NUMBER_SLIDE => defaults::NUMBER_SLIDE_WIDTH_PX,
            MINESWEEPER => defaults::MINESWEEPER_WIDTH_PX,
            _ => defaults::SUDOKU_WIDTH_PX,
        };
        if self.width <= 0.0 { default } else { ranges::GAME_WIDTH.clamp(self.width, default) }
    }
}

/// `card = "wave"`: a filled, smoothed spectrum curve along the screen
/// edge of the placement's anchor, accent gradient with a soft glow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveOptions {
    pub height: f32,
    /// Soft glow above the curve.
    pub glow: bool,
    pub opacity: f32,
}

impl Default for WaveOptions {
    fn default() -> Self {
        Self { height: defaults::WAVE_HEIGHT_PX, glow: true, opacity: defaults::OPACITY }
    }
}

impl WaveOptions {
    pub fn height(&self) -> f32 {
        ranges::WAVE_HEIGHT.clamp(self.height, defaults::WAVE_HEIGHT_PX)
    }
    pub fn opacity(&self) -> f32 {
        ranges::OPACITY.clamp(self.opacity, defaults::OPACITY)
    }
}

/// `card = "framed-bars"`: a bordered box of bars, like a hardware
/// spectrum display.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramedBarsOptions {
    pub width: f32,
    pub height: f32,
    pub bars: u32,
    pub opacity: f32,
}

impl Default for FramedBarsOptions {
    fn default() -> Self {
        Self { width: defaults::BOX_WIDTH_PX, height: defaults::BOX_HEIGHT_PX, bars: defaults::BOX_BARS, opacity: defaults::OPACITY }
    }
}

impl FramedBarsOptions {
    pub fn size(&self) -> (f32, f32) {
        (ranges::BOX_WIDTH.clamp(self.width, defaults::BOX_WIDTH_PX), ranges::BOX_HEIGHT.clamp(self.height, defaults::BOX_HEIGHT_PX))
    }
    pub fn bars(&self) -> u32 {
        count(self.bars, ranges::BARS, defaults::BOX_BARS)
    }
    pub fn opacity(&self) -> f32 {
        ranges::OPACITY.clamp(self.opacity, defaults::OPACITY)
    }
}

/// `card = "mirrored-bars"`: a full-width strip of bars mirrored around
/// its middle line, along the anchor's screen edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MirroredBarsOptions {
    pub height: f32,
    pub bars: u32,
    pub opacity: f32,
}

impl Default for MirroredBarsOptions {
    fn default() -> Self {
        Self { height: defaults::STRIP_HEIGHT_PX, bars: defaults::STRIP_BARS, opacity: defaults::OPACITY }
    }
}

impl MirroredBarsOptions {
    pub fn height(&self) -> f32 {
        ranges::STRIP_HEIGHT.clamp(self.height, defaults::STRIP_HEIGHT_PX)
    }
    pub fn bars(&self) -> u32 {
        count(self.bars, ranges::BARS, defaults::STRIP_BARS)
    }
    pub fn opacity(&self) -> f32 {
        ranges::OPACITY.clamp(self.opacity, defaults::OPACITY)
    }
}

/// `[visualizers]`: the pacing every GPU visualizer card shares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualizersConfig {
    /// Frames per second while audio plays (15–60).
    pub fps: u32,
    /// Seconds of silence before sampling and drawing stop.
    pub silence_s: u32,
}

impl Default for VisualizersConfig {
    fn default() -> Self {
        Self { fps: defaults::FPS, silence_s: defaults::SILENCE_S }
    }
}

impl VisualizersConfig {
    /// Time between frames while playing.
    pub fn frame_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f32(1.0 / count(self.fps, ranges::FPS, defaults::FPS) as f32)
    }

    pub fn silence(&self) -> std::time::Duration {
        std::time::Duration::from_secs(count(self.silence_s, ranges::SILENCE_S, defaults::SILENCE_S) as u64)
    }
}

/// The typed options of a card (defaults for missing / invalid keys).
pub fn options<T: DeserializeOwned + Default>(card: &CardWidget) -> T {
    let table: toml::Table = card.options.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    toml::Value::Table(table).try_into().unwrap_or_default()
}

/// Stores typed `opts` as a card's options.
pub fn set_options<T: Serialize>(card: &mut CardWidget, opts: &T) {
    if let Ok(toml::Value::Table(t)) = toml::Value::try_from(opts) {
        card.options = t.into_iter().collect();
    }
}

/// The card part of a widget, when it is one.
pub fn as_card(w: &DesktopWidget) -> Option<&CardWidget> {
    match &w.kind {
        WidgetKind::Card(c) => Some(c),
        _ => None,
    }
}

/// A new card widget (enabled) of `card` at `anchor`, offset inwards.
pub fn new_card(card: &str, anchor: Anchor) -> DesktopWidget {
    let (fx, fy) = anchor.fraction();
    let inward = |f: f32, d: f32| if f < 0.25 { d } else if f > 0.75 { -d } else { 0.0 };
    let (dx, dy) = defaults::CARD_OFFSET;
    let mut c = CardWidget { card: card.to_string(), ..Default::default() };
    match card {
        NOW_PLAYING => set_options(&mut c, &NowPlayingOptions::default()),
        CALENDAR => set_options(&mut c, &CalendarOptions::default()),
        WAVE => set_options(&mut c, &WaveOptions::default()),
        FRAMED_BARS => set_options(&mut c, &FramedBarsOptions::default()),
        MIRRORED_BARS => set_options(&mut c, &MirroredBarsOptions::default()),
        game if GAMES.contains(&game) => set_options(&mut c, &GameCardOptions::default()),
        _ => {}
    }
    let strip = matches!(card, WAVE | MIRRORED_BARS);
    DesktopWidget {
        id: String::new(),
        enabled: true,
        place: Placement { anchor, x: if strip { 0.0 } else { inward(fx, dx) }, y: if strip { 0.0 } else { inward(fy, dy) }, ..Placement::default() },
        kind: WidgetKind::Card(c),
    }
}

/// Whether a strip anchored at `anchor` runs along the top edge (else the
/// bottom one).
pub fn strip_on_top(anchor: Anchor) -> bool {
    anchor.fraction().1 < 0.25
}

/// Top-left of a `size` card (logical px) on an `output`, kept fully on
/// screen; `rtl` mirrors the placement left ↔ right.
pub fn card_origin(place: &Placement, output: (f32, f32), size: (f32, f32), rtl: bool) -> (f32, f32) {
    let mut p = place.clone();
    if rtl {
        let i = Anchor::ALL.iter().position(|a| *a == p.anchor).unwrap_or(4);
        p.anchor = Anchor::ALL[(i / 3) * 3 + (2 - i % 3)];
        p.x = -p.x;
    }
    let (x, y) = p.origin(output, size);
    (x.clamp(0.0, (output.0 - size.0).max(0.0)), y.clamp(0.0, (output.1 - size.1).max(0.0)))
}

/// Enabled card widgets of the shell's card host, in list order: the
/// built-in cards and plugins' widgets ([`plugin_card`]).
pub fn enabled_cards(widgets: &crate::desktop_widgets::DesktopWidgetsConfig) -> impl Iterator<Item = (&DesktopWidget, &CardWidget)> {
    widgets.items.iter().filter(|w| w.enabled).filter_map(|w| as_card(w).filter(|c| ALL.contains(&c.card.as_str()) || parse_plugin_card(&c.card).is_some()).map(|c| (w, c)))
}

/// Cards a third-party plugin provides are named `plugin:<plugin id>/<widget id>`.
pub const PLUGIN_CARD_PREFIX: &str = "plugin:";

/// The card name of plugin `plugin`'s desktop widget `widget`.
pub fn plugin_card(plugin: &str, widget: &str) -> String {
    format!("{PLUGIN_CARD_PREFIX}{plugin}/{widget}")
}

/// `(plugin id, widget id)` of a plugin's card.
pub fn parse_plugin_card(card: &str) -> Option<(&str, &str)> {
    card.strip_prefix(PLUGIN_CARD_PREFIX)?.split_once('/').filter(|(p, w)| !p.is_empty() && !w.is_empty())
}

/// The plugin that provides `card`: a first-party one for the built-in
/// cards, the third-party plugin named in a plugin card.
pub fn card_plugin(card: &str) -> &str {
    use crate::desktop_widgets::plugin_ids;
    match card {
        NOW_PLAYING => plugin_ids::NOW_PLAYING,
        CALENDAR => plugin_ids::CALENDAR,
        WAVE | FRAMED_BARS | MIRRORED_BARS => plugin_ids::VISUALIZERS,
        // Each game is its own plugin.
        game if GAMES.contains(&game) => card,
        other => parse_plugin_card(other).map_or("", |(p, _)| p),
    }
}

/// A plugin card's options: its size (logical px at scale 1) and the text
/// choices the plugin is told about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginCardOptions {
    pub width: f32,
    pub height: f32,
    pub numerals: crate::desktop_widgets::Numerals,
    /// Left out while the language decides: an older version knows no
    /// `auto` here and would drop all of the card's options.
    #[serde(skip_serializing_if = "crate::desktop_widgets::Calendar::is_auto")]
    pub calendar: crate::desktop_widgets::Calendar,
    /// A language code; empty = the interface language.
    pub language: String,
}

impl PluginCardOptions {
    /// Its digits, calendar and language, as other widgets hold them.
    pub fn text(&self) -> crate::desktop_widgets::TextOptions {
        crate::desktop_widgets::TextOptions { numerals: self.numerals, calendar: self.calendar, language: self.language.clone(), ..Default::default() }
    }
}

impl Default for PluginCardOptions {
    fn default() -> Self {
        Self { width: defaults::PLUGIN_CARD_WIDTH_PX, height: defaults::PLUGIN_CARD_HEIGHT_PX, numerals: Default::default(), calendar: Default::default(), language: String::new() }
    }
}

impl PluginCardOptions {
    pub fn size(&self) -> (f32, f32) {
        (ranges::PLUGIN_CARD_WIDTH.clamp(self.width, defaults::PLUGIN_CARD_WIDTH_PX), ranges::PLUGIN_CARD_HEIGHT.clamp(self.height, defaults::PLUGIN_CARD_HEIGHT_PX))
    }
}

/// Turns the first `card` widget on (adding one at `anchor` if there is
/// none) or every `card` widget off.
pub fn set_card(widgets: &mut crate::desktop_widgets::DesktopWidgetsConfig, card: &str, on: Option<Anchor>) {
    let mut found = false;
    for w in widgets.items.iter_mut() {
        if as_card(w).is_some_and(|c| c.card == card) {
            w.enabled = on.is_some() && !found;
            if let Some(a) = on.filter(|_| !found) {
                w.place.anchor = a;
            }
            found = true;
        }
    }
    if let (false, Some(a)) = (found, on) {
        widgets.add(new_card(card, a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_widgets::DesktopWidgetsConfig;

    #[test]
    fn nothing_by_default() {
        assert_eq!(enabled_cards(&DesktopWidgetsConfig::default()).count(), 0);
    }

    #[test]
    fn options_round_trip_and_clamp() {
        let mut w = new_card(NOW_PLAYING, Anchor::BottomLeft);
        let WidgetKind::Card(c) = &mut w.kind else { unreachable!() };
        let mut o: NowPlayingOptions = options(c);
        assert_eq!(o, NowPlayingOptions::default());
        o.width = 9999.0;
        o.lyric_lines = 40;
        set_options(c, &o);
        let back: NowPlayingOptions = options(c);
        assert_eq!(back.width(), ranges::NOW_PLAYING_WIDTH.max);
        assert_eq!(back.lyric_lines(), 4);
        // Junk options fall back to the defaults.
        c.options.insert("width".into(), toml::Value::String("wide".into()));
        assert_eq!(options::<NowPlayingOptions>(c), NowPlayingOptions::default());
    }

    #[test]
    fn an_older_version_reads_the_options_of_a_plugin_card() {
        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(default)]
        struct Older {
            width: f32,
            numerals: OlderNumerals,
            calendar: OlderCalendar,
        }
        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        enum OlderNumerals {
            #[default]
            Auto,
            Western,
            EasternArabic,
        }
        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        enum OlderCalendar {
            #[default]
            Gregorian,
            Hijri,
            Both,
            None,
        }
        use crate::desktop_widgets::{Calendar, Numerals};
        let mut card = CardWidget::default();
        let calendars = [OlderCalendar::Gregorian, OlderCalendar::Gregorian, OlderCalendar::Hijri, OlderCalendar::Both, OlderCalendar::None];
        for (calendar, older) in Calendar::ALL.into_iter().zip(calendars) {
            // The last choice isn't left behind when the next is Automatic.
            for calendar in [Calendar::Both, calendar] {
                set_options(&mut card, &PluginCardOptions { width: 321.0, calendar, ..Default::default() });
            }
            assert_eq!(options::<Older>(&card), Older { width: 321.0, numerals: OlderNumerals::Auto, calendar: older });
            assert_eq!(options::<PluginCardOptions>(&card).calendar, calendar);
        }
        for (numerals, older) in Numerals::ALL.into_iter().zip([OlderNumerals::Auto, OlderNumerals::Western, OlderNumerals::EasternArabic]) {
            set_options(&mut card, &PluginCardOptions { width: 321.0, numerals, ..Default::default() });
            assert_eq!(options::<Older>(&card), Older { width: 321.0, numerals: older, calendar: OlderCalendar::Gregorian });
        }
    }

    #[test]
    fn placement_anchors_mirrors_and_stays_on_screen() {
        let p = Placement { anchor: Anchor::BottomRight, x: -0.02, y: -0.05, ..Placement::default() };
        let (x, y) = card_origin(&p, (2000.0, 1000.0), (300.0, 200.0), false);
        assert!((x - 1660.0).abs() < 0.01 && (y - 750.0).abs() < 0.01, "{x} {y}");
        // Right-to-left: the bottom-right card moves to the bottom left.
        let (x, _) = card_origin(&p, (2000.0, 1000.0), (300.0, 200.0), true);
        assert!((x - 40.0).abs() < 0.01, "{x}");
        let off = Placement { anchor: Anchor::TopLeft, x: 0.9, y: 0.9, ..Placement::default() };
        assert_eq!(card_origin(&off, (800.0, 600.0), (300.0, 200.0), false), (500.0, 400.0));
    }

    #[test]
    fn set_card_adds_once_and_toggles() {
        let mut w = DesktopWidgetsConfig::default();
        set_card(&mut w, CALENDAR, Some(Anchor::TopRight));
        set_card(&mut w, CALENDAR, Some(Anchor::TopLeft));
        assert_eq!(w.items.len(), 1);
        assert_eq!(w.items[0].place.anchor, Anchor::TopLeft);
        assert_eq!(enabled_cards(&w).count(), 1);
        set_card(&mut w, CALENDAR, None);
        assert_eq!(enabled_cards(&w).count(), 0);
        assert!(strip_on_top(Anchor::Top) && !strip_on_top(Anchor::Bottom));
    }

    #[test]
    fn game_cards_belong_to_their_plugins_and_clamp_their_width() {
        assert_eq!(card_plugin(SUDOKU), "sudoku");
        assert_eq!(card_plugin(TILES), "2048");
        let w = new_card(SUDOKU, Anchor::Center);
        let WidgetKind::Card(c) = &w.kind else { unreachable!() };
        let o: GameCardOptions = options(c);
        assert_eq!(o.width(SUDOKU), defaults::SUDOKU_WIDTH_PX);
        assert_eq!(o.width(TILES), defaults::TILES_WIDTH_PX);
        for game in GAMES {
            assert_eq!(card_plugin(game), game, "a game's card id is its plugin's");
            assert!(ALL.contains(&game) && ranges::GAME_WIDTH.clamp(o.width(game), 0.0) == o.width(game), "{game}");
        }
        assert_eq!(GameCardOptions { width: 5000.0, style: GameStyle::Solid }.width(TILES), ranges::GAME_WIDTH.max);
        let mut cfg = DesktopWidgetsConfig::default();
        cfg.add(w);
        assert_eq!(enabled_cards(&cfg).count(), 1);
    }

    #[test]
    fn pacing_is_clamped() {
        let mut v = VisualizersConfig { fps: 500, ..Default::default() };
        assert!((v.frame_interval().as_secs_f32() - 1.0 / 60.0).abs() < 1e-4);
        v.fps = 1;
        assert!((v.frame_interval().as_secs_f32() - 1.0 / 15.0).abs() < 1e-4);
    }
}
