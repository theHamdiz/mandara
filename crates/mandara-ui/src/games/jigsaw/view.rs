//! The puzzle table: one view for the bar's panel, the sidebar card and the
//! desktop widget.
//!
//! The picture's frame lies on a table with the tray under it; everything
//! is one canvas of sprites from one texture, so a piece in hand costs a
//! repaint and nothing else, and nothing is painted while idle.
//!
//! Drag a piece from the tray onto the table; near its place or its
//! neighbours it snaps, and joined pieces move together. A single piece can
//! go back into the tray. Right click (or a tap) turns a piece when the
//! puzzle is dealt turned. Keys: Tab picks a piece, Enter puts it on the
//! table, arrows move it (Shift: a little), R turns it, Backspace returns
//! it, P peeks, G shows the picture faintly, E keeps the edges, U or Ctrl+Z
//! takes a move back, N starts a new puzzle.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, ContentMask, Corners, DispatchPhase, Entity, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Radians, Render, ScrollEvent, SpriteGeometry, StatefulInteractiveElement, Styled, TouchDragEvent, TouchPhase, Window, canvas, div, point,
    prelude::FluentBuilder as _, px, size,
};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_i18n::{t, tf};
use mandara_theme::Color;

use super::super::chrome::{BOARD_RADIUS, Frame, GAP, GameView, HEADER_H, Look, PAD, TOOLS_H, is_press};
use super::super::clock::format_ms;
use super::board::{CELL, COUNTS, Game, Place, TABLE, turned};
use super::model::{Jigsaw, On, Open};
use super::picture::{Sheet, Source};
use super::shape::REACH;
use crate::bidi::Bidi as _;
use crate::games::attention::Played as _;
use crate::games::sudoku::view::Surface;
use crate::kit::tokens;

/// Widths at scale 1: the panel, and a card's reference.
pub const PANEL_W: f32 = TABLE.0 + 2.0 * PAD;
const CARD_W: f32 = 340.0;
const TRAY_H: f32 = 104.0;
const CARD_TRAY_H: f32 = 88.0;
/// Room for the tray's page buttons on both sides.
const TRAY_SIDE: f32 = 30.0;
const PAGE_BUTTON: f32 = 24.0;
/// A tray slot's pitch in cells: room for a knob on each side.
const SLOT: f32 = 1.0 + 1.9 * REACH;
/// Pieces lie a little askew in the tray, in radians either way.
const ASKEW: f32 = 0.12;
/// The finished picture under the pieces.
const GHOST_ALPHA: f32 = 0.22;
const FRAME_ALPHA: f32 = 0.06;
const RING_PX: f32 = 2.0;
/// Travel before a press becomes a drag.
const DRAG_PX: f32 = 4.0;
/// A press this close to a piece's middle still takes it, in cells.
const REACH_OUT: f32 = 0.6;
/// Keyboard steps in units: half a cell, or a nudge.
const STEP: (i32, i32) = (CELL / 2, CELL / 10);
/// A snapped piece glides the last bit home.
const GLIDE: SpringConfig = SpringConfig::new(620.0, 44.0, 1.0);
const GLIDE_REST_PX: f32 = 0.2;
/// Element-id slots.
const ID_CANCEL: usize = 0;
const ID_NEW: usize = 1;
const ID_UNDO: usize = 2;
const ID_EDGES: usize = 3;
const ID_GHOST: usize = 4;
const ID_PEEK: usize = 5;
const ID_TURN: usize = 6;
const ID_TURNED: usize = 7;
const ID_SAME: usize = 8;
const ID_PICK: usize = 9;
const ID_WALLPAPER: usize = 10;
const ID_BUILTIN: usize = 11;
const ID_BACK: usize = 12;
const ID_FORTH: usize = 13;

/// Sizes of one view, in logical px.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Layout {
    /// Scale of the text and controls.
    u: f32,
    /// Table and tray width, and their heights.
    inner: f32,
    table_h: f32,
    tray_h: f32,
}

impl Layout {
    fn panel() -> Self {
        Self { u: 1.0, inner: TABLE.0, table_h: TABLE.1, tray_h: TRAY_H }
    }

    fn card(width: f32) -> Self {
        let u = width / CARD_W;
        let inner = width - 2.0 * PAD * u;
        Self { u, inner, table_h: inner * TABLE.1 / TABLE.0, tray_h: CARD_TRAY_H * u }
    }

    fn stage_h(&self) -> f32 {
        self.table_h + GAP * self.u + self.tray_h
    }

    fn size(&self) -> (f32, f32) {
        (self.inner + 2.0 * PAD * self.u, (2.0 * PAD + HEADER_H + TOOLS_H + 2.0 * GAP) * self.u + self.stage_h())
    }

    /// Whole device px of a cell of a `cols` × `rows` picture.
    fn cell(&self, cols: u8, rows: u8, scale: f32) -> u32 {
        let k = self.inner / TABLE.0;
        (super::board::table_cell(cols, rows) * k * scale).floor().max(1.0) as u32
    }
}

pub fn panel_size() -> (f32, f32) {
    Layout::panel().size()
}

pub fn card_size(width: f32) -> (f32, f32) {
    Layout::card(width).size()
}

/// Where things are in the window, for painting and for the pointer.
#[derive(Copy, Clone, Debug)]
struct Stage {
    /// Logical px of a cell.
    cell: f32,
    /// The picture frame's corner.
    frame: Point<Pixels>,
    table: Bounds<Pixels>,
    tray: Bounds<Pixels>,
    /// A tray piece's size against the table's, the slots' pitch and how
    /// many rows of them there are.
    shrink: f32,
    pitch: f32,
    lines: usize,
    /// The tray runs from the right (the board never mirrors).
    rtl: bool,
}

