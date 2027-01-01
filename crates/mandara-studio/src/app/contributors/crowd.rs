//! The contributors as a grid of round pictures. The one under the pointer
//! grows into a small card with their name and contributions, in place;
//! moving along the row hands over to the next.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use mandara_config::ShellConfig;
use mandara_core::spring::MotionProfile;
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_i18n::{t, tn};
use mandara_services::studio_feed::Contributor;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::{self, Bidi as _};
use mandara_ui::icons::icon;
use mandara_ui::plugins::panel_fx::{elevation, rim};

use super::{StudioView, avatar, open_url, profile_url};
use crate::app::keyboard::key_target;
use crate::app::nav::reveal_in;
use crate::tokens::*;

/// A picture's edge, and the least room between two.
pub(super) const FACE_PX: f32 = 56.0;
const GAP_PX: f32 = 14.0;
/// The card a picture grows into.
const CARD_W_PX: f32 = 176.0;
const CARD_H_PX: f32 = 138.0;
/// From the card's top to its picture, and between that and the name.
const CARD_PAD_PX: f32 = SPACE_16_PX;
const CARD_GAP_PX: f32 = SPACE_10_PX;
/// How far a card may reach past the grid's edges.
const REACH_PX: f32 = SPACE_12_PX;
/// The direction of the card's accent wash, degrees.
const WASH_ANGLE: f32 = 180.0;
/// Quick, with one soft overshoot.
const GROW_SPRING: SpringConfig = SpringConfig::new(420.0, 30.0, 1.0);
/// The words come in over the last part of the way.
const WORDS_FROM: f32 = 0.45;
const WORDS_RISE_PX: f32 = 8.0;

/// A rectangle inside the grid, from its top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    /// Where it is in the window, `grid` being the grid's corner there.
    fn from(&self, grid: Point<Pixels>) -> Bounds<Pixels> {
        let at = |corner: Pixels, inside: f32| corner + px(inside + REACH_PX);
        Bounds { origin: point(at(grid.x, self.x), at(grid.y, self.y)), size: size(px(self.w), px(self.h)) }
    }

    fn holds(&self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    fn toward(&self, to: &Rect, t: f32) -> Rect {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Rect { x: mix(self.x, to.x), y: mix(self.y, to.y), w: mix(self.w, to.w).max(0.0), h: mix(self.h, to.h).max(0.0) }
    }
}

/// Where everyone is: as many to a row as fit, spread from edge to edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    width: f32,
    count: usize,
    cols: usize,
    rtl: bool,
}

impl Layout {
    fn new(width: f32, count: usize, rtl: bool) -> Self {
        let cols = (((width + GAP_PX) / (FACE_PX + GAP_PX)) as usize).max(1);
        Self { width, count, cols, rtl }
    }

    /// From one picture's start to the next one's, along a row.
    fn step(&self) -> f32 {
        if self.cols > 1 { (self.width - FACE_PX) / (self.cols - 1) as f32 } else { self.width }
    }

    fn rows(&self) -> usize {
        self.count.div_ceil(self.cols)
    }

    /// The grid's height, with room for a card even around a single row.
    fn height(&self) -> f32 {
        let rows = self.rows() as f32 * (FACE_PX + GAP_PX) - GAP_PX;
        rows.max(CARD_H_PX - REACH_PX)
    }

    fn face(&self, slot: usize) -> Rect {
        let along = (slot % self.cols) as f32 * self.step();
        let x = if self.rtl { self.width - FACE_PX - along } else { along };
        Rect { x: x.round(), y: (slot / self.cols) as f32 * (FACE_PX + GAP_PX), w: FACE_PX, h: FACE_PX }
    }

    /// The card of `slot`: its picture stays where it is, unless the card
    /// would leave the grid.
    fn card(&self, slot: usize) -> Rect {
        let face = self.face(slot);
        let within = |start: f32, size: f32, room: f32| start.min(room + REACH_PX - size).max(-REACH_PX);
        Rect {
            x: within(face.x - (CARD_W_PX - FACE_PX) / 2.0, CARD_W_PX, self.width).round(),
            y: within(face.y - CARD_PAD_PX, CARD_H_PX, self.height()).round(),
            w: CARD_W_PX,
            h: CARD_H_PX,
        }
    }

