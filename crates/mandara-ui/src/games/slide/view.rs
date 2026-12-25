//! The number slide board: one view for the bar's panel, the sidebar card
//! and the desktop widget.
//!
//! Tiles glide on the shell's springs and frames are requested only while
//! one is moving. Click a tile in the gap's row or column to slide it and
//! everything between; drag or swipe a tile toward the gap; arrows or WASD
//! slide the tile beside the gap, with Shift the whole line. U or Ctrl+Z
//! takes a move back, N starts a new game.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, Entity, FontWeight, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, TouchDragEvent, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _, px,
};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_i18n::{t, tf, tn};
use mandara_theme::{Color, MandaraPalette};

use super::super::chrome::{BOARD_RADIUS, Frame, GAP, GameView, HEADER_H, Look, PAD, no_bounds, track_bounds};
use super::super::clock::format_ms;
use super::super::swipe::{SWIPE_PX, Swipe};
use super::super::tiles::board::Dir;
use super::super::tiles::view::tile_text;
use super::board::{Game, MAX_CELLS, MAX_SIDE, MIN_SIDE};
use super::model::Slide;
use crate::fonts::tabular_nums;
use crate::games::sudoku::view::Surface;

/// Reference layout (logical px at scale 1).
pub const REF_W: f32 = 360.0;
const BOARD_PAD: f32 = 8.0;
/// Gap and corners of a tile on a 4 × 4 board (larger boards: smaller).
const TILE_GAP: f32 = 6.0;
const TILE_RADIUS: f32 = 10.0;
const DESIGN_SIDE: f32 = 4.0;
const DIGIT_FRAC: f32 = 0.42;
/// How far a tile's colour goes to the accent: waiting, and in place.
const TINT: (f32, f32) = (0.16, 0.62);
const SLIDE: SpringConfig = SpringConfig::new(900.0, 60.0, 1.0);
const REST_POS: f32 = 0.004;
/// Element-id slots.
const ID_CANCEL: usize = 0;
const ID_AGAIN: usize = 1;
const ID_UNDO: usize = 2;
const ID_NEW: usize = 3;

/// The view's whole size at width scale `u`.
pub fn size(u: f32) -> (f32, f32) {
    (REF_W * u, (2.0 * PAD + HEADER_H + GAP + (REF_W - 2.0 * PAD)) * u)
}

/// Every tile's number, by value (no formatting while tiles move).
const LABELS: [&str; MAX_CELLS] = [
    "", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35", "36",
    "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63",
];

/// Where a tile is drawn, in cells.
struct Drawn {
    x: SpringValue<f32>,
    y: SpringValue<f32>,
}

pub struct SlideView {
    frame: Frame<Slide>,
    /// By tile number less one.
    drawn: Vec<Drawn>,
    /// The epoch and side the tiles were last put down for.
    seen: Option<(u64, u8)>,
    clock: FrameClock,
    swipe: Swipe,
    pressed: Option<usize>,
    board: Rc<Cell<Bounds<Pixels>>>,
    choosing: bool,
}

impl SlideView {
    pub fn new(model: Entity<Slide>, surface: Surface, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { frame: Frame::new(model, surface, window, cx), drawn: Vec::new(), seen: None, clock: FrameClock::new(), swipe: Swipe::default(), pressed: None, board: no_bounds(), choosing: false }
    }

    /// Sends the drawn tiles where the board has them; whether any is still
    /// on its way.
    fn sync(&mut self, g: &Game, epoch: u64, animate: bool, now: Instant) -> bool {
        let side = usize::from(g.side);
        let fresh = self.seen != Some((epoch, g.side));
        if fresh {
            self.seen = Some((epoch, g.side));
            self.drawn.clear();
            self.drawn.extend((1..g.len()).map(|_| {
                let spring = || SpringValue::new(0.0, SLIDE).with_rest_epsilon(REST_POS);
                Drawn { x: spring(), y: spring() }
            }));
        }
        let dt = self.clock.tick(now);
        let mut moving = false;
        for (cell, &tile) in g.cells[..g.len()].iter().enumerate().filter(|(_, t)| **t != 0) {
            let Some(d) = self.drawn.get_mut(usize::from(tile) - 1) else { continue };
            for (spring, at) in [(&mut d.x, cell % side), (&mut d.y, cell / side)] {
                spring.set_target(at as f32);
                if fresh || !animate {
                    spring.snap_to_target();
                }
                spring.step(dt);
                moving |= spring.is_animating();
            }
        }
        if !moving {
            self.clock.idle();
        }
        moving
    }