impl Stage {
    /// The stage of a `cols` × `rows` picture in `bounds`, on whole
    /// device px.
    fn of((cols, rows): (u8, u8), layout: Layout, bounds: Bounds<Pixels>, scale: f32, rtl: bool) -> Self {
        let cell = layout.cell(cols, rows, scale) as f32 / scale;
        let table = Bounds { origin: bounds.origin, size: size(px(layout.inner), px(layout.table_h)) };
        let snap = |v: f32| (v * scale).round() / scale;
        let frame = point(
            px(snap(f32::from(table.origin.x) + (layout.inner - cell * f32::from(cols)) / 2.0)),
            px(snap(f32::from(table.origin.y) + (layout.table_h - cell * f32::from(rows)) / 2.0)),
        );
        let side = TRAY_SIDE * layout.u;
        let tray = Bounds { origin: bounds.origin + point(px(side), px(layout.table_h + GAP * layout.u)), size: size(px(layout.inner - 2.0 * side), px(layout.tray_h)) };
        let shrink = (layout.tray_h / (cell * (1.0 + 2.0 * REACH))).min(1.0);
        let lines = ((layout.tray_h / (cell * shrink * SLOT)) as usize).max(1);
        let pitch = if lines == 1 { cell * shrink * SLOT } else { layout.tray_h / lines as f32 };
        Self { cell, frame, table, tray, shrink, pitch, lines, rtl }
    }

    fn at(&self, (x, y): (i32, i32)) -> Point<Pixels> {
        self.frame + point(px(x as f32 / CELL as f32 * self.cell), px(y as f32 / CELL as f32 * self.cell))
    }

    fn units(&self, at: Point<Pixels>) -> (i32, i32) {
        let part = |v: Pixels| (f32::from(v) / self.cell * CELL as f32).round() as i32;
        (part(at.x - self.frame.x), part(at.y - self.frame.y))
    }

    /// A distance from the tray's reading start as one from its left edge,
    /// and back.
    fn along(&self, x: f32) -> f32 {
        if self.rtl { f32::from(self.tray.size.width) - x } else { x }
    }

    /// What moving right by `x` is along the tray's reading direction.
    fn forward(&self, x: f32) -> f32 {
        if self.rtl { -x } else { x }
    }

    /// The middle of a tray slot, with the tray scrolled by `scroll`.
    fn slot(&self, i: usize, scroll: f32) -> Point<Pixels> {
        let (col, line) = (i / self.lines, i % self.lines);
        let top = (f32::from(self.tray.size.height) - self.pitch * self.lines as f32) / 2.0;
        self.tray.origin + point(px(self.along((col as f32 + 0.5) * self.pitch - scroll)), px(top + (line as f32 + 0.5) * self.pitch))
    }

    fn slot_at(&self, at: Point<Pixels>, scroll: f32) -> usize {
        let col = ((self.along(f32::from(at.x - self.tray.origin.x)) + scroll) / self.pitch).max(0.0) as usize;
        let line = (f32::from(at.y - self.tray.origin.y) / self.pitch).max(0.0) as usize;
        col * self.lines + line.min(self.lines - 1)
    }

    /// How far a tray of `n` pieces scrolls.
    fn scroll_max(&self, n: usize) -> f32 {
        (n.div_ceil(self.lines) as f32 * self.pitch - f32::from(self.tray.size.width)).max(0.0)
    }
}

/// A piece in hand.
struct Drag {
    piece: usize,
    /// From the piece's middle to the pointer, at the table's scale.
    grab: Point<Pixels>,
    start: Point<Pixels>,
    at: Point<Pixels>,
    moved: bool,
    from_tray: bool,
}

enum Hand {
    Piece(Drag),
    /// A finger scrolls the tray: where it was last.
    Scroll(Pixels),
}

/// A snapped group on its last bit of the way.
struct Glide {
    piece: usize,
    x: SpringValue<f32>,
    y: SpringValue<f32>,
}

pub struct JigsawView {
    frame: Frame<Jigsaw>,
    /// Where things are, set again as the table is laid out.
    stage: Rc<Cell<Option<Stage>>>,
    hand: Option<Hand>,
    glide: Option<Glide>,
    clock: FrameClock,
    /// The keyboard's piece.
    selected: Option<usize>,
    /// The tray's pieces on show, in order.
    shown: Vec<u16>,
    scroll: f32,
    edges: bool,
    peek: bool,
    /// The puzzle this view's state belongs to.
    epoch: u64,
    /// Choosing a new puzzle: its piece count and whether it is turned.
    choosing: Option<(u8, bool)>,
    id: gpui::EntityId,
    /// What closing lets go of the pieces.
    on: On,
}

impl JigsawView {
    pub fn new(model: Entity<Jigsaw>, surface: Surface, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let on = match &surface {
            Surface::Panel(_) => On::Panel,
            Surface::Sidebar => On::Sidebar,
            Surface::Desktop { .. } => On::Desktop,
        };
        let frame = Frame::new(model, surface, window, cx);
        cx.on_release(|this, cx| {
            let id = this.id;
            this.frame.model.update(cx, |m, cx| m.unneed(id, cx));
        })
        .detach();
        Self {
            frame,
            on,
            stage: Rc::default(),
            hand: None,
            glide: None,
            clock: FrameClock::new(),
            selected: None,
            shown: Vec::new(),
            scroll: 0.0,
            edges: false,
            peek: false,
            epoch: 0,
            choosing: None,
            id: cx.entity_id(),
        }
    }