    /// Who is at `(x, y)`, with the card of `open` showing. Beside the open
    /// picture its neighbours answer, also from under the card, so the
    /// pointer can run along a row; the rest of the card stays theirs.
    fn at(&self, x: f32, y: f32, open: Option<usize>) -> Option<usize> {
        let line = |row: usize| {
            let top = row as f32 * (FACE_PX + GAP_PX);
            (top - GAP_PX / 2.0..top + FACE_PX + GAP_PX / 2.0).contains(&y)
        };
        if let Some(slot) = open.filter(|slot| *slot < self.count)
            && self.card(slot).holds(x, y)
            && !line(slot / self.cols)
        {
            return Some(slot);
        }
        let row = (0..self.rows()).find(|row| line(*row))?;
        let along = if self.rtl { self.width - x } else { x };
        let col = ((along - FACE_PX / 2.0) / self.step()).round().max(0.0) as usize;
        let slot = row * self.cols + col;
        let near = (along - FACE_PX / 2.0 - col as f32 * self.step()).abs() <= (FACE_PX + GAP_PX) / 2.0;
        // (Past the end of the last row, its last card still holds.)
        if near && col < self.cols && slot < self.count {
            return Some(slot);
        }
        open.filter(|slot| *slot < self.count && self.card(*slot).holds(x, y))
    }

    /// Where a navigation key goes from `slot`.
    fn walk(&self, slot: usize, key: &str) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        let (next, previous) = if self.rtl { ("left", "right") } else { ("right", "left") };
        Some(match key {
            "home" => 0,
            "end" => last,
            "down" if slot + self.cols <= last => slot + self.cols,
            "up" if slot >= self.cols => slot - self.cols,
            key if key == next => (slot + 1).min(last),
            key if key == previous => slot.saturating_sub(1),
            _ => return None,
        })
    }
}