    /// The cell under a window position.
    fn cell_at(&self, at: Point<Pixels>, side: u8) -> Option<usize> {
        let b = self.board.get();
        let n = usize::from(side);
        b.contains(&at).then(|| {
            let part = |v: Pixels, from: Pixels, len: Pixels| (((v - from) / len * n as f32) as usize).min(n - 1);
            part(at.y, b.origin.y, b.size.height) * n + part(at.x, b.origin.x, b.size.width)
        })
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let side = self.frame.model.read(cx).game.as_ref().map(|g| g.side);
        self.pressed = side.and_then(|s| self.cell_at(at, s));
        self.swipe.press(f32::from(at.x), f32::from(at.y));
    }

    fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(dir) = self.swipe.moved(f32::from(at.x), f32::from(at.y), SWIPE_PX) else { return };
        let pressed = self.pressed.take();
        self.frame.model.update(cx, |m, cx| {
            // The dragged tile goes along when it can move that way.
            match pressed.filter(|c| m.game.as_ref().is_some_and(|g| toward_gap(g, *c) == Some(dir))) {
                Some(cell) => m.tap(cell, cx),
                None => m.slide(dir, false, cx),
            }
        });
    }

    /// A press that didn't become a drag slides its tile.
    fn lifted(&mut self, cx: &mut Context<Self>) {
        self.swipe.release();
        if let Some(cell) = self.pressed.take() {
            self.frame.model.update(cx, |m, cx| m.tap(cell, cx));
        }
    }

    fn start(&mut self, side: Option<u8>, cx: &mut Context<Self>) {
        self.choosing = false;
        self.frame.model.update(cx, |m, cx| m.new_game(side, None, cx));
        cx.notify();
    }
}

/// Which way the tile in `cell` slides, if it is in line with the gap.
fn toward_gap(g: &Game, cell: usize) -> Option<Dir> {
    let n = usize::from(g.side);
    let gap = g.gap();
    if cell == gap {
        None
    } else if cell / n == gap / n {
        Some(if gap > cell { Dir::Right } else { Dir::Left })
    } else if cell % n == gap % n {
        Some(if gap > cell { Dir::Down } else { Dir::Up })
    } else {
        None
    }
}

/// What a key does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Slide the tile beside the gap (`true`: the whole line).
    Move(Dir, bool),
    Undo,
    New,
    /// A board size, while choosing one.
    Size(u8),
    Escape,
}

pub fn key_action(key: &str, command: bool, shift: bool, choosing: bool) -> Option<Key> {
    if command {
        return (key == "z").then_some(Key::Undo);
    }
    Some(match key {
        "left" | "a" => Key::Move(Dir::Left, shift),
        "right" | "d" => Key::Move(Dir::Right, shift),
        "up" | "w" => Key::Move(Dir::Up, shift),
        "down" | "s" => Key::Move(Dir::Down, shift),
        "u" | "backspace" => Key::Undo,
        "n" => Key::New,
        "escape" => Key::Escape,
        _ if choosing => Key::Size(key.parse().ok().filter(|s| (MIN_SIDE..=MAX_SIDE).contains(s))?),
        _ => return None,
    })
}

/// A tile's colour: a quiet tint, closer to the accent once in place.
pub fn tile_color(placed: bool, accent: Color, p: &MandaraPalette) -> Color {
    p.surface_container_high.mix(accent, if placed { TINT.1 } else { TINT.0 })
}

impl GameView for SlideView {
    type Model = Slide;

    fn frame(&mut self) -> &mut Frame<Slide> {
        &mut self.frame
    }

    fn closed(&mut self) {
        self.choosing = false;
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let won = self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.won);
        match key_action(&k.key, k.modifiers.control || k.modifiers.platform, k.modifiers.shift, self.choosing || won) {
            Some(Key::Move(dir, line)) if !self.choosing => {
                self.frame.model.update(cx, |m, cx| m.slide(dir, line, cx));
            }
            Some(Key::Undo) if !self.choosing => {
                self.frame.model.update(cx, |m, cx| m.undo(cx));
            }
            Some(Key::New) => {
                self.choosing = !self.choosing;
                cx.notify();
            }
            Some(Key::Size(side)) => self.start(Some(side), cx),
            Some(Key::Escape) if self.choosing => {
                self.choosing = false;
                cx.notify();
            }
            Some(Key::Escape) if self.frame.release(window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for SlideView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, style) = self.frame.width(REF_W, cx);
        let u = width / REF_W;
        let card = size(u);
        if !self.frame.begin(card, window, cx) {
            return div().into_any_element();
        }
        let palette = mandara_core::frame_palette(window, cx);
        let model = self.frame.model.clone();
        let m = model.read(cx);
        let animate = m.settings.animations && !mandara_core::spring::motion_profile().reduce;
        if let Some(g) = &m.game
            && self.sync(g, m.epoch, animate, Instant::now())
        {
            window.request_animation_frame();
        }
        let look = Look { p: &palette, accent: m.settings.accent.color(&palette), u };
        let cell = m.game.as_ref().map_or(f32::MAX, |g| look.s(REF_W - 2.0 * PAD) / f32::from(g.side));
        let body = match &m.game {
            None => look.message(t("Loading…")),
            Some(g) => div().flex().flex_col().gap(look.px(GAP)).child(self.header(m, g, look, cx)).child(self.board(m, g, look, cx)).into_any_element(),
        };
        self.frame.wrap(body, card, cell, look, style, cx).into_any_element()
    }
}