    /// The piece under the pointer: in the tray its whole slot, on the
    /// table its own shape, or the closest one within reach.
    fn piece_at(&self, at: Point<Pixels>, m: &Jigsaw) -> Option<(usize, bool)> {
        let (g, stage) = (m.game.as_ref()?, self.stage.get()?);
        if stage.tray.contains(&at) {
            return self.shown.get(stage.slot_at(at, self.scroll)).map(|p| (usize::from(*p), true));
        }
        let sheet = m.sheet.as_ref()?;
        let from = |p: usize| {
            let d = at - stage.at(g.centre(p));
            (f32::from(d.x) / stage.cell, f32::from(d.y) / stage.cell)
        };
        let upright = |(x, y): (f32, f32), turn: u8| match turn {
            0 => (x, y),
            1 => (y, -x),
            2 => (-x, -y),
            _ => (-y, x),
        };
        let loose = || g.loose.iter().rev().map(|p| usize::from(*p));
        let hit = loose().find(|p| sheet.covers(*p, upright(from(*p), g.pieces[*p].turn)));
        let near = || {
            let far = |p: usize| from(p).0.hypot(from(p).1);
            loose().min_by(|a, b| far(*a).total_cmp(&far(*b))).filter(|p| far(*p) < REACH_OUT)
        };
        stage.table.contains(&at).then(|| hit.or_else(near)).flatten().map(|p| (p, false))
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.finish_glide();
        let model = self.frame.model.clone();
        let m = model.read(cx);
        let (Some((piece, from_tray)), Some(stage), Some(g)) = (self.piece_at(at, m), self.stage.get(), &m.game) else { return };
        let middle = match self.shown.iter().position(|p| usize::from(*p) == piece).filter(|_| from_tray) {
            Some(slot) => stage.slot(slot, self.scroll),
            None => stage.at(g.centre(piece)),
        };
        let grab = (at - middle) * if from_tray { 1.0 / stage.shrink } else { 1.0 };
        self.hand = Some(Hand::Piece(Drag { piece, grab, start: at, at, moved: false, from_tray }));
        cx.notify();
    }

    fn dragged(&mut self, at: Point<Pixels>, touch: bool, cx: &mut Context<Self>) {
        match &mut self.hand {
            Some(Hand::Piece(d)) => {
                d.at = at;
                let by = at - d.start;
                if !d.moved && f32::from(by.x).hypot(f32::from(by.y)) >= DRAG_PX {
                    // A finger moving along the tray scrolls it.
                    if touch && d.from_tray && by.x.abs() > by.y.abs() {
                        self.hand = Some(Hand::Scroll(at.x));
                    } else {
                        d.moved = true;
                        self.selected = None;
                    }
                }
            }
            Some(Hand::Scroll(last)) => {
                let by = f32::from(*last - at.x);
                *last = at.x;
                self.scroll_by(self.stage.get().map_or(by, |s| s.forward(by)));
            }
            None => return,
        }
        cx.notify();
    }

    fn scroll_by(&mut self, by: f32) {
        let max = self.stage.get().map_or(0.0, |s| s.scroll_max(self.shown.len()));
        self.scroll = (self.scroll + by).clamp(0.0, max);
    }

    fn lifted(&mut self, cx: &mut Context<Self>) {
        let (Some(Hand::Piece(d)), Some(stage)) = (self.hand.take(), self.stage.get()) else {
            cx.notify();
            return;
        };
        cx.notify();
        if !d.moved {
            // A click picks the piece for the keyboard, and turns it.
            self.selected = Some(d.piece);
            self.frame.model.update(cx, |m, cx| m.turn(d.piece, cx));
            return;
        }
        let joined = self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.members(d.piece).nth(1).is_some());
        if stage.tray.contains(&d.at) && !joined {
            let slot = if self.edges { usize::MAX } else { stage.slot_at(d.at, self.scroll) };
            self.frame.model.update(cx, |m, cx| m.to_tray(d.piece, slot, cx));
            return;
        }
        self.put(d.piece, d.at - d.grab, cx);
    }

    /// Puts a piece down with its middle at `middle` in the window.
    fn put(&mut self, piece: usize, middle: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(stage) = self.stage.get() else { return };
        let model = self.frame.model.clone();
        let done = model.update(cx, |m, cx| m.put(piece, stage.units(middle), cx));
        let m = model.read(cx);
        let animate = m.settings.animations && !mandara_core::spring::motion_profile().reduce;
        if let (Some(_), Some(g), true) = (done, &m.game, animate) {
            let off = middle - stage.at(g.centre(piece));
            let spring = |from: Pixels| {
                let mut s = SpringValue::new(f32::from(from), GLIDE).with_rest_epsilon(GLIDE_REST_PX);
                s.set_target(0.0);
                s
            };
            self.glide = Some(Glide { piece, x: spring(off.x), y: spring(off.y) });
        }
    }

    fn finish_glide(&mut self) {
        self.glide = None;
        self.clock.idle();
    }

    /// Moves the glide on; whether it still runs.
    fn step_glide(&mut self, now: Instant) -> bool {
        let dt = self.clock.tick(now);
        let Some(g) = &mut self.glide else {
            self.clock.idle();
            return false;
        };
        g.x.step(dt);
        g.y.step(dt);
        let moving = g.x.is_animating() || g.y.is_animating();
        if !moving {
            self.finish_glide();
        }
        moving
    }

    /// The next piece for the keyboard: the tray's, then the table's.
    fn select(&mut self, by: isize, cx: &mut Context<Self>) {
        let loose: Vec<u16> = self.frame.model.read(cx).game.as_ref().map(|g| g.loose.clone()).unwrap_or_default();
        let n = (self.shown.len() + loose.len()) as isize;
        if n == 0 {
            return;
        }
        let all = || self.shown.iter().chain(&loose).map(|p| usize::from(*p));
        let now = self.selected.and_then(|s| all().position(|p| p == s));
        let next = now.map_or(0, |i| (i as isize + by).rem_euclid(n)) as usize;
        self.selected = all().nth(next);
        // Keep a tray piece in sight.
        if let (Some(stage), true) = (self.stage.get(), next < self.shown.len()) {
            let (x, w) = ((next / stage.lines) as f32 * stage.pitch, f32::from(stage.tray.size.width));
            self.scroll = self.scroll.clamp((x + stage.pitch - w).max(0.0), x.max(0.0));
        }
        cx.notify();
    }

    /// Moves the keyboard's piece by units; a tray piece goes to the middle
    /// of the table first.
    fn nudge(&mut self, by: (i32, i32), cx: &mut Context<Self>) {
        let (Some(piece), Some(stage)) = (self.selected, self.stage.get()) else { return self.select(0, cx) };
        let to = {
            let m = self.frame.model.read(cx);
            let Some(g) = m.game.as_ref().filter(|g| g.pieces[piece].place != Place::Placed) else { return };
            if g.pieces[piece].place == Place::Tray {
                // On the grid's half steps, so arrows reach any place.
                let home = g.home(piece);
                let middle = |cells: u8, h: i32| h.rem_euclid(STEP.0) + i32::from(cells) * CELL / 2 / STEP.0 * STEP.0;
                (middle(g.cols, home.0), middle(g.rows, home.1))
            } else {
                let c = g.centre(piece);
                (c.0 + by.0, c.1 + by.1)
            }
        };
        self.put(piece, stage.at(to), cx);
        self.glide = None;
        // A placed piece is done with: on to the next one.
        if self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.pieces[piece].place == Place::Placed) {
            self.selected = None;
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let s = self.frame.model.read(cx).settings;
        self.choosing = if self.choosing.is_some() { None } else { Some((s.count, s.turned)) };
        cx.notify();
    }

    /// Starts a puzzle with the chosen count.
    fn start(&mut self, start: impl FnOnce(&mut Jigsaw, u8, bool, &mut Context<Jigsaw>), cx: &mut Context<Self>) {
        let s = self.frame.model.read(cx).settings;
        let (count, turned) = self.choosing.take().unwrap_or((s.count, s.turned));
        self.frame.model.update(cx, |m, cx| start(m, count, turned, cx));
        cx.notify();
    }
}