/// The cards that are open, opening or closing.
#[derive(Default)]
pub(in crate::app) struct Crowd {
    /// Who the pointer or the arrow keys are on, by place in the grid.
    on: Option<usize>,
    cards: Vec<(usize, SpringValue<f32>)>,
    clock: Option<FrameClock>,
    /// The grid on screen, for the pointer's place in it.
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Crowd {
    /// Closes every card at once (the people in the grid changed).
    pub(super) fn reset(&mut self) {
        self.on = None;
        self.cards.clear();
    }

    /// Points at `slot`. Returns whether that changed anything.
    fn point(&mut self, slot: Option<usize>) -> bool {
        if self.on == slot {
            return false;
        }
        self.on = slot;
        if let Some(slot) = slot {
            // The latest is drawn over the ones that close.
            let card = match self.cards.iter().position(|(at, _)| *at == slot) {
                Some(i) => self.cards.remove(i),
                None => (slot, SpringValue::new(0.0, GROW_SPRING)),
            };
            self.cards.push(card);
        }
        true
    }

    /// Moves the cards on by `dt`; true while one is still moving.
    fn step(&mut self, dt: f32, profile: &MotionProfile) -> bool {
        let on = self.on;
        let mut moving = false;
        self.cards.retain_mut(|(slot, spring)| {
            let open = Some(*slot) == on;
            spring.set_target(if open { 1.0 } else { 0.0 });
            let moves = spring.step_in(dt, profile);
            moving |= moves;
            open || moves
        });
        moving
    }
}

impl StudioView {
    /// The grid of the people picked for it, in `width` px.
    pub(super) fn crowd(&mut self, width: f32, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let super::Board { people, shown, crowd, .. } = &mut self.contributors;
        let layout = Layout::new(width, shown.len(), bidi::rtl());
        if crowd.on.is_some_and(|slot| slot >= layout.count) {
            crowd.reset();
        }
        let profile = mandara_ui::style::motion_profile(cfg);
        let clock = crowd.clock.get_or_insert_with(FrameClock::new);
        let dt = clock.tick(Instant::now());
        if crowd.step(dt, &profile) {
            window.request_animation_frame();
        } else if let Some(clock) = &mut crowd.clock {
            clock.idle();
        }
        let faces: Vec<AnyElement> = shown
            .iter()
            .filter_map(|index| Some((index, people.get(*index)?)))
            .enumerate()
            .map(|(slot, (index, person))| {
                let at = layout.face(slot);
                let grown = crowd.cards.iter().any(|(open, _)| *open == slot);
                div()
                    .id(("about-person", *index))
                    .role(gpui::Role::Link)
                    .aria_label(SharedString::from(format!("{}, {}", person.login, contributions(person))))
                    .absolute()
                    .left(px(at.x + REACH_PX))
                    .top(px(at.y + REACH_PX))
                    .size(px(FACE_PX))
                    // The grid keeps the focus; this is who Enter opens.
                    .when(crowd.on == Some(slot), |el| el.aria_active_descendant())
                    .when(!grown, |el| el.child(framed(person, p, window)))
                    .into_any_element()
            })
            .collect();
        let cards: Vec<AnyElement> = crowd
            .cards
            .iter()
            .filter_map(|(slot, spring)| Some(card(people.get(*shown.get(*slot)?)?, &layout, *slot, spring.value(), p, window)))
            .collect();
        let bounds = crowd.bounds.clone();
        let origin = crowd.bounds.clone();
        let place = move |at: Point<Pixels>| {
            let from = origin.get().origin;
            (f32::from(at.x - from.x) - REACH_PX, f32::from(at.y - from.y) - REACH_PX)
        };
        let grid = div()
            .id("about-people")
            .role(gpui::Role::List)
            .aria_label(t("Contributors"))
            .relative()
            .w(px(width + 2.0 * REACH_PX))
            .h(px(layout.height() + 2.0 * REACH_PX))
            .m(px(-REACH_PX))
            .rounded(px(RADIUS_16_PX))
            .cursor(if crowd.on.is_some() { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::Arrow });
        key_target(grid, p)
            .child(canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {}).absolute().inset_0())
            .children(faces)
            .children(cards)
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let crowd = &mut this.contributors.crowd;
                let (x, y) = place(e.position);
                if crowd.point(layout.at(x, y, crowd.on)) {
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.contributors.crowd.point(None) {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                // (Alt and an arrow is Studio's own: the next page.)
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let crowd = &mut this.contributors.crowd;
                let to = match crowd.on {
                    Some(slot) => layout.walk(slot, &e.keystroke.key),
                    // The first arrow opens the first card.
                    None => layout.walk(0, &e.keystroke.key).map(|_| 0),
                };
                if let Some(slot) = to {
                    cx.stop_propagation();
                    if crowd.point(Some(slot)) {
                        let grid = crowd.bounds.get().origin;
                        reveal_in(&this.content_scroll, layout.card(slot).from(grid), this.content_scroll.bounds());
                        cx.notify();
                    }
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                let board = &this.contributors;
                if let Some(person) = board.crowd.on.and_then(|slot| board.people.get(*board.shown.get(slot)?)) {
                    open_url(profile_url(person));
                }
            }))
            .into_any_element()
    }
}

fn contributions(person: &Contributor) -> String {
    let count = person.contributions;
    tn("1 contribution", "{count} contributions", count as usize, &[("count", &count)])
}

/// The picture with a hairline that keeps a pale one off a pale surface.
fn framed(person: &Contributor, p: &MandaraPalette, window: &Window) -> gpui::Div {
    div()
        .relative()
        .size(px(FACE_PX))
        .child(avatar(&person.avatar_url, &person.login, FACE_PX, window.scale_factor(), p))
        .child(div().absolute().inset_0().rounded_full().border_1().border_color(p.on_surface.with_alpha(ALPHA_12).hsla()))
}

