//! Which display the desktop widgets' preview shows, and where its boxes
//! stand on it: the display's own shape, the room its bars leave, and the
//! same geometry as the desktop ([`mandara_config::desktop_widgets::Placement`],
//! [`mandara_ui::cards`]), so a box dropped here lands there.

use gpui::App;
use mandara_config::ShellConfig;
use mandara_config::desktop_widgets::{Anchor, CardWidget, DesktopWidget, Insets, Placement};
use mandara_core::OutputGeometry;
use mandara_ui::bar::gaps::Live;
use mandara_ui::desktop_edit::geom::{self, Area, Box4};

/// The display assumed while none can be measured.
const USUAL: (f32, f32) = (1920.0, 1080.0);

/// The display a preview shows, in its logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Screen {
    /// Its connector's name (empty: none could be measured).
    pub name: String,
    pub size: (f32, f32),
    /// What widgets on the wallpaper keep clear of.
    safe: Insets,
    /// Where cards may stand.
    area: Box4,
    /// The other displays' names.
    others: Vec<String>,
}

impl Screen {
    /// The display to show a widget on that is kept to `wanted` (empty: on
    /// every one): the one shown `now` if it is there, else its main one,
    /// else its first.
    pub fn of(cfg: &ShellConfig, wanted: &[String], now: Option<&str>, cx: &App) -> Self {
        let mut all = mandara_ui::outputs::geometries(cx);
        all.retain(OutputGeometry::has_size);
        let Some(at) = pick(&all, wanted, now, cfg.displays.primary.as_deref()) else {
            return Self { name: String::new(), size: USUAL, safe: Insets::default(), area: [0.0, 0.0, USUAL.0, USUAL.1], others: Vec::new() };
        };
        let shown = all.swap_remove(at);
        let size = (shown.width as f32, shown.height as f32);
        let live = Live::on(cfg, &shown.name, cx);
        let area = mandara_ui::cards::usable_area(cfg, &shown.name, size, &live);
        Self {
            safe: mandara_ui::backdrop::widgets::safe_insets_on(cfg, &shown.name, &live),
            area: [area.origin.x, area.origin.y, area.size.width, area.size.height].map(f32::from),
            others: all.into_iter().map(|o| o.name).collect(),
            name: shown.name,
            size,
        }
    }

    /// Whether `w` shows here. One kept to displays that aren't connected
    /// does too: nowhere else could it be edited.
    pub fn shows(&self, w: &DesktopWidget) -> bool {
        w.place.shows_on(&[&self.name]) || !self.others.iter().any(|name| w.place.shows_on(&[name]))
    }

    /// One of several displays.
    pub fn one_of_many(&self) -> bool {
        !self.others.is_empty()
    }

    /// The largest box of its shape within `most`, whole pixels.
    pub fn fitted(&self, most: (f32, f32)) -> (f32, f32) {
        let k = (most.0 / self.size.0).min(most.1 / self.size.1);
        ((self.size.0 * k).round(), (self.size.1 * k).round())
    }

    /// The room of the depth clock on that picture: its place puts the point
    /// `hold` of its box on the display.
    pub fn centered(&self, hold: (f32, f32), k: f32) -> Room {
        Room { frame: (self.size.0 * k, self.size.1 * k), stand: Stand::Centered { safe: self.safe.scaled(k), hold } }
    }

    /// What the widgets on the wallpaper keep clear of, on a picture `k` times the
    /// display's size.
    pub fn safe(&self, k: f32) -> Insets {
        self.safe.scaled(k)
    }

    /// The room of the widgets on the wallpaper, on a picture of the display
    /// `k` times its size.
    pub fn plane(&self, k: f32) -> Room {
        Room { frame: (self.size.0 * k, self.size.1 * k), stand: Stand::Plane(self.safe.scaled(k)) }
    }