/// What a key does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Next(isize),
    Move(i32, i32),
    Put,
    Turn,
    Return,
    Peek,
    Ghost,
    Edges,
    Undo,
    New,
    Escape,
}

pub fn key_action(key: &str, command: bool, shift: bool) -> Option<Key> {
    if command {
        return (key == "z").then_some(Key::Undo);
    }
    let step = if shift { STEP.1 } else { STEP.0 };
    Some(match key {
        "tab" => Key::Next(if shift { -1 } else { 1 }),
        "[" => Key::Next(-1),
        "]" => Key::Next(1),
        "left" | "a" => Key::Move(-step, 0),
        "right" | "d" => Key::Move(step, 0),
        "up" | "w" => Key::Move(0, -step),
        "down" | "s" => Key::Move(0, step),
        "r" => Key::Turn,
        "backspace" | "delete" => Key::Return,
        "p" => Key::Peek,
        "g" => Key::Ghost,
        "e" => Key::Edges,
        "u" => Key::Undo,
        "n" => Key::New,
        "escape" => Key::Escape,
        k if is_press(k) => Key::Put,
        _ => return None,
    })
}

impl GameView for JigsawView {
    type Model = Jigsaw;

    fn frame(&mut self) -> &mut Frame<Jigsaw> {
        &mut self.frame
    }

    fn closed(&mut self) {
        (self.hand, self.choosing, self.selected, self.peek) = (None, None, None, false);
        self.finish_glide();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let Some(action) = key_action(&k.key, k.modifiers.control || k.modifiers.platform, k.modifiers.shift) else { return };
        match action {
            Key::New => self.choose(cx),
            Key::Escape if self.choosing.is_some() => self.choose(cx),
            Key::Escape if self.selected.take().is_some() => cx.notify(),
            Key::Escape if self.frame.release(window, cx) => {}
            Key::Escape => return,
            _ if self.choosing.is_some() => {}
            Key::Next(by) => self.select(by, cx),
            Key::Move(x, y) => {
                // In the tray the arrows walk along it.
                let in_tray = self.selected.is_some_and(|p| self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.pieces.get(p).is_some_and(|p| p.place == Place::Tray)));
                match in_tray {
                    true if x != 0 => {
                        let by = self.stage.get().map_or(1, |s| s.forward(x.signum() as f32) as isize * s.lines as isize);
                        self.select(by, cx);
                    }
                    true if y > 0 => {}
                    _ => self.nudge((x, y), cx),
                }
            }
            Key::Put => {
                let on_table = self.selected.is_some_and(|p| self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.pieces.get(p).is_some_and(|p| p.place == Place::Table)));
                if on_table { self.select(1, cx) } else { self.nudge((0, 0), cx) }
            }
            Key::Turn => {
                if let Some(p) = self.selected {
                    self.frame.model.update(cx, |m, cx| m.turn(p, cx));
                }
            }
            Key::Return => {
                if let Some(p) = self.selected {
                    self.frame.model.update(cx, |m, cx| m.to_tray(p, 0, cx));
                }
            }
            Key::Peek => {
                self.peek = !self.peek;
                cx.notify();
            }
            Key::Ghost => self.frame.model.update(cx, |m, cx| m.toggle_ghost(cx)),
            Key::Edges => {
                self.edges = !self.edges;
                cx.notify();
            }
            Key::Undo => {
                self.finish_glide();
                self.frame.model.update(cx, |m, cx| m.undo(cx));
            }
        }
        cx.stop_propagation();
    }
}