/// The card of `slot`, `t` of the way from its picture (`0`) to full size.
fn card(person: &Contributor, layout: &Layout, slot: usize, t: f32, p: &MandaraPalette, window: &Window) -> AnyElement {
    let (face, full) = (layout.face(slot), layout.card(slot));
    let now = face.toward(&full, t);
    let shown = t.clamp(0.0, 1.0);
    let words = ((shown - WORDS_FROM) / (1.0 - WORDS_FROM)).clamp(0.0, 1.0);
    let radius = FACE_PX / 2.0 + (RADIUS_18_PX - FACE_PX / 2.0) * shown;
    // The picture travels to its place in the card; the words are laid out
    // once, in the full card, and stay there.
    let picture = Rect { x: full.x + (CARD_W_PX - FACE_PX) / 2.0, y: full.y + CARD_PAD_PX, w: FACE_PX, h: FACE_PX };
    let picture = face.toward(&picture, t);
    let mut shadow = elevation(p, shown);
    for layer in &mut shadow {
        layer.color.a *= shown;
    }
    if shown > 0.5 {
        shadow.extend(rim(p));
    }
    div()
        .absolute()
        .left(px(now.x + REACH_PX))
        .top(px(now.y + REACH_PX))
        .w(px(now.w))
        .h(px(now.h))
        .rounded(px(radius))
        .shadow(shadow)
        .bg(mandara_ui::glass::opaque(p.surface_container_high, p).with_alpha(shown).hsla())
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .overflow_hidden()
                .child(div().absolute().inset_0().opacity(shown).bg(mandara_core::oklab_gradient(WASH_ANGLE, p.primary.with_alpha(ALPHA_20), p.primary.with_alpha(0.0))))
                .child(
                    div()
                        .absolute()
                        .left(px(full.x - now.x))
                        .top(px(full.y - now.y))
                        .w(px(CARD_W_PX))
                        .h(px(CARD_H_PX))
                        .opacity(words)
                        .child(div().absolute().top(px(SPACE_10_PX)).inset_end(px(SPACE_10_PX)).child(icon("external", ICON_12_PX, p.on_surface_variant)))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(px(CARD_PAD_PX + FACE_PX + CARD_GAP_PX + WORDS_RISE_PX * (1.0 - words)))
                                .px(px(SPACE_12_PX))
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(div().max_w_full().truncate().text_size(px(TEXT_13_PX)).line_height(px(LEADING_19_PX)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(&person.login)))
                                .child(
                                    div()
                                        .max_w_full()
                                        .truncate()
                                        .text_size(px(TEXT_12_PX))
                                        .line_height(px(LEADING_17_PX))
                                        .text_color(p.on_surface_variant.hsla())
                                        .font_features(mandara_ui::fonts::tabular_nums())
                                        .child(contributions(person)),
                                ),
                        ),
                ),
        )
        .child(div().absolute().left(px(picture.x - now.x)).top(px(picture.y - now.y)).child(framed(person, p, window)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f32 = 828.0;

    #[test]
    fn faces_fill_the_row_from_edge_to_edge() {
        let grid = Layout::new(WIDE, 21, false);
        assert_eq!((grid.cols, grid.rows()), (12, 2));
        assert_eq!((grid.face(0).x, grid.face(11).x + FACE_PX), (0.0, WIDE));
        assert!(grid.step() >= FACE_PX + GAP_PX);
        // The other way round, person by person, from right to left.
        let mirrored = Layout::new(WIDE, 21, true);
        for slot in 0..21 {
            assert!((mirrored.face(slot).x + FACE_PX + grid.face(slot).x - WIDE).abs() <= 1.0);
        }
        // One column on the narrowest page, and nobody at all.
        assert_eq!(Layout::new(40.0, 3, false).cols, 1);
        assert_eq!(Layout::new(WIDE, 0, false).at(10.0, 10.0, None), None);
    }

    #[test]
    fn every_card_stays_within_reach_of_the_grid() {
        for count in [1, 12, 21, 100] {
            for rtl in [false, true] {
                let grid = Layout::new(WIDE, count, rtl);
                for slot in 0..count {
                    let card = grid.card(slot);
                    assert!(card.x >= -REACH_PX && card.x + card.w <= WIDE + REACH_PX, "{count} {slot}: {card:?}");
                    assert!(card.y >= -REACH_PX - CARD_PAD_PX && card.y + card.h <= grid.height() + REACH_PX, "{count} {slot}: {card:?}");
                }
            }
        }
    }

    /// The page scrolls to this when the arrows open a card.
    #[test]
    fn a_card_knows_its_place_in_the_window() {
        let grid = Layout::new(WIDE, 100, false);
        let card = grid.card(99);
        let shown = card.from(point(px(300.0), px(-40.0)));
        assert_eq!(shown.origin, point(px(300.0 + REACH_PX + card.x), px(REACH_PX - 40.0 + card.y)));
        assert_eq!(shown.size, size(px(CARD_W_PX), px(CARD_H_PX)));
    }

    #[test]
    fn the_pointer_runs_along_a_row_and_rests_on_a_card() {
        for rtl in [false, true] {
            let grid = Layout::new(WIDE, 100, rtl);
            let middle = |slot: usize| {
                let face = grid.face(slot);
                (face.x + FACE_PX / 2.0, face.y + FACE_PX / 2.0)
            };
            // Each neighbour takes over, though the open card covers it.
            let mut open = None;
            for slot in 0..grid.cols {
                let (x, y) = middle(slot);
                open = grid.at(x, y, open);
                assert_eq!(open, Some(slot));
            }
            // Down into the card, over the row below: still that person.
            let (x, y) = middle(4);
            assert_eq!(grid.at(x, y + FACE_PX, Some(4)), Some(4));
            assert_eq!(grid.at(x, y + FACE_PX + GAP_PX, None), Some(4 + grid.cols), "with no card there");
            assert_eq!(grid.at(-40.0, y, Some(4)), None);
        }
    }

    #[test]
    fn arrow_keys_walk_the_way_the_grid_reads() {
        let grid = Layout::new(WIDE, 21, false);
        assert_eq!(grid.walk(0, "right"), Some(1));
        assert_eq!(Layout::new(WIDE, 21, true).walk(0, "left"), Some(1));
        assert_eq!((grid.walk(0, "left"), grid.walk(20, "right")), (Some(0), Some(20)));
        assert_eq!((grid.walk(3, "down"), grid.walk(15, "up")), (Some(15), Some(3)));
        assert_eq!((grid.walk(20, "down"), grid.walk(3, "up"), grid.walk(3, "a")), (None, None, None));
        assert_eq!((grid.walk(7, "home"), grid.walk(7, "end")), (Some(0), Some(20)));
    }

    /// Cards come and go, and nothing moves once they rest.
    #[test]
    fn a_closed_card_is_gone_and_the_page_rests() {
        let (mut crowd, profile) = (Crowd::default(), MotionProfile::default());
        assert!(crowd.point(Some(3)) && !crowd.point(Some(3)));
        for _ in 0..300 {
            crowd.step(1.0 / 60.0, &profile);
        }
        assert_eq!(crowd.cards.len(), 1);
        assert_eq!(crowd.cards[0].1.value(), 1.0);
        assert!(!crowd.step(1.0 / 60.0, &profile));
        crowd.point(Some(4));
        crowd.step(1.0 / 60.0, &profile);
        assert_eq!(crowd.cards.iter().map(|(slot, _)| *slot).collect::<Vec<_>>(), [3, 4], "the new one on top");
        crowd.point(None);
        for _ in 0..300 {
            crowd.step(1.0 / 60.0, &profile);
        }
        assert!(crowd.cards.is_empty() && !crowd.step(1.0 / 60.0, &profile));
        // With reduced motion a card is there at once.
        crowd.point(Some(0));
        assert!(!crowd.step(1.0 / 60.0, &MotionProfile { reduce: true, ..Default::default() }));
        assert_eq!(crowd.cards[0].1.value(), 1.0);
    }
}
