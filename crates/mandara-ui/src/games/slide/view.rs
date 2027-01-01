//! The number slide board: one view for the bar's panel, the sidebar card
//! and the desktop widget.
//!
//! Tiles glide on the shell's springs and frames are requested only while
//! one is moving. Click a tile in the gap's row or column to slide it and
//! everything between; drag or swipe a tile toward the gap; arrows or WASD
//! slide the tile beside the gap, with Shift the whole line. U or Ctrl+Z
//! takes a move back, N starts a new game: a digit picks its size, as do the
//! arrows and Enter.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Entity, FontWeight, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, SharedString, Styled, TouchDragEvent, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _, px,
};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_i18n::{t, tf, tn};
use mandara_theme::{Color, MandaraPalette};

use super::super::chrome::{BOARD_RADIUS, Frame, GAP, GameView, HEADER_H, Look, PAD, no_bounds, track_bounds};
use super::super::clock::format_ms;
use super::super::picker::{Choices, Choosing, Picker};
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

/// Where the cells lie on the board, for drawing and for the pointer.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Tiling {
    side: usize,
    pad: f32,
    gap: f32,
    tile: f32,
}

impl Tiling {
    /// `side` cells across on a board `inner` px wide, at width scale `u`.
    fn new(side: u8, inner: f32, u: f32) -> Self {
        let n = f32::from(side);
        let (pad, gap) = (BOARD_PAD * u, TILE_GAP * u * DESIGN_SIDE / n);
        Self { side: side.into(), pad, gap, tile: (inner - 2.0 * pad - gap * (n - 1.0)) / n }
    }

    /// Where cell `v` along an edge begins.
    fn at(&self, v: f32) -> f32 {
        self.pad + v * (self.tile + self.gap)
    }

    /// The cell `v` px along an edge: a gap belongs to the tile it is
    /// closer to, the board's edge to the outer tiles.
    fn cell(&self, v: f32) -> usize {
        (((v - self.pad + self.gap / 2.0) / (self.tile + self.gap)).max(0.0) as usize).min(self.side - 1)
    }
}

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
    picker: Picker<Choice>,
    /// The epoch the press belongs to.
    dealt: u64,
}

/// What a card over the board offers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Another game like the solved one.
    Again,
    Size(u8),
    Keep,
}

impl Choosing for SlideView {
    type Choice = Choice;

    fn picker(&self) -> &Picker<Choice> {
        &self.picker
    }

    fn choices(&self, cx: &App) -> Option<Choices<Choice>> {
        let g = self.frame.model.read(cx).game.as_ref().filter(|g| self.covered(g))?;
        let sizes = (MIN_SIDE..=MAX_SIDE).map(Choice::Size);
        Some(if g.won {
            Choices { all: [Choice::Again].into_iter().chain(sizes).collect(), main: Some(Choice::Again) }
        } else {
            Choices { all: sizes.chain([Choice::Keep]).collect(), main: Some(Choice::Size(g.side)) }
        })
    }

    fn take(&mut self, choice: Choice, _: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Again => {
                self.choose(false, cx);
                self.frame.model.update(cx, Slide::next);
            }
            Choice::Size(side) => self.start(Some(side), cx),
            Choice::Keep => self.choose(false, cx),
        }
    }
}

impl SlideView {
    pub fn new(model: Entity<Slide>, surface: Surface, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { frame: Frame::new(model, surface, window, cx), drawn: Vec::new(), seen: None, clock: FrameClock::new(), swipe: Swipe::default(), pressed: None, board: no_bounds(), choosing: false, picker: Picker::default(), dealt: 0 }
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
        let inner = f32::from(b.size.width);
        let t = Tiling::new(side, inner, inner / (REF_W - 2.0 * PAD));
        b.contains(&at).then(|| t.cell((at.y - b.origin.y).into()) * t.side + t.cell((at.x - b.origin.x).into()))
    }

    /// Whether a card lies over the board: the sizes, or the board is done.
    fn covered(&self, g: &Game) -> bool {
        self.choosing || g.won
    }

    /// Opens the choices for a new game, or puts them away.
    fn choose(&mut self, choosing: bool, cx: &mut Context<Self>) {
        self.choosing = choosing;
        self.picker.reset();
        // What the pointer had begun on the board is over.
        self.pressed = None;
        self.swipe.release();
        cx.notify();
    }

    /// Lets go of a press on another board than the one there is: a command
    /// may have dealt a new one since.
    fn catch_up(&mut self, cx: &App) {
        let epoch = self.frame.model.read(cx).epoch;
        if std::mem::replace(&mut self.dealt, epoch) != epoch {
            self.pressed = None;
            self.swipe.release();
        }
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.catch_up(cx);
        let side = self.frame.model.read(cx).game.as_ref().map(|g| g.side);
        self.pressed = side.and_then(|s| self.cell_at(at, s));
        self.swipe.press(f32::from(at.x), f32::from(at.y));
    }

    fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.catch_up(cx);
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
        self.catch_up(cx);
        self.swipe.release();
        if let Some(cell) = self.pressed.take() {
            self.frame.model.update(cx, |m, cx| m.tap(cell, cx));
        }
    }

    fn start(&mut self, side: Option<u8>, cx: &mut Context<Self>) {
        self.choose(false, cx);
        self.frame.model.update(cx, |m, cx| m.new_game(side, None, cx));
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
    crate::glass::opaque(p.surface_container_high, p).tinted(accent, if placed { TINT.1 } else { TINT.0 })
}

impl GameView for SlideView {
    type Model = Slide;

    fn frame(&mut self) -> &mut Frame<Slide> {
        &mut self.frame
    }

    fn closed(&mut self) {
        (self.choosing, self.pressed) = (false, None);
        self.picker.reset();
        self.swipe.release();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.choice_key(e, window, cx) {
            return;
        }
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
                self.choose(!self.choosing, cx);
                self.ring_at_start(cx);
            }
            Some(Key::Size(side)) => self.start(Some(side), cx),
            Some(Key::Escape) if self.choosing => self.choose(false, cx),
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
        self.catch_up(cx);
        self.forget_choice(cx);
        let palette = crate::glass::surface_palette(window, cx);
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
                el.child(look.round(("slide", ID_UNDO), "undo", m.can_undo() && !self.covered(g), cx.listener(|this, _, _, cx| {
                    this.frame.model.update(cx, |m, cx| m.undo(cx));
                })))
            })
            .child(look.round(("slide", ID_NEW), "refresh", true, cx.listener(|this, _, _, cx| this.choose(!this.choosing, cx))))
            .into_any_element()
    }

    fn board(&self, m: &Slide, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let side = f32::from(g.side);
        let inner = look.s(REF_W - 2.0 * PAD);
        let tiling = Tiling::new(g.side, inner, look.u);
        let tile = tiling.tile;
        let at = |v: f32| px(tiling.at(v));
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
                    .child(self.offer_words(look.quiet(("slide", ID_CANCEL), t("Keep playing")), Choice::Keep, look, cx)),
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
            .children(over.map(|over| look.cover(over, &self.frame.focus, &self.picker)))
            .into_any_element()
    }

    fn solved(&self, m: &Slide, look: Look, cx: &Context<Self>) -> gpui::Div {
        let time = format_ms(m.clock.elapsed_ms(Instant::now()));
        look.over(tf("Solved in {time}", &[("time", &time)]))
            .children(records(m).map(|r| look.line(r)))
            .child(self.offer(look.chip(("slide", ID_AGAIN), t("New game"), true), Choice::Again, look, cx))
            .child(self.sizes(0, look, cx))
    }

    /// The board sizes; `current` stands out.
    fn sizes(&self, current: u8, look: Look, cx: &Context<Self>) -> gpui::Div {
        look.chips((MIN_SIDE..=MAX_SIDE).map(|side| self.offer(look.chip(("slide-size", usize::from(side)), size_label(side), side == current), Choice::Size(side), look, cx)))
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
    use super::super::super::testing::{Shown, in_shell};
    use gpui::point;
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

    fn shown(cx: &gpui::AsyncApp, loaded: bool) -> (Entity<Slide>, Shown<SlideView>) {
        let model = cx.update(Slide::create);
        let card = Shown::new(cx, |window, cx| SlideView::new(model.clone(), Surface::Sidebar, window, cx));
        model.update(&mut cx.clone(), |m, cx| {
            m.loaded = loaded;
            if loaded {
                m.new_game(Some(4), Some(1), cx);
            }
        });
        (model, card)
    }

    fn cells(model: &Entity<Slide>, cx: &gpui::AsyncApp) -> Vec<u8> {
        model.read_with(cx, |m, _| m.game.as_ref().map(|g| g.cells[..g.len()].to_vec()).unwrap_or_default())
    }

    /// Where a tile beside the gap is drawn, near the edge it has in common
    /// with the tile next to it.
    fn beside_the_gap(model: &Entity<Slide>, card: &mut Shown<SlideView>, cx: &gpui::AsyncApp) -> Point<Pixels> {
        let cell = model.read_with(cx, |m, _| m.game.as_ref().map(|g| (0..g.len()).find(|c| toward_gap(g, *c).is_some_and(|_| c.abs_diff(g.gap()) == 1)).unwrap()).unwrap());
        card.key("shift");
        card.view(|view, _| {
            let b = view.board.get();
            let t = Tiling::new(4, b.size.width.into(), f32::from(b.size.width) / (REF_W - 2.0 * PAD));
            let at = |v: usize| px(t.at(v as f32) + 1.0);
            b.origin + point(at(cell % 4), at(cell / 4))
        })
    }

    #[test]
    fn a_covered_board_takes_no_part_in_what_began_before() {
        in_shell(async |cx| {
            let (model, mut card) = shown(&cx, true);
            let at = beside_the_gap(&model, &mut card, &cx);
            let dealt = cells(&model, &cx);
            card.press(at);
            card.key("n");
            assert!(card.view(|v, _| v.choosing));
            card.key("n");
            card.lift(at);
            assert_eq!(cells(&model, &cx), dealt, "the press ended as the sizes came");
            card.click(at);
            let moved = cells(&model, &cx);
            assert_ne!(moved, dealt);
            // The undo button is off while the sizes lie over the board.
            card.click_all_over(0.0..80.0, |v, _| v.choosing = true);
            assert_eq!(cells(&model, &cx), moved);
            card.click_all_over(0.0..80.0, |v, _| v.choosing = false);
            assert_eq!(cells(&model, &cx), dealt);
        });
    }

    #[test]
    fn a_size_is_picked_with_the_keyboard() {
        in_shell(async |cx| {
            let (model, mut card) = shown(&cx, true);
            let side = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.game.as_ref().unwrap().side);
            let at = |card: &mut Shown<SlideView>| card.view(|v, _| (v.choosing, v.picker.at()));
            let dealt = cells(&model, &cx);
            card.key("n");
            assert_eq!(at(&mut card), (true, Some(Choice::Size(4))));
            card.key("d");
            card.key("escape");
            assert_eq!((cells(&model, &cx), at(&mut card)), (dealt, (false, None)));
            card.key("n");
            card.key("down");
            card.key("enter");
            assert_eq!((side(&cx), at(&mut card)), (5, (false, None)));
            // Solved: Enter plays on, an arrow goes on to the sizes.
            let solve = || {
                model.update(&mut cx.clone(), |m, cx| {
                    m.game.as_mut().unwrap().won = true;
                    cx.notify();
                });
            };
            let won = || model.read_with(&cx, |m, _| m.game.as_ref().unwrap().won);
            solve();
            card.key("enter");
            assert!(!won() && side(&cx) == 5);
            solve();
            card.key("tab");
            assert_eq!(at(&mut card).1, Some(Choice::Size(MIN_SIDE)));
            card.key("space");
            assert!(!won() && side(&cx) == MIN_SIDE);
            // One that a command dealt takes the card with it, and its ring.
            solve();
            card.key("tab");
            model.update(&mut cx.clone(), |m, cx| m.new_game(Some(4), None, cx));
            card.key("shift");
            assert_eq!(at(&mut card).1, None);
        });
    }

    /// A command deals a new board while the button is down.
    #[test]
    fn a_press_ends_with_its_board() {
        in_shell(async |cx| {
            let (model, mut card) = shown(&cx, true);
            let at = beside_the_gap(&model, &mut card, &cx);
            for drag in [false, true] {
                card.press(at);
                let dealt = model.update(&mut cx.clone(), |m, cx| {
                    m.new_game(Some(4), Some(1), cx);
                    m.game.as_ref().unwrap().cells[..16].to_vec()
                });
                // Either may come before the next frame.
                if drag {
                    for by in [point(px(60.0), px(0.0)), point(px(-60.0), px(0.0)), point(px(0.0), px(60.0)), point(px(0.0), px(-60.0))] {
                        card.view(|v, cx| v.dragged(at + by, cx));
                    }
                } else {
                    card.view(|v, cx| v.lifted(cx));
                }
                assert_eq!(cells(&model, &cx), dealt, "dragged: {drag}");
                card.lift(at);
            }
        });
    }

    #[test]
    fn keys_wait_for_the_save() {
        in_shell(async |cx| {
            let (model, mut card) = shown(&cx, false);
            card.key("n");
            assert!(!card.view(|v, _| v.choosing), "the sizes would lie over the saved board");
            model.update(&mut cx.clone(), |m, _| m.loaded = true);
            card.key("n");
            assert!(card.view(|v, _| v.choosing));
        });
    }

    /// A press anywhere on a drawn tile is a press on that tile.
    #[test]
    fn the_pointer_finds_the_tile_drawn_under_it() {
        for u in [0.7, 1.0, 1.6] {
            for side in MIN_SIDE..=MAX_SIDE {
                let inner = (REF_W - 2.0 * PAD) * u;
                let t = Tiling::new(side, inner, u);
                for i in 0..t.side {
                    let (from, to) = (t.at(i as f32), t.at(i as f32) + t.tile);
                    for v in [from + 0.01, (from + to) / 2.0, to - 0.01] {
                        assert_eq!(t.cell(v), i, "{side} across at {u}: {v}");
                    }
                    assert_eq!((t.cell(to + t.gap * 0.4), t.cell(to + t.gap * 0.6)), (i, (i + 1).min(t.side - 1)));
                }
                assert_eq!((t.cell(0.0), t.cell(inner)), (0, t.side - 1), "the edges are the outer tiles'");
                assert!((t.at(t.side as f32 - 1.0) + t.tile + t.pad - inner).abs() < 0.01);
            }
        }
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