/// Paints one piece with its middle at `middle`, a cell `cell` px wide.
fn sprite(sheet: &Sheet, piece: usize, middle: Point<Pixels>, cell: f32, angle: f32, window: &mut Window) {
    let k = cell / sheet.cell as f32;
    let side = px(sheet.side() as f32 * k);
    let bounds = Bounds { origin: middle - point(side, side) / 2.0, size: size(side, side) };
    let (cx, cy) = sheet.corner(piece);
    let image = Bounds { origin: bounds.origin - point(px(cx as f32 * k), px(cy as f32 * k)), size: size(px(sheet.size.0 as f32 * k), px(sheet.size.1 as f32 * k)) };
    let paint = |window: &mut Window| {
        let _ = window.paint_image(bounds, image, Corners::default(), sheet.image.clone(), 0, false);
    };
    if angle == 0.0 {
        paint(window);
    } else {
        window.with_sprite_geometry(SpriteGeometry::rotated(Radians(angle), middle), paint);
    }
}

fn quarter(turn: u8) -> f32 {
    f32::from(turn) * std::f32::consts::FRAC_PI_2
}

/// How far askew a piece lies in the tray, always the same way.
fn askew(piece: usize) -> f32 {
    /// Spreads neighbouring numbers apart.
    const SPREAD: usize = 2_654_435_761;
    let share = (piece.wrapping_mul(SPREAD) >> 8 & 0xFF) as f32 / 255.0;
    (share * 2.0 - 1.0) * ASKEW
}

impl JigsawView {
    /// Paints the pieces: placed, loose, the tray's, and the one in hand.
    fn paint(&self, stage: Stage, ring: Color, window: &mut Window, cx: &gpui::App) {
        let m = self.frame.model.read(cx);
        let (Some(g), Some(sheet)) = (&m.game, &m.sheet) else { return };
        if self.peek {
            for p in 0..g.len() {
                sprite(sheet, p, stage.at(g.home(p)), stage.cell, 0.0, window);
            }
            return;
        }
        let held = match &self.hand {
            Some(Hand::Piece(d)) if d.moved && g.pieces.get(d.piece).is_some_and(|p| p.place != Place::Placed) => Some(d),
            _ => None,
        };
        let held_group = held.map(|d| g.pieces[d.piece].group);
        let glide = self.glide.as_ref().filter(|gl| gl.piece < g.len());
        let glide_group = glide.map(|gl| g.pieces[gl.piece].group);
        let resting = |p: &usize| held_group != Some(g.pieces[*p].group) && glide_group != Some(g.pieces[*p].group);
        let lay = |p: usize, by: Point<Pixels>, window: &mut Window| sprite(sheet, p, stage.at(g.centre(p)) + by, stage.cell, quarter(g.pieces[p].turn), window);
        for p in (0..g.len()).filter(|p| g.pieces[*p].place == Place::Placed).filter(resting) {
            lay(p, Point::default(), window);
        }
        for p in g.loose.iter().map(|p| usize::from(*p)).filter(resting) {
            lay(p, Point::default(), window);
        }
        if let (Some(gl), Some(group)) = (glide, glide_group) {
            let by = point(px(gl.x.value()), px(gl.y.value()));
            for p in (0..g.len()).filter(|p| g.pieces[*p].group == group) {
                lay(p, by, window);
            }
        }
        let outline = |middle: Point<Pixels>, cell: f32, window: &mut Window| {
            let side = px(cell);
            let bounds = Bounds { origin: middle - point(side, side) / 2.0, size: size(side, side) };
            window.paint_quad(gpui::quad(bounds, px(tokens::XS), gpui::transparent_black(), px(RING_PX), ring.hsla(), gpui::BorderStyle::Solid));
        };
        window.with_content_mask(Some(ContentMask::rect(stage.tray)), |window| {
            let small = stage.cell * stage.shrink;
            let first = (self.scroll / stage.pitch) as usize * stage.lines;
            let across = (f32::from(stage.tray.size.width) / stage.pitch) as usize + 2;
            for (i, p) in self.shown.iter().enumerate().skip(first.saturating_sub(stage.lines)).take((across + 1) * stage.lines) {
                let p = usize::from(*p);
                if held_group == Some(g.pieces[p].group) {
                    continue;
                }
                let middle = stage.slot(i, self.scroll);
                sprite(sheet, p, middle, small, quarter(g.pieces[p].turn) + askew(p), window);
                if self.selected == Some(p) {
                    outline(middle, small, window);
                }
            }
        });
        if let Some(p) = self.selected.filter(|p| g.pieces.get(*p).is_some_and(|p| p.place == Place::Table)) {
            outline(stage.at(g.centre(p)), stage.cell, window);
        }
        if let (Some(d), Some(group)) = (held, held_group) {
            let middle = d.at - d.grab;
            let turn = g.pieces[d.piece].turn;
            let home = turned(g.home(d.piece), turn);
            for p in (0..g.len()).filter(|p| g.pieces[*p].group == group) {
                let h = turned(g.home(p), turn);
                let by = point(px((h.0 - home.0) as f32), px((h.1 - home.1) as f32)) * (stage.cell / CELL as f32);
                sprite(sheet, p, middle + by, stage.cell, quarter(turn), window);
            }
        }
    }
}