/// `4 × 4`, the same in every language.
fn size_label(side: u8) -> SharedString {
    crate::bidi::ltr_isolate(&format!("{side} × {side}")).into()
}

impl SlideView {
    fn header(&self, m: &Slide, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        // A small card counts the moves beside the size: with a box for them
        // the name would be cut short.
        let small = look.u < 1.0;
        let name = if g.won { t("Solved!") } else { t("Number slide") };
        let size = size_label(g.side);
        let detail = if small { crate::bidi::paragraph(format!("{size} · {}", moves(g.moves))) } else { size.into_any_element() };
        look.header()
            .child(look.title(name, detail))
            .when(!small, |el| el.child(look.value(t("Moves"), g.moves.to_string(), false)))
            .when(m.settings.timer, |el| el.child(look.value(t("Time"), format_ms(m.clock.elapsed_ms(Instant::now())), g.won && m.new_best)))
            .when(m.settings.undo, |el| {
                el.child(look.round(("slide", ID_UNDO), "undo", m.can_undo()).on_click(cx.listener(|this, _, _, cx| {
                    this.frame.model.update(cx, |m, cx| m.undo(cx));
                })))
            })
            .child(look.round(("slide", ID_NEW), "refresh", true).on_click(cx.listener(|this, _, _, cx| {
                this.choosing = !this.choosing;
                cx.notify();
            })))
            .into_any_element()
    }

    fn board(&self, m: &Slide, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let side = f32::from(g.side);
        let inner = look.s(REF_W - 2.0 * PAD);
        let pad = look.s(BOARD_PAD);
        let gap = look.s(TILE_GAP) * DESIGN_SIDE / side;
        let tile = (inner - 2.0 * pad - gap * (side - 1.0)) / side;
        let at = |v: f32| px(pad + v * (tile + gap));
        let radius = look.px(TILE_RADIUS * DESIGN_SIDE / side);
        let colors = [false, true].map(|placed| {
            let bg = tile_color(placed, look.accent, look.p);
            (bg.hsla(), tile_text(bg, look.p).hsla())
        });
        let tiles = g.cells[..g.len()].iter().enumerate().filter(|(_, t)| **t != 0).filter_map(|(cell, &n)| {
            let d = self.drawn.get(usize::from(n) - 1)?;
            let (bg, fg) = colors[usize::from(m.settings.mark_placed && g.in_place(cell))];
            Some(
                div()
                    .absolute()
                    .left(at(d.x.value()))
                    .top(at(d.y.value()))
                    .size(px(tile))
                    .rounded(radius)
                    .bg(bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(tile * DIGIT_FRAC))
                    .font_weight(FontWeight::BOLD)
                    .font_features(tabular_nums())
                    .text_color(fg)
                    .child(LABELS[usize::from(n)]),
            )
        });
        let over = if g.won {
            Some(self.solved(m, look, cx))
        } else if self.choosing {
            Some(
                look.over(t("New game"))
                    .child(look.line(t("Board size")))
                    .child(self.sizes(g.side, look, cx))
                    .children(records(m).map(|r| look.line(r)))
                    .child(look.quiet(("slide", ID_CANCEL), t("Keep playing")).on_click(cx.listener(|this, _, _, cx| {
                        this.choosing = false;
                        cx.notify();
                    }))),
            )
        } else {
            None
        };
        let view = cx.entity().downgrade();
        div()
            .id("slide-board")
            .relative()
            .size(px(inner))
            .rounded(look.px(BOARD_RADIUS))
            // Nothing shows through the card over the board.
            .when(over.is_none(), |el| el.bg(look.p.surface_container_high.hsla()).children(tiles))
            .cursor_pointer()
            .child(track_bounds(self.board.clone()))
            .child(
                canvas(
                    |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
                    move |_, hitbox, window, _| {
                        let (touch, moved, up) = (view.clone(), view.clone(), view);
                        window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            let _ = touch.update(cx, |this, cx| match e.phase {
                                TouchPhase::Started if hitbox.is_hovered(window) && !window.default_prevented() => {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    this.frame.touched(cx);
                                    this.press(e.start_position, cx);
                                }
                                TouchPhase::Moved if this.swipe.active() => this.dragged(e.position, cx),
                                TouchPhase::Ended | TouchPhase::Cancelled => {
                                    this.swipe.release();
                                    this.pressed = None;
                                }
                                _ => {}
                            });
                        });
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble && e.pressed_button == Some(MouseButton::Left) {
                                let _ = moved.update(cx, |this, cx| this.dragged(e.position, cx));
                            }
                        });
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                                let _ = up.update(cx, |this, cx| this.lifted(cx));
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.press(e.position, cx)))
            .children(over.map(|over| look.cover(over, &self.frame.focus)))
            .into_any_element()
    }

    fn solved(&self, m: &Slide, look: Look, cx: &Context<Self>) -> gpui::Div {
        let time = format_ms(m.clock.elapsed_ms(Instant::now()));
        look.over(tf("Solved in {time}", &[("time", &time)]))
            .children(records(m).map(|r| look.line(r)))
            .child(look.chip(("slide", ID_AGAIN), t("New game"), true).on_click(cx.listener(|this, _, _, cx| {
                let side = this.frame.model.read(cx).game.as_ref().map(|g| g.side);
                this.start(side, cx);
            })))
            .child(self.sizes(0, look, cx))
    }

    /// The board sizes; `current` stands out.
    fn sizes(&self, current: u8, look: Look, cx: &Context<Self>) -> gpui::Div {
        look.chips((MIN_SIDE..=MAX_SIDE).map(|side| look.chip(("slide-size", usize::from(side)), size_label(side), side == current).on_click(cx.listener(move |this, _, _, cx| this.start(Some(side), cx)))))
    }
}