    /// A card's room and size on that picture (`None`: one that draws
    /// nothing).
    pub fn card(&self, w: &DesktopWidget, card: &CardWidget, rtl: bool, k: f32) -> Option<(Room, (f32, f32))> {
        let [_, _, aw, ah] = self.area;
        let (width, height) = mandara_ui::cards::card_size(&card.card, w, (aw, self.size.1));
        let strip = mandara_ui::cards::is_strip(&card.card);
        let size = (width, if strip { height.min(ah) } else { height });
        (size.0 >= 1.0 && size.1 >= 1.0).then(|| (Room { frame: (self.size.0 * k, self.size.1 * k), stand: Stand::Card { area: self.area.map(|v| v * k), rtl, strip } }, (size.0 * k, size.1 * k)))
    }
}

/// The one of `all` to show.
fn pick(all: &[OutputGeometry], wanted: &[String], now: Option<&str>, primary: Option<&str>) -> Option<usize> {
    let named = |name: &str| all.iter().position(|o| o.name.eq_ignore_ascii_case(name.trim()));
    let primary = primary.and_then(named);
    let asked = |at: usize| wanted.iter().any(|name| all[at].name.eq_ignore_ascii_case(name));
    let right = |at: &usize| wanted.is_empty() || asked(*at);
    now.and_then(named).filter(right).or(primary.filter(right)).or_else(|| wanted.iter().find_map(|name| named(name))).or(primary).or((!all.is_empty()).then_some(0))
}

/// Where a box may stand on a picture of the display (the picture's
/// pixels), and how its place is read there.
#[derive(Clone, Copy, Debug)]
pub(super) struct Room {
    frame: (f32, f32),
    stand: Stand,
}

#[derive(Clone, Copy, Debug)]
enum Stand {
    /// On the wallpaper, clear of these edges.
    Plane(Insets),
    /// The depth clock: placed by this point of it, not by its edges.
    Centered { safe: Insets, hold: (f32, f32) },
    /// A card within `area`, mirrored in right-to-left layouts; a strip runs
    /// along the top or the bottom of it.
    Card { area: Box4, rtl: bool, strip: bool },
}

impl Room {
    /// Top-left of a `size` box at `place`.
    pub fn at(&self, place: &Placement, size: (f32, f32)) -> (f32, f32) {
        match self.stand {
            Stand::Plane(safe) => place.origin_in(self.frame, size, safe),
            Stand::Centered { safe, hold } => {
                let (area, (fx, fy)) = (Area::of(self.frame, safe), place.anchor.fraction());
                let (x, y) = ((fx + place.x).clamp(0.0, 1.0) * self.frame.0, (fy + place.y).clamp(0.0, 1.0) * self.frame.1);
                (geom::fit(x - hold.0, size.0, area.x0, area.x1), geom::fit(y - hold.1, size.1, area.y0, area.y1))
            }
            Stand::Card { area: [x, y, _, h], strip: true, .. } => (x, if mandara_config::desktop_cards::strip_on_top(place.anchor) { y } else { y + h - size.1 }),
            Stand::Card { area: [x, y, w, h], rtl, .. } => {
                let (left, top) = mandara_config::desktop_cards::card_origin(place, (w, h), size, rtl);
                (x + left, y + top)
            }
        }
    }

    /// `place` with its `size` box dragged to `left_top`, as near as the
    /// room allows.
    pub fn moved(&self, place: &Placement, size: (f32, f32), (left, top): (f32, f32)) -> Placement {
        let mut to = place.clone();
        match self.stand {
            Stand::Plane(safe) => {
                let area = Area::of(self.frame, safe);
                let at = (geom::fit(left, size.0, area.x0, area.x1), geom::fit(top, size.1, area.y0, area.y1));
                (to.x, to.y) = to.offset_for(self.frame, size, at);
                to
            }
            Stand::Centered { safe, hold } => {
                let (area, (fx, fy)) = (Area::of(self.frame, safe), to.anchor.fraction());
                to.x = (geom::fit(left, size.0, area.x0, area.x1) + hold.0) / self.frame.0 - fx;
                to.y = (geom::fit(top, size.1, area.y0, area.y1) + hold.1) / self.frame.1 - fy;
                to
            }
            Stand::Card { area: [_, y, _, h], strip: true, .. } => {
                to.anchor = if top + size.1 / 2.0 < y + h / 2.0 { Anchor::Top } else { Anchor::Bottom };
                (to.x, to.y) = (0.0, 0.0);
                to
            }
            Stand::Card { area: [x, y, w, h], rtl, .. } => {
                let mut seen = geom::card_screen_place(&to, rtl);
                (seen.x, seen.y) = seen.offset_for((w, h), size, (left - x, top - y));
                geom::card_stored_place(&seen, rtl)
            }
        }
    }