impl Render for JigsawView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, style) = self.frame.width(PANEL_W, cx);
        let layout = if self.frame.is_panel() { Layout::panel() } else { Layout::card(width) };
        let card = layout.size();
        let (id, model) = (self.id, self.frame.model.clone());
        if !self.frame.begin(card, window, cx) {
            return div().into_any_element();
        }
        let scale = window.scale_factor();
        let need = model.read(cx).game.as_ref().map_or(1, |g| layout.cell(g.cols, g.rows, scale));
        let on = self.on;
        // The last frames of a closing surface make do with what is there.
        if !model.read(cx).needed_at(id, need) && Open::now(cx).shows(on) {
            model.update(cx, |m, cx| m.need(id, need, on, cx));
        }
        let m = model.read(cx);
        if self.epoch != m.epoch {
            self.epoch = m.epoch;
            (self.hand, self.selected, self.scroll) = (None, None, 0.0);
            self.glide = None;
        }
        self.shown.clear();
        let stage = m.game.as_ref().map(|g| {
            self.shown.extend(g.tray.iter().filter(|p| !self.edges || g.is_edge(usize::from(**p))));
            let origin = self.stage.get().map_or_else(Point::default, |s| s.table.origin);
            Stage::of((g.cols, g.rows), layout, Bounds { origin, size: size(px(layout.inner), px(layout.stage_h())) }, scale, crate::bidi::rtl())
        });
        self.stage.set(stage);
        self.scroll_by(0.0);
        if self.step_glide(Instant::now()) {
            window.request_animation_frame();
        }
        let palette = mandara_core::frame_palette(window, cx);
        let m = model.read(cx);
        let look = Look { p: &palette, accent: m.settings.accent.color(&palette), u: layout.u };
        let body = match &m.game {
            None if m.making || !m.loaded() => look.message(t("Preparing…")),
            None => look.message(m.error.clone().unwrap_or_else(|| t("Loading…").into()).to_string()),
            Some(g) => div().flex().flex_col().gap(look.px(GAP)).child(self.header(m, g, look)).child(self.table(m, g, layout, look, cx)).child(self.tools(m, g, look, cx)).into_any_element(),
        };
        self.frame.wrap("picture-puzzle", body, card, look, style, cx).into_any_element()
    }
}

impl JigsawView {
    fn header(&self, m: &Jigsaw, g: &Game, look: Look) -> AnyElement {
        let placed = crate::bidi::ltr_isolate(&format!("{} / {}", g.placed(), g.len()));
        look.header()
            .child(look.title(if g.won() { t("Solved!") } else { t("Picture puzzle") }))
            .child(look.value(t("Pieces"), placed, false))
            .when(m.settings.timer, |el| el.child(look.value(t("Time"), format_ms(m.clock.elapsed_ms(Instant::now())), g.won() && m.new_best)))
            .into_any_element()
    }