/// `count` moves, in words that agree with the number.
fn moves(count: u32) -> String {
    tn("1 move", "{n} moves", count as usize, &[("n", &count)])
}

/// The best results of the size being played.
fn records(m: &Slide) -> Option<String> {
    let r = m.records();
    (r.best_ms > 0).then(|| tf("Best: {time}, {moves}", &[("time", &format_ms(r.best_ms)), ("moves", &moves(r.best_moves))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_agree_with_their_number() {
        use mandara_i18n::{Lang, with_language};
        let say = |lang, counts: [u32; 5]| with_language(Some(lang), || counts.map(moves));
        assert_eq!(say(Lang::En, [0, 1, 2, 11, 21]), ["0 moves", "1 move", "2 moves", "11 moves", "21 moves"]);
        assert_eq!(say(Lang::Ar, [0, 1, 2, 7, 11]), ["\u{200f}0 حركة", "حركة واحدة", "حركتان", "\u{200f}7 حركات", "\u{200f}11 حركة"]);
        assert_eq!(say(Lang::Ru, [1, 3, 5, 12, 21]), ["1 ход", "3 хода", "5 ходов", "12 ходов", "21 ход"]);
    }

    #[test]
    fn keys_slide_tiles_and_pick_sizes() {
        assert_eq!(key_action("left", false, false, false), Some(Key::Move(Dir::Left, false)));
        assert_eq!(key_action("w", false, true, false), Some(Key::Move(Dir::Up, true)));
        assert_eq!(key_action("z", true, false, false), Some(Key::Undo));
        assert_eq!(key_action("d", true, false, false), None, "Ctrl+D isn't a move");
        assert_eq!(key_action("5", false, false, false), None);
        assert_eq!(key_action("5", false, false, true), Some(Key::Size(5)));
        assert_eq!(key_action("9", false, false, true), None);
        assert_eq!(key_action("escape", false, false, true), Some(Key::Escape));
    }

    #[test]
    fn labels_are_the_numbers() {
        for (i, l) in LABELS.iter().enumerate().skip(1) {
            assert_eq!(*l, i.to_string());
        }
    }

    #[test]
    fn a_drag_moves_the_tile_it_started_on_only_toward_the_gap() {
        let g = Game { side: 3, cells: super::super::board::solved(3), moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
        assert_eq!(toward_gap(&g, 6), Some(Dir::Right));
        assert_eq!(toward_gap(&g, 2), Some(Dir::Down));
        assert_eq!(toward_gap(&g, 0), None);
        assert_eq!(toward_gap(&g, 8), None);
    }

    #[test]
    fn numbers_read_on_their_tiles_in_every_theme() {
        for p in mandara_theme::catalog::builtin().iter().flat_map(|t| [t.palette(true), t.palette(false)]) {
            for placed in [false, true] {
                let bg = tile_color(placed, p.primary, &p);
                assert!(tile_text(bg, &p).contrast_ratio(bg) >= 2.95, "{} {placed}", p.name);
            }
        }
    }
}