    /// `place` held by the anchor nearest to where its box stands, without
    /// moving it.
    pub fn settled(&self, place: &Placement, size: (f32, f32)) -> Placement {
        let (left, top) = self.at(place, size);
        match self.stand {
            Stand::Plane(_) => geom::reanchor(place, self.frame, [left, top, size.0, size.1]),
            Stand::Centered { .. } => {
                let (fx, fy) = place.anchor.fraction();
                let (x, y) = (fx + place.x, fy + place.y);
                let anchor = geom::nearest_anchor(x, y);
                let (fx, fy) = anchor.fraction();
                Placement { anchor, x: x - fx, y: y - fy, ..place.clone() }
            }
            Stand::Card { strip: true, .. } => place.clone(),
            Stand::Card { area: [x, y, w, h], rtl, .. } => {
                let seen = geom::card_screen_place(place, rtl);
                geom::card_stored_place(&geom::reanchor(&seen, (w, h), [left - x, top - y, size.0, size.1]), rtl)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::desktop_cards::{self as dc, NOW_PLAYING, WAVE};

    fn screen(size: (f32, f32)) -> Screen {
        Screen { name: "eDP-1".into(), size, safe: Insets { top: 48.0, right: 8.0, bottom: 8.0, left: 8.0 }, area: [0.0, 40.0, size.0, size.1 - 40.0], others: Vec::new() }
    }

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 0.5 && (a.1 - b.1).abs() < 0.5, "{a:?} is not {b:?}");
    }

    #[test]
    fn the_preview_has_the_display_s_shape() {
        let most = (640.0, 420.0);
        assert_eq!(screen((1706.0, 1066.0)).fitted(most), (640.0, 400.0));
        assert_eq!(screen((1920.0, 1080.0)).fitted(most), (640.0, 360.0));
        assert_eq!(screen((3440.0, 1440.0)).fitted(most), (640.0, 268.0));
        assert_eq!(screen((1080.0, 1920.0)).fitted(most), (236.0, 420.0), "upright");
    }

    #[test]
    fn what_is_dropped_on_the_preview_stands_there_on_the_desktop() {
        let screen = screen((1706.0, 1066.0));
        let k = 640.0 / 1706.0;
        let card = dc::new_card(NOW_PLAYING, Anchor::TopRight);
        for (preview, desktop, size) in [
            (screen.plane(k), screen.plane(1.0), (300.0, 120.0)),
            (screen.card(&card, dc::as_card(&card).unwrap(), false, k).unwrap().0, screen.card(&card, dc::as_card(&card).unwrap(), false, 1.0).unwrap().0, (300.0, 120.0)),
            (screen.card(&card, dc::as_card(&card).unwrap(), true, k).unwrap().0, screen.card(&card, dc::as_card(&card).unwrap(), true, 1.0).unwrap().0, (300.0, 120.0)),
        ] {
            let small = (size.0 * k, size.1 * k);
            for at in [(60.0, 90.0), (700.0, 480.0), (1380.0, 930.0)] {
                let place = preview.moved(&card.place, small, (at.0 * k, at.1 * k));
                let settled = preview.settled(&place, small);
                near(desktop.at(&place, size), at);
                near(desktop.at(&settled, size), at);
            }
            // Nothing is dropped under the bar.
            let place = preview.moved(&card.place, small, (10.0, -50.0));
            assert!(desktop.at(&place, size).1 >= 40.0 - 0.5);
        }
        // The depth clock's place is its digits' middle, whatever hangs below.
        let (size, hold) = ((300.0, 220.0), (150.0, 90.0));
        let (preview, desktop) = (screen.centered((hold.0 * k, hold.1 * k), k), screen.centered(hold, 1.0));
        let place = preview.moved(&Placement::default(), (size.0 * k, size.1 * k), (1200.0 * k, 700.0 * k));
        let settled = preview.settled(&place, (size.0 * k, size.1 * k));
        assert_eq!(settled.anchor, Anchor::BottomRight);
        for place in [place, settled] {
            near(desktop.at(&place, size), (1200.0, 700.0));
            let (fx, fy) = place.anchor.fraction();
            near(((fx + place.x) * 1706.0, (fy + place.y) * 1066.0), (1350.0, 790.0));
        }
    }

    #[test]
    fn the_depth_clock_stands_where_the_desktop_puts_it() {
        use mandara_config::{ClockStyle, WallpaperConfig};
        use mandara_ui::desktop::{clock_box, layout_in};
        let mut screen = screen((1920.0, 1080.0));
        screen.safe.top = 80.0;
        let k = 1.0 / 3.0;
        for clock_style in [ClockStyle::Stacked, ClockStyle::Classic, ClockStyle::Arabic] {
            for show_date in [false, true] {
                for (clock_x, clock_y) in [(0.5, 0.5), (0.5, 0.0), (0.0, 1.0), (1.0, 0.2), (0.3, 0.9)] {
                    let cfg = WallpaperConfig { clock_style, show_date, clock_x, clock_y, ..WallpaperConfig::default() };
                    let layout = layout_in(1920.0, 1080.0, &cfg, screen.safe);
                    let (x0, y0, x1, y1) = clock_box(&layout, &cfg);
                    let hold = ((layout.center.0 - x0) * k, (layout.center.1 - y0) * k);
                    let place = Placement { anchor: Anchor::TopLeft, x: clock_x, y: clock_y, ..Placement::default() };
                    near(screen.centered(hold, k).at(&place, ((x1 - x0) * k, (y1 - y0) * k)), (x0 * k, y0 * k));
                }
            }
        }
    }

    #[test]
    fn a_strip_goes_to_the_top_or_the_bottom() {
        let screen = screen((1706.0, 1066.0));
        let wave = dc::new_card(WAVE, Anchor::Bottom);
        let (room, size) = screen.card(&wave, dc::as_card(&wave).unwrap(), false, 1.0).unwrap();
        assert_eq!(size.0, 1706.0);
        near(room.at(&wave.place, size), (0.0, 1066.0 - size.1));
        let up = room.moved(&wave.place, size, (200.0, 30.0));
        assert_eq!((up.anchor, up.x, up.y), (Anchor::Top, 0.0, 0.0));
        near(room.at(&room.settled(&up, size), size), (0.0, 40.0));
    }

    #[test]
    fn a_widget_s_own_display_is_shown() {
        let out = |name: &str| OutputGeometry { name: name.into(), x: 0, y: 0, width: 1920, height: 1080, mode: None };
        let all = [out("DP-1"), out("eDP-1")];
        let on = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(pick(&all, &[], None, Some("eDP-1")), Some(1));
        assert_eq!(pick(&all, &[], None, None), Some(0));
        assert_eq!(pick(&all, &on(&["dp-1"]), None, Some("eDP-1")), Some(0));
        assert_eq!(pick(&all, &on(&["DP-1", "eDP-1"]), None, Some("eDP-1")), Some(1));
        assert_eq!(pick(&all, &on(&["HDMI-A-1"]), None, Some("eDP-1")), Some(1), "unplugged");
        assert_eq!(pick(&all, &[], Some("DP-1"), Some("eDP-1")), Some(0), "stays where it is");
        assert_eq!(pick(&all, &on(&["eDP-1"]), Some("DP-1"), None), Some(1));
        assert_eq!(pick(&[], &[], None, Some("eDP-1")), None);
        let mut shown = screen((1920.0, 1080.0));
        shown.others = vec!["DP-1".into()];
        let mut w = DesktopWidget::default();
        for (names, here) in [(&[][..], true), (&["eDP-1"], true), (&["DP-1"], false), (&["HDMI-A-1"], true)] {
            w.place.displays = on(names);
            assert_eq!(shown.shows(&w), here, "{names:?}");
        }
    }
}