    fn table(&self, m: &Jigsaw, g: &Game, layout: Layout, look: Look, cx: &Context<Self>) -> AnyElement {
        let p = look.p;
        let over = if self.choosing.is_some() || m.missing {
            Some(self.chooser(m, look, cx))
        } else if m.making {
            Some(look.over(t("Preparing…")))
        } else {
            None
        };
        // Nothing shows through the card over the table.
        let covered = over.is_some();
        let plate = |top: f32, h: f32| div().absolute().left_0().top(px(top)).w(px(layout.inner)).h(px(h)).rounded(look.px(BOARD_RADIUS)).bg(p.surface_container_high.hsla());
        let tray_top = layout.table_h + GAP * layout.u;
        let view = cx.entity();
        let ring = look.accent;
        let ghost = {
            let view = view.clone();
            let shows = m.ghost && !g.won() && !self.peek && !covered;
            // A canvas has no opacity of its own.
            let faint = |pieces: gpui::Canvas<()>| div().absolute().inset_0().opacity(GHOST_ALPHA).child(pieces.size_full());
            shows.then(|| {
                faint(canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| {
                        let this = view.read(cx);
                        let m = this.frame.model.read(cx);
                        if let (Some(g), Some(sheet), Some(stage)) = (&m.game, &m.sheet, this.stage.get()) {
                            for p in (0..g.len()).filter(|p| g.pieces[*p].place != Place::Placed) {
                                sprite(sheet, p, stage.at(g.home(p)), stage.cell, 0.0, window);
                            }
                        }
                    },
                ))
            })
        };
        // Lays the stage out where the table really is, then paints the
        // picture's place.
        let (place, grid, tint) = (self.stage.clone(), (g.cols, g.rows), p.on_surface.with_alpha(FRAME_ALPHA));
        let frame = canvas(
            move |bounds, window, _| {
                let stage = Stage::of(grid, layout, bounds, window.scale_factor(), crate::bidi::rtl());
                place.set(Some(stage));
                stage
            },
            move |_, stage, window, _| {
                let bounds = Bounds { origin: stage.frame, size: size(px(stage.cell * f32::from(grid.0)), px(stage.cell * f32::from(grid.1))) };
                if !covered {
                    window.paint_quad(gpui::fill(bounds, tint.hsla()));
                }
            },
        )
        .absolute()
        .inset_0();
        let pieces = canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                let this = view.read(cx);
                if let Some(stage) = this.stage.get().filter(|_| !covered) {
                    this.paint(stage, ring, window, cx);
                }
                let (touch, moved, up) = (view.downgrade(), view.downgrade(), view.downgrade());
                window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = touch.update(cx, |this, cx| match e.phase {
                        TouchPhase::Started if hitbox.is_hovered(window) && !window.default_prevented() => {
                            this.press(e.start_position, cx);
                            if this.hand.is_some() {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.frame.touched(cx);
                                this.dragged(e.position, true, cx);
                            }
                        }
                        TouchPhase::Moved if this.hand.is_some() => this.dragged(e.position, true, cx),
                        TouchPhase::Ended if this.hand.is_some() => this.lifted(cx),
                        TouchPhase::Cancelled => {
                            this.hand = None;
                            cx.notify();
                        }
                        _ => {}
                    });
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.pressed_button == Some(MouseButton::Left) {
                        let _ = moved.update(cx, |this, cx| {
                            if this.hand.is_some() {
                                this.dragged(e.position, false, cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = up.update(cx, |this, cx| {
                            if this.hand.is_some() {
                                this.lifted(cx);
                            }
                            if std::mem::take(&mut this.peek) {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let page = |id: usize, glyph: &'static str, way: f32| {
            let more = self.stage.get().is_some_and(|s| if way < 0.0 { self.scroll > 0.5 } else { self.scroll + 0.5 < s.scroll_max(self.shown.len()) });
            div()
                .absolute()
                .top(px(tray_top + (layout.tray_h - look.s(PAGE_BUTTON)) / 2.0))
                .map(|el| {
                    let edge = look.px((TRAY_SIDE - PAGE_BUTTON) / 2.0);
                    if (way < 0.0) == crate::bidi::rtl() { el.right(edge) } else { el.left(edge) }
                })
                .child(
                    div()
                        .id(("jigsaw", id))
                        .size(look.px(PAGE_BUTTON))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!more, |el| el.invisible())
                        .cursor_pointer()
                        .hover(|st| st.bg(p.on_surface.with_alpha(crate::kit::alpha::HOVER).hsla()))
                        .child(crate::icons::icon(crate::bidi::dir_icon(glyph), look.s(PAGE_BUTTON) * 0.6, p.on_surface_variant))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let by = this.stage.get().map_or(0.0, |s| f32::from(s.tray.size.width));
                            this.scroll_by(by * way);
                            cx.notify();
                        })),
                )
        };
        div()
            .id("jigsaw-table")
            .relative()
            .flex_none()
            .w(px(layout.inner))
            .h(px(layout.stage_h()))
            .when(!covered, |el| el.child(plate(0.0, layout.table_h)).child(plate(tray_top, layout.tray_h)))
            .child(frame)
            .children(ghost)
            .child(pieces)
            .when(!covered, |el| el.child(page(ID_BACK, "chevron-left", -1.0)).child(page(ID_FORTH, "chevron-right", 1.0)))
            .when(m.sheet.is_none() && !covered, |el| {
                el.child(div().absolute().left_0().top_0().w_full().h(px(layout.table_h)).flex().items_center().justify_center().child(look.line(t("Preparing…"))))
            })
            .when(g.won() && !covered, |el| el.child(self.finished(m, layout, tray_top, look, cx)))
            .children(over)
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                if let Some(s) = this.stage.get().filter(|s| s.tray.contains(&e.position)) {
                    let d = e.delta.pixel_delta(window.line_height());
                    this.scroll_by(-if d.x.abs() > d.y.abs() { s.forward(d.x.into()) } else { f32::from(d.y) });
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.press(e.position, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.frame.touched(cx);
                    let model = this.frame.model.clone();
                    if let Some((piece, _)) = this.piece_at(e.position, model.read(cx)) {
                        model.update(cx, |m, cx| m.turn(piece, cx));
                    }
                }),
            )
            .into_any_element()
    }

    /// The message in the empty tray once the picture is whole.
    fn finished(&self, m: &Jigsaw, layout: Layout, top: f32, look: Look, cx: &Context<Self>) -> gpui::Div {
        let best = m.records().best_ms;
        let line = if m.new_best { t("Your best time yet").to_string() } else if best > 0 { tf("Best {time}", &[("time", &format_ms(best))]) } else { String::new() };
        div()
            .absolute()
            .left_0()
            .top(px(top))
            .w(px(layout.inner))
            .h(px(layout.tray_h))
            .px(look.px(PAD))
            .row()
            .items_center()
            .gap(look.px(GAP))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(look.px(tokens::XS))
                    .child(look.line(tf("Solved in {time}", &[("time", &format_ms(m.clock.elapsed_ms(Instant::now())))])).text_start().text_color(look.p.on_surface.hsla()))
                    .child(look.line(line).text_start()),
            )
            .child(look.chip(("jigsaw", ID_NEW + ID_FORTH), t("New game"), true).on_click(cx.listener(|this, _, _, cx| this.choose(cx))))
    }

    fn tools(&self, m: &Jigsaw, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let playing = !g.won() && !m.making;
        look.tools()
            .when(m.settings.undo, |el| {
                el.child(look.tool(("jigsaw", ID_UNDO), "undo", t("Undo"), m.can_undo(), false).on_click(cx.listener(|this, _, _, cx| {
                    this.finish_glide();
                    this.frame.model.update(cx, |m, cx| m.undo(cx));
                })))
            })
            .when(g.turned, |el| {
                el.child(look.tool(("jigsaw", ID_TURN), "redo", t("Turn"), playing && self.selected.is_some(), false).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.selected {
                        this.frame.model.update(cx, |m, cx| m.turn(p, cx));
                    }
                })))
            })
            .child(look.tool(("jigsaw", ID_EDGES), "crop", t("Edges"), playing, self.edges).on_click(cx.listener(|this, _, _, cx| {
                this.edges = !this.edges;
                this.scroll = 0.0;
                cx.notify();
            })))
            .child(look.tool(("jigsaw", ID_GHOST), "image", t("Guide"), playing, m.ghost).on_click(cx.listener(|this, _, _, cx| this.frame.model.update(cx, |m, cx| m.toggle_ghost(cx)))))
            // Held down: the finished picture.
            .child(look.tool(("jigsaw", ID_PEEK), "eye", t("Peek"), playing, self.peek).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.peek = true;
                    cx.notify();
                }),
            ))
            // With Turn in the row, a card has no room for the longer words.
            .child(look.tool(("jigsaw", ID_NEW), "refresh", if g.turned { t("New") } else { t("New game") }, true, self.choosing.is_some()).on_click(cx.listener(|this, _, _, cx| this.choose(cx))))
            .into_any_element()
    }

    /// How many pieces, turned or not, and which picture: picking one
    /// starts the puzzle.
    fn chooser(&self, m: &Jigsaw, look: Look, cx: &Context<Self>) -> gpui::Div {
        let (count, turned) = self.choosing.unwrap_or((m.settings.count, m.settings.turned));
        let counts = COUNTS.iter().enumerate().map(|(i, n)| {
            look.chip(("jigsaw-count", i), n.to_string(), i == usize::from(count)).on_click(cx.listener(move |this, _, _, cx| {
                this.choosing = Some((i as u8, turned));
                cx.notify();
            }))
        });
        let pictures = [
            (!m.missing).then(|| look.chip(("jigsaw", ID_SAME), t("Same picture"), false).on_click(cx.listener(|this, _, _, cx| this.start(Jigsaw::again, cx)))),
            Some(look.chip(("jigsaw", ID_PICK), t("Choose a picture"), true).on_click(cx.listener(|this, _, _, cx| this.start(Jigsaw::pick, cx)))),
            Some(look.chip(("jigsaw", ID_WALLPAPER), t("My wallpaper"), false).on_click(cx.listener(|this, _, _, cx| {
                this.start(
                    |m, count, turned, cx| {
                        m.use_wallpaper(count, turned, cx);
                    },
                    cx,
                );
            }))),
            Some(look.chip(("jigsaw", ID_BUILTIN), t("Built-in picture"), false).on_click(cx.listener(|this, _, _, cx| this.start(|m, count, turned, cx| m.start(Source::Builtin, count, turned, cx), cx)))),
        ];
        let title = if m.missing { t("The puzzle's picture is gone") } else { t("New game") };
        look.over(title)
            .child(look.line(t("Pieces")))
            .child(look.chips(counts))
            .child(look.chip(("jigsaw", ID_TURNED), t("Turned pieces"), turned).on_click(cx.listener(move |this, _, _, cx| {
                this.choosing = Some((count, !turned));
                cx.notify();
            })))
            .child(look.line(t("Picture")))
            .child(look.chips(pictures.into_iter().flatten()))
            .when(!m.missing, |el| el.child(look.quiet(("jigsaw", ID_CANCEL), t("Keep playing")).on_click(cx.listener(|this, _, _, cx| this.choose(cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(g: &Game, layout: Layout) -> Stage {
        Stage::of((g.cols, g.rows), layout, Bounds { origin: point(px(20.0), px(60.0)), size: size(px(layout.inner), px(layout.stage_h())) }, 1.0, false)
    }

    #[test]
    fn every_grid_fits_every_surface() {
        for aspect in [1.0 / 3.0, 0.7, 1.0, 1.5, 3.0] {
            for count in COUNTS {
                let g = Game::new(0, super::super::board::grid(count, aspect), 1, false);
                for layout in [Layout::panel(), Layout::card(340.0), Layout::card(260.0)] {
                    let s = stage(&g, layout);
                    let end = s.at((i32::from(g.cols) * CELL, i32::from(g.rows) * CELL));
                    assert!(s.table.contains(&s.frame) && s.table.contains(&end), "{count} at {aspect}: {layout:?}");
                    let small = s.cell * s.shrink * (1.0 + 2.0 * REACH);
                    assert!(small <= f32::from(s.tray.size.height) + 0.5, "a tray piece is no taller than the tray");
                    // A dropped piece's middle can be anywhere on the table.
                    let ((x0, x1), (y0, y1)) = g.table();
                    let grown = s.table.dilate(px(2.0 + s.cell));
                    assert!(grown.contains(&s.at((x0, y0))) && grown.contains(&s.at((x1, y1))));
                }
            }
        }
        let (w, h) = panel_size();
        assert!(w <= 620.0 && h <= 700.0, "{w} x {h}");
    }

    #[test]
    fn tray_slots_and_the_pointer_agree() {
        let g = Game::new(5, (21, 14), 1, false);
        let ltr = stage(&g, Layout::panel());
        assert!(ltr.lines >= 2, "small pieces lie in rows");
        for s in [ltr, Stage { rtl: true, ..ltr }] {
            for scroll in [0.0, 37.0] {
                for i in s.lines * 2..s.lines * 6 {
                    assert_eq!(s.slot_at(s.slot(i, scroll), scroll), i);
                }
            }
        }
        let s = Stage { rtl: true, ..ltr };
        let (first, next) = (s.slot(0, 0.0).x, s.slot(s.lines, 0.0).x);
        assert!(next < first && first < s.tray.right(), "right to left, the tray starts at its right edge");
        assert_eq!((ltr.forward(1.0), s.forward(1.0)), (1.0, -1.0), "an arrow walks the way it points");
        assert_eq!(s.at((1500, 0)), ltr.at((1500, 0)), "the board never mirrors");
        assert!(s.scroll_max(294) > 0.0 && s.scroll_max(3) == 0.0);
        assert_eq!(s.units(s.at((1500, -250))), (1500, -250));
    }

    #[test]
    fn keys_pick_move_and_turn_pieces() {
        assert_eq!(key_action("tab", false, true), Some(Key::Next(-1)));
        assert_eq!(key_action("right", false, false), Some(Key::Move(CELL / 2, 0)));
        assert_eq!(key_action("up", false, true), Some(Key::Move(0, -CELL / 10)));
        assert_eq!(key_action("r", false, false), Some(Key::Turn));
        assert_eq!(key_action("z", true, false), Some(Key::Undo));
        assert_eq!(key_action("r", true, false), None);
        assert_eq!(key_action("q", false, false), None);
    }

    #[test]
    fn tray_pieces_lie_a_little_askew_each_its_own_way() {
        let angles: Vec<f32> = (0..300).map(askew).collect();
        assert!(angles.iter().all(|a| a.abs() <= ASKEW));
        assert!(angles.iter().any(|a| *a > ASKEW / 2.0) && angles.iter().any(|a| *a < -ASKEW / 2.0));
        assert_eq!(askew(7), askew(7));
    }
}
