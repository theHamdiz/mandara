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
use mandara_services::commons::Subject;
use mandara_i18n::{t, tf};
use mandara_theme::Color;

use super::super::chrome::{BOARD_RADIUS, Frame, GAP, GameView, HEADER_H, Look, PAD, TOOLS_H, is_press};
use super::super::clock::format_ms;
use super::super::picker::{Choices, Choosing, Picker};
use super::board::{CELL, COUNTS, Game, Place, TABLE, turned};
use super::model::{Cut, Jigsaw, On, Open};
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
/// Pieces lie a little askew in the tray, in radians either way.
const ASKEW: f32 = 0.12;
/// A tray slot in cells: a piece with a knob on each side, lying askew, and
/// a gap, so neighbours never touch.
const SLOT: f32 = 1.0 + 2.0 * REACH + 0.08;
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
const ID_ONLINE: usize = 14;
const ID_ANOTHER: usize = 15;
const ID_BACK_TO: usize = 16;
const ID_ABOUT: usize = 17;
const ID_PAGE: usize = 18;
const ABOUT_ICON: f32 = 15.0;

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
    /// A tray piece's size against the table's, and the slots' pitch along
    /// the tray and across it. The tray is a whole number of them each way.
    shrink: f32,
    pitch: (f32, f32),
    slots: usize,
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
        let shrink = (layout.tray_h / (cell * SLOT)).min(1.0);
        let fit = |length: f32| ((length / (cell * shrink * SLOT)) as usize).max(1);
        let (width, height) = (f32::from(tray.size.width), layout.tray_h);
        let (slots, lines) = (fit(width), fit(height));
        Self { cell, frame, table, tray, shrink, pitch: (width / slots as f32, height / lines as f32), slots, lines, rtl }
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
        self.tray.origin + point(px(self.along((col as f32 + 0.5) * self.pitch.0 - scroll)), px((line as f32 + 0.5) * self.pitch.1))
    }

    fn slot_at(&self, at: Point<Pixels>, scroll: f32) -> usize {
        let col = ((self.along(f32::from(at.x - self.tray.origin.x)) + scroll) / self.pitch.0).max(0.0) as usize;
        let line = (f32::from(at.y - self.tray.origin.y) / self.pitch.1).max(0.0) as usize;
        col * self.lines + line.min(self.lines - 1)
    }

    /// How far a tray of `n` pieces scrolls.
    fn scroll_max(&self, n: usize) -> f32 {
        n.div_ceil(self.lines).saturating_sub(self.slots) as f32 * self.pitch.0
    }

    /// Columns of slots before the first one on show: the tray shows whole
    /// ones only, however far it was scrolled.
    fn passed(&self, scroll: f32) -> usize {
        (scroll / self.pitch.0).round().max(0.0) as usize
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

/// A stranger's `text` in its own direction inside a sentence of either.
fn own_direction(text: &str) -> String {
    if crate::bidi::text_is_rtl(text) { text.into() } else { crate::bidi::ltr_isolate(text) }
}

/// A card over the table besides the choices for a new game.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Aside {
    /// What an online photo is to show.
    Subjects,
    /// Whose photo the puzzle shows.
    About,
}

/// What a card over the table offers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// How many pieces, by its place in [`COUNTS`].
    Count(u8),
    Turned,
    Same,
    Another,
    Online,
    Pick,
    Wallpaper,
    Builtin,
    Keep,
    Subject(Subject),
    /// From the subjects back to the other choices.
    Back,
    /// The photo's page.
    Page,
    /// From whose photo it is back to the table.
    Close,
    /// The puzzle on its way isn't wanted.
    Cancel,
    /// The table is solved: on to the choices.
    New,
}

/// The pictures to choose from now, in order.
fn pictures(m: &Jigsaw) -> impl Iterator<Item = Choice> + use<> {
    let same = (m.game.is_some() && !m.missing).then_some(Choice::Same);
    let another = m.credit.is_some().then_some(Choice::Another);
    same.into_iter().chain(another).chain([Choice::Online, Choice::Pick, Choice::Wallpaper, Choice::Builtin])
}

impl Choosing for JigsawView {
    type Choice = Choice;

    fn picker(&self) -> &Picker<Choice> {
        &self.picker
    }

    fn choices(&self, cx: &gpui::App) -> Option<Choices<Choice>> {
        let m = self.frame.model.read(cx);
        if !m.loaded() {
            return None;
        }
        // No game at all: the card is there in place of the table.
        if m.game.is_some() && !self.covered(m) {
            return m.game.as_ref().is_some_and(Game::won).then(|| Choices { all: vec![Choice::New], main: Some(Choice::New) });
        }
        Some(match self.card(m) {
            Card::Subjects => Choices { all: Subject::ALL.into_iter().map(Choice::Subject).chain([Choice::Back]).collect(), main: Some(Choice::Subject(m.subject())) },
            Card::About => Choices { all: m.credit.as_ref().and_then(|c| c.link()).map(|_| Choice::Page).into_iter().chain([Choice::Close]).collect(), main: None },
            Card::Making => Choices { all: vec![Choice::Cancel], main: None },
            Card::New => Choices {
                all: (0..COUNTS.len() as u8).map(Choice::Count).chain([Choice::Turned]).chain(pictures(m)).chain((m.game.is_some() && !m.missing).then_some(Choice::Keep)).collect(),
                main: Some(Choice::Count(self.choice(m).count)),
            },
        })
    }

    fn take(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let cut = self.choice(self.frame.model.read(cx));
        match choice {
            Choice::Count(count) => self.choosing = Some(Cut { count, picked: true, ..cut }),
            Choice::Turned => self.choosing = Some(Cut { turned: !cut.turned, picked: true, ..cut }),
            Choice::Same => self.start(Jigsaw::again, cx),
            Choice::Another => self.start(|m, cut, cx| m.start_online(m.subject(), cut, cx), cx),
            Choice::Online => {
                self.choosing = Some(cut);
                self.set_aside(Some(Aside::Subjects), cx);
            }
            Choice::Pick => self.start(
                |m, cut, cx| {
                    m.pick(cut, cx);
                },
                cx,
            ),
            Choice::Wallpaper => {
                // The one on this screen.
                let monitor = crate::outputs::output_of(window, cx).or_else(|| crate::outputs::focused_monitor(cx));
                self.start(
                    |m, cut, cx| {
                        m.use_wallpaper(cut, monitor.as_deref(), cx);
                    },
                    cx,
                );
            }
            Choice::Builtin => self.start(|m, cut, cx| m.start(Source::Builtin, cut, cx), cx),
            Choice::Keep | Choice::New => self.choose(cx),
            Choice::Subject(s) => self.start(|m, cut, cx| m.start_online(s, cut, cx), cx),
            Choice::Back | Choice::Close => self.set_aside(None, cx),
            Choice::Page => {
                if let Some(link) = self.frame.model.read(cx).credit.as_ref().and_then(|c| c.link()) {
                    // The portal call blocks on D-Bus.
                    cx.background_executor()
                        .spawn(mandara_services::runtime::unblock(move || {
                            if let Err(e) = mandara_services::session::open_uri(&link) {
                                tracing::warn!("opening {link}: {e}");
                            }
                        }))
                        .detach();
                }
            }
            Choice::Cancel => self.frame.model.update(cx, |m, cx| m.cancel(cx)),
        }
        cx.notify();
    }
}

/// Which card lies over the table.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Card {
    Subjects,
    About,
    /// A photo or a puzzle is on its way.
    Making,
    /// The choices for a new game.
    New,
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
    /// Choosing a new puzzle: how it is to be cut.
    choosing: Option<Cut>,
    aside: Option<Aside>,
    picker: Picker<Choice>,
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
            aside: None,
            picker: Picker::default(),
            id: cx.entity_id(),
        }
    }

    /// The piece under the pointer: in the tray its whole slot, on the
    /// table its own shape, or the closest one within reach.
    fn piece_at(&self, at: Point<Pixels>, m: &Jigsaw) -> Option<(usize, bool)> {
        let (g, stage) = (m.game.as_ref()?, self.stage.get()?);
        if stage.tray.contains(&at) {
            return self.shown.get(stage.slot_at(at, self.resting(&stage))).map(|p| (usize::from(*p), true));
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

    /// The tray's scroll at whole slots.
    fn resting(&self, stage: &Stage) -> f32 {
        stage.passed(self.scroll) as f32 * stage.pitch.0
    }

    /// Lets go of everything that belongs to another puzzle than the one on
    /// the table: a new one may have come since the last frame.
    fn catch_up(&mut self, epoch: u64) {
        if std::mem::replace(&mut self.epoch, epoch) != epoch {
            (self.hand, self.selected, self.scroll) = (None, None, 0.0);
            self.shown.clear();
            self.finish_glide();
        }
    }

    /// Whether a card lies over the table: the choices for a new game, a
    /// message, or a puzzle on its way. Nothing under it can be played.
    fn covered(&self, m: &Jigsaw) -> bool {
        self.choosing.is_some() || self.aside.is_some() || m.missing || m.error.is_some() || m.making()
    }

    /// The card over a covered table, or in place of one.
    fn card(&self, m: &Jigsaw) -> Card {
        match self.aside {
            Some(Aside::Subjects) => Card::Subjects,
            Some(Aside::About) if m.credit.is_some() => Card::About,
            _ if self.choosing.is_some() || !m.making() => Card::New,
            _ => Card::Making,
        }
    }

    /// Whether pieces can be moved, and the tools used.
    fn playing(&self, m: &Jigsaw) -> bool {
        m.game.as_ref().is_some_and(|g| !g.won()) && !self.covered(m)
    }

    /// A covered table has no piece in hand, and shows no picture.
    fn let_go_if_covered(&mut self, cx: &gpui::App) {
        if self.covered(self.frame.model.read(cx)) {
            (self.hand, self.peek) = (None, false);
        }
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let model = self.frame.model.clone();
        let m = model.read(cx);
        self.catch_up(m.epoch);
        self.finish_glide();
        if self.covered(m) {
            return;
        }
        let (Some((piece, from_tray)), Some(stage), Some(g)) = (self.piece_at(at, m), self.stage.get(), &m.game) else { return };
        let middle = match self.shown.iter().position(|p| usize::from(*p) == piece).filter(|_| from_tray) {
            Some(slot) => stage.slot(slot, self.resting(&stage)),
            None => stage.at(g.centre(piece)),
        };
        let grab = (at - middle) * if from_tray { 1.0 / stage.shrink } else { 1.0 };
        self.hand = Some(Hand::Piece(Drag { piece, grab, start: at, at, moved: false, from_tray }));
        cx.notify();
    }

    fn dragged(&mut self, at: Point<Pixels>, touch: bool, cx: &mut Context<Self>) {
        self.catch_up(self.frame.model.read(cx).epoch);
        self.let_go_if_covered(cx);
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

    /// Scrolls the tray as far as it goes; whether it moved.
    fn scroll_by(&mut self, by: f32) -> bool {
        let max = self.stage.get().map_or(0.0, |s| s.scroll_max(self.shown.len()));
        let was = self.scroll;
        self.scroll = (was + by).clamp(0.0, max);
        was != self.scroll
    }

    fn lifted(&mut self, cx: &mut Context<Self>) {
        self.catch_up(self.frame.model.read(cx).epoch);
        self.let_go_if_covered(cx);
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
            let slot = if self.edges { usize::MAX } else { stage.slot_at(d.at, self.resting(&stage)) };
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
            let col = next / stage.lines;
            let passed = stage.passed(self.scroll).clamp((col + 1).saturating_sub(stage.slots), col);
            self.scroll = passed as f32 * stage.pitch.0;
        }
        cx.notify();
    }

    /// Moves the keyboard's piece by units; a tray piece goes to the middle
    /// of the table first.
    fn nudge(&mut self, by: (i32, i32), cx: &mut Context<Self>) {
        let (Some(piece), Some(stage)) = (self.selected, self.stage.get()) else { return self.select(0, cx) };
        let Some(to) = self.frame.model.read(cx).game.as_ref().and_then(|g| nudged(g, piece, by)) else { return };
        self.put(piece, stage.at(to), cx);
        self.glide = None;
        // A placed piece is done with: on to the next one.
        if self.frame.model.read(cx).game.as_ref().is_some_and(|g| g.place(piece) == Some(Place::Placed)) {
            self.selected = None;
        }
    }

    /// Opens the choices for a new game, or puts them (or the message they
    /// carry) away.
    fn choose(&mut self, cx: &mut Context<Self>) {
        let m = self.frame.model.read(cx);
        self.aside = None;
        self.picker.reset();
        self.choosing = if self.choosing.is_some() || m.error.is_some() { None } else { Some(m.settings.cut()) };
        self.frame.model.update(cx, |m, cx| m.forget_error(cx));
        cx.notify();
    }

    /// The cut picked, or what the choices start from.
    fn choice(&self, m: &Jigsaw) -> Cut {
        self.choosing.unwrap_or(if m.error.is_some() { m.asked } else { m.settings.cut() }).now(&m.settings)
    }

    /// Starts a puzzle with the chosen cut.
    fn start(&mut self, start: impl FnOnce(&mut Jigsaw, Cut, &mut Context<Jigsaw>), cx: &mut Context<Self>) {
        let cut = self.choice(self.frame.model.read(cx));
        (self.choosing, self.aside) = (None, None);
        self.picker.reset();
        self.frame.model.update(cx, |m, cx| start(m, cut, cx));
        cx.notify();
    }
}

/// Where the keyboard moves `piece` by `by` units: one from the tray first
/// to the middle of the table. `None`: it is placed, or no piece of this
/// puzzle.
fn nudged(g: &Game, piece: usize, by: (i32, i32)) -> Option<(i32, i32)> {
    match g.place(piece)? {
        Place::Placed => None,
        Place::Table => {
            let c = g.centre(piece);
            Some((c.0 + by.0, c.1 + by.1))
        }
        Place::Tray => {
            // On the grid's half steps, so arrows reach any place.
            let home = g.home(piece);
            let middle = |cells: u8, h: i32| h.rem_euclid(STEP.0) + i32::from(cells) * CELL / 2 / STEP.0 * STEP.0;
            Some((middle(g.cols, home.0), middle(g.rows, home.1)))
        }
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
    About,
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
        "i" => Key::About,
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
        (self.hand, self.choosing, self.aside, self.selected, self.peek) = (None, None, None, None, false);
        self.finish_glide();
        self.picker.reset();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.choice_key(e, window, cx) {
            return;
        }
        let k = &e.keystroke;
        let Some(action) = key_action(&k.key, k.modifiers.control || k.modifiers.platform, k.modifiers.shift) else { return };
        let model = self.frame.model.clone();
        let m = model.read(cx);
        self.catch_up(m.epoch);
        let (playing, message, making, credited) = (self.playing(m), m.error.is_some(), m.making(), m.credit.is_some());
        let lies = |view: &Self, place: Place, cx: &gpui::App| view.selected.and_then(|p| view.frame.model.read(cx).game.as_ref()?.place(p)) == Some(place);
        match action {
            Key::New => {
                self.choose(cx);
                self.ring_at_start(cx);
            }
            Key::Escape if making => model.update(cx, |m, cx| m.cancel(cx)),
            // One card back.
            Key::Escape if self.aside.is_some() => {
                self.set_aside(None, cx);
                self.ring_at_start(cx);
            }
            Key::Escape if self.choosing.is_some() || message => self.choose(cx),
            Key::Escape if self.selected.take().is_some() => cx.notify(),
            Key::Escape if self.frame.release(window, cx) => {}
            Key::Escape => return,
            Key::About if self.aside == Some(Aside::About) => self.set_aside(None, cx),
            Key::About => {
                if credited && !self.covered(self.frame.model.read(cx)) {
                    self.set_aside(Some(Aside::About), cx);
                    self.ring_at_start(cx);
                }
            }
            _ if !playing => {}
            Key::Next(by) => self.select(by, cx),
            Key::Move(x, y) => {
                // In the tray the arrows walk along it.
                match lies(self, Place::Tray, cx) {
                    true if x != 0 => {
                        let by = self.stage.get().map_or(1, |s| s.forward(x.signum() as f32) as isize * s.lines as isize);
                        self.select(by, cx);
                    }
                    true if y > 0 => {}
                    _ => self.nudge((x, y), cx),
                }
            }
            Key::Put => {
                if lies(self, Place::Table, cx) { self.select(1, cx) } else { self.nudge((0, 0), cx) }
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
            let scroll = self.resting(&stage);
            for (i, p) in self.shown.iter().enumerate().skip(stage.passed(self.scroll) * stage.lines).take(stage.slots * stage.lines) {
                let p = usize::from(*p);
                if held_group == Some(g.pieces[p].group) {
                    continue;
                }
                let middle = stage.slot(i, scroll);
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
        let need = model.read(cx).game.as_ref().map_or(0, |g| layout.cell(g.cols, g.rows, scale));
        let on = self.on;
        // The last frames of a closing surface make do with what is there.
        if !model.read(cx).needed_at(id, need) && Open::now(cx).shows(on) {
            model.update(cx, |m, cx| m.need(id, need, on, cx));
        }
        let m = model.read(cx);
        self.catch_up(m.epoch);
        self.let_go_if_covered(cx);
        self.forget_choice(cx);
        self.shown.clear();
        let stage = m.game.as_ref().map(|g| {
            self.shown.extend(g.tray.iter().filter(|p| !self.edges || g.is_edge(usize::from(**p))));
            let origin = self.stage.get().map_or_else(Point::default, |s| s.table.origin);
            Stage::of((g.cols, g.rows), layout, Bounds { origin, size: size(px(layout.inner), px(layout.stage_h())) }, scale, crate::bidi::rtl())
        });
        self.stage.set(stage);
        self.scroll_by(0.0);
        if self.step_glide(Instant::now()) || model.read(cx).revealed(Instant::now()) < 1.0 {
            window.request_animation_frame();
        }
        let palette = crate::glass::surface_palette(window, cx);
        let m = model.read(cx);
        let look = Look { p: &palette, accent: m.settings.accent.color(&palette), u: layout.u };
        let cell = if m.game.is_some() { need as f32 / scale } else { f32::MAX };
        let body = match &m.game {
            None if !m.loaded() => look.message(t("Preparing…")),
            None => div().relative().flex_1().child(look.cover(self.over(m, look, cx), &self.frame.focus, &self.picker)).into_any_element(),
            // A card has little room: the choices take the tools' too.
            Some(g) if !self.frame.is_panel() && (self.choosing.is_some() || m.error.is_some() || m.missing) => {
                let h = layout.stage_h() + look.s(GAP + TOOLS_H);
                let over = div().relative().flex_none().w(px(layout.inner)).h(px(h)).child(look.cover(self.over(m, look, cx), &self.frame.focus, &self.picker));
                div().flex().flex_col().gap(look.px(GAP)).child(self.header(m, g, look, cx)).child(over).into_any_element()
            }
            Some(g) => div().flex().flex_col().gap(look.px(GAP)).child(self.header(m, g, look, cx)).child(self.table(m, g, layout, look, cx)).child(self.tools(m, g, look, cx)).into_any_element(),
        };
        self.frame.wrap(body, card, cell, look, style, cx).into_any_element()
    }
}

impl JigsawView {
    fn header(&self, m: &Jigsaw, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let placed = crate::bidi::ltr_isolate(&format!("{} / {}", g.placed(), g.len()));
        let name = if g.won() { t("Solved!") } else { t("Picture puzzle") };
        // Under the name, what leads to whose photo it is.
        let photo = div().row().items_center().gap(look.px(tokens::XS)).child(crate::icons::icon("info", look.s(ABOUT_ICON), look.quiet_on(look.p.surface_container))).child(t("Photo"));
        look.header()
            .map(|el| match m.credit {
                None => el.child(look.title(name, match m.copy { Some(_) if m.wallpaper => t("My wallpaper"), Some(_) => t("Your picture"), None => t("Built-in picture") })),
                Some(_) => el.child(
                    look.title(name, photo).id(("jigsaw", ID_ABOUT)).cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        let next = (this.aside != Some(Aside::About)).then_some(Aside::About);
                        this.choosing = None;
                        this.set_aside(next, cx);
                    })),
                ),
            })
            .child(look.value(t("Pieces"), placed, false))
            .when(m.settings.timer, |el| el.child(look.value(t("Time"), format_ms(m.clock.elapsed_ms(Instant::now())), g.won() && m.new_best)))
            .into_any_element()
    }

    fn table(&self, m: &Jigsaw, g: &Game, layout: Layout, look: Look, cx: &Context<Self>) -> AnyElement {
        let p = look.p;
        // Nothing shows through the card over the table.
        let covered = self.covered(m);
        let over = covered.then(|| look.cover(self.over(m, look, cx), &self.frame.focus, &self.picker));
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
        // Solved, the picture shows whole, over its pieces while it fades in.
        let whole = m.whole.as_ref().filter(|_| !covered).map(|whole| {
            let (view, image, grid) = (view.clone(), whole.image.clone(), (g.cols, g.rows));
            let picture = canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    if let Some(stage) = view.read(cx).stage.get() {
                        let bounds = Bounds { origin: stage.frame, size: size(px(stage.cell * f32::from(grid.0)), px(stage.cell * f32::from(grid.1))) };
                        let _ = window.paint_image(bounds, bounds, Corners::default(), image.clone(), 0, false);
                    }
                },
            );
            div().absolute().inset_0().opacity(m.revealed(Instant::now())).child(picture.size_full())
        });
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
            let more = self.stage.get().is_some_and(|s| if way < 0.0 { s.passed(self.scroll) > 0 } else { s.passed(self.scroll) < s.passed(s.scroll_max(self.shown.len())) });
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
            .children(whole)
            .when(!covered, |el| el.child(page(ID_BACK, "chevron-left", -1.0)).child(page(ID_FORTH, "chevron-right", 1.0)))
            .when(m.sheet.is_none() && m.whole.is_none() && !covered, |el| {
                el.child(div().absolute().left_0().top_0().w_full().h(px(layout.table_h)).flex().items_center().justify_center().child(look.line(t("Preparing…"))))
            })
            .when_some(m.instead.filter(|_| !covered), |el, instead| {
                // In the way of nothing: it goes with the first move.
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w_full()
                        .p(look.px(tokens::SM))
                        .flex()
                        .justify_center()
                        .child(div().max_w_full().px(look.px(PAD)).py(look.px(tokens::XS)).rounded(look.px(BOARD_RADIUS)).bg(crate::glass::opaque(p.surface_container, p).hsla()).child(look.line(instead.message()))),
                )
            })
            .when(g.won() && !covered, |el| el.child(self.finished(m, layout, tray_top, look, cx)))
            .children(over)
            .scrolls_by_touch(!covered)
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                if let Some(s) = this.stage.get().filter(|s| s.tray.contains(&e.position) && !this.covered(this.frame.model.read(cx))) {
                    let d = e.delta.pixel_delta(window.line_height());
                    // At either end of the tray the wheel goes on to what
                    // lies behind: a sidebar scrolls past the card.
                    if this.scroll_by(-if d.x.abs() > d.y.abs() { s.forward(d.x.into()) } else { f32::from(d.y) }) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.press(e.position, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.frame.touched(cx);
                    let model = this.frame.model.clone();
                    let m = model.read(cx);
                    this.catch_up(m.epoch);
                    if let Some((piece, _)) = this.piece_at(e.position, m).filter(|_| !this.covered(m)) {
                        model.update(cx, |m, cx| m.turn(piece, cx));
                    }
                }),
            )
            .into_any_element()
    }

    /// The message in the empty tray once the picture is whole.
    fn finished(&self, m: &Jigsaw, layout: Layout, top: f32, look: Look, cx: &Context<Self>) -> gpui::Div {
        let best = m.records().best_ms;
        let line = if m.new_best { Some(t("Your best time yet").to_string()) } else { (best > 0).then(|| tf("Best: {time}", &[("time", &format_ms(best))])) };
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
                    .children(line.map(|line| look.line(line).text_start())),
            )
            .child(self.offer(look.chip(("jigsaw", ID_NEW + ID_FORTH), t("New game"), true), Choice::New, look, cx))
    }

    fn tools(&self, m: &Jigsaw, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let playing = self.playing(m);
        look.tools()
            .when(m.settings.undo, |el| {
                el.child(look.tool(("jigsaw", ID_UNDO), "undo", t("Undo"), playing && m.can_undo(), false, cx.listener(|this, _, _, cx| {
                    this.finish_glide();
                    this.frame.model.update(cx, |m, cx| m.undo(cx));
                })))
            })
            .when(g.turned, |el| {
                el.child(look.tool(("jigsaw", ID_TURN), "redo", t("Turn"), playing && self.selected.is_some(), false, cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.selected {
                        this.frame.model.update(cx, |m, cx| m.turn(p, cx));
                    }
                })))
            })
            .child(look.tool(("jigsaw", ID_EDGES), "crop", t("Edges"), playing, self.edges, cx.listener(|this, _, _, cx| {
                this.edges = !this.edges;
                this.scroll = 0.0;
                cx.notify();
            })))
            .child(look.tool(("jigsaw", ID_GHOST), "image", t("Guide"), playing, m.ghost, cx.listener(|this, _, _, cx| this.frame.model.update(cx, |m, cx| m.toggle_ghost(cx)))))
            // Held down: the finished picture.
            .child(look.tool(("jigsaw", ID_PEEK), "eye", t("Peek"), playing, self.peek, |_, _, _| {}).when(playing, |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.peek = true;
                        cx.notify();
                    }),
                )
            }))
            // A card, or a row with Turn in it, has no room for the longer words.
            .child(look.tool(("jigsaw", ID_NEW), "refresh", if g.turned || !self.frame.is_panel() { t("New") } else { t("New game") }, true, self.choosing.is_some() || m.error.is_some(), cx.listener(|this, _, _, cx| this.choose(cx))))
            .into_any_element()
    }

    /// The card over the table: a photo or a puzzle on its way, the choices,
    /// or whose photo it is.
    fn over(&self, m: &Jigsaw, look: Look, cx: &Context<Self>) -> gpui::Div {
        match self.card(m) {
            Card::Subjects => self.subjects(m, look, cx),
            Card::About => self.about(m, look, cx),
            Card::New => self.chooser(m, look, cx),
            Card::Making => {
                let over = if m.fetching() { look.over(t("Looking for a photo…")).child(look.line(t("On Wikimedia Commons"))) } else { look.over(t("Preparing…")) };
                over.child(self.offer(look.chip(("jigsaw", ID_CANCEL), t("Cancel"), false), Choice::Cancel, look, cx))
            }
        }
    }

    fn set_aside(&mut self, aside: Option<Aside>, cx: &mut Context<Self>) {
        self.aside = aside;
        self.picker.reset();
        cx.notify();
    }

    /// What an online photo is to show: picking a subject starts the puzzle.
    fn subjects(&self, m: &Jigsaw, look: Look, cx: &Context<Self>) -> gpui::Div {
        let now = m.subject();
        let subjects = Subject::ALL.into_iter().enumerate().map(|(i, s)| self.offer(look.chip(("jigsaw-subject", i), mandara_i18n::tr(s.name()), s == now), Choice::Subject(s), look, cx));
        look.over(t("Online photo"))
            .child(look.line(t("What should it show?")))
            .child(look.chips(subjects))
            .child(self.offer_words(look.quiet(("jigsaw", ID_BACK_TO), t("Back")), Choice::Back, look, cx))
    }

    /// Whose photo the puzzle shows, and the way to its page.
    fn about(&self, m: &Jigsaw, look: Look, cx: &Context<Self>) -> gpui::Div {
        let Some(credit) = &m.credit else { return look.over(t("Online photo")) };
        look.over(own_direction(&credit.title))
            .child(look.line(tf("Photo by {author}", &[("author", &own_direction(&credit.author))])).text_color(look.p.on_surface.hsla()))
            .child(look.line(tf("Licence: {licence}", &[("licence", &crate::bidi::ltr_isolate(&credit.licence))])))
            .child(look.line(t("Cropped to fit the pieces")))
            .when(credit.link().is_some(), |el| el.child(self.offer(look.lead(("jigsaw", ID_PAGE), t("Open its page")), Choice::Page, look, cx)))
            .child(self.offer_words(look.quiet(("jigsaw", ID_CANCEL), t("Keep playing")), Choice::Close, look, cx))
    }

    /// How many pieces, turned or not, and which picture: picking one
    /// starts the puzzle.
    fn chooser(&self, m: &Jigsaw, look: Look, cx: &Context<Self>) -> gpui::Div {
        let cut = self.choice(m);
        let counts = COUNTS.iter().enumerate().map(|(i, n)| self.offer(look.chip(("jigsaw-count", i), n.to_string(), i == usize::from(cut.count)), Choice::Count(i as u8), look, cx));
        let turned = self.offer(look.chip(("jigsaw", ID_TURNED), t("Turned pieces"), cut.turned), Choice::Turned, look, cx);
        let pictures = pictures(m).map(|c| {
            let chip = match c {
                Choice::Same => look.chip(("jigsaw", ID_SAME), t("Same picture"), false),
                Choice::Another => look.chip(("jigsaw", ID_ANOTHER), t("Another photo"), false),
                Choice::Online => look.lead(("jigsaw", ID_ONLINE), t("Online photo")),
                Choice::Wallpaper => look.chip(("jigsaw", ID_WALLPAPER), t("My wallpaper"), false),
                Choice::Builtin => look.chip(("jigsaw", ID_BUILTIN), t("Built-in picture"), false),
                _ => look.chip(("jigsaw", ID_PICK), t("Choose a picture"), false),
            };
            self.offer(chip, c, look, cx)
        });
        let title = m.error.clone().unwrap_or_else(|| if m.missing { t("The puzzle's picture is gone") } else { t("New game") }.into());
        look.over(title)
            .child(look.line(t("Pieces")))
            .child(look.chips(counts.chain([turned])))
            .child(look.line(t("Picture")))
            .child(look.chips(pictures))
            .when(m.game.is_some() && !m.missing, |el| el.child(self.offer_words(look.quiet(("jigsaw", ID_CANCEL), t("Keep playing")), Choice::Keep, look, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::testing::{Shown, in_shell};
    use super::*;

    #[test]
    fn a_covered_table_lets_go_of_the_piece_and_its_tools_are_off() {
        in_shell(async |cx| {
            let model = cx.update(Jigsaw::create);
            let mut card = Shown::new(&cx, |window, cx| JigsawView::new(model.clone(), Surface::Sidebar, window, cx));
            card.key("n");
            assert!(card.view(|v, _| v.choosing.is_none()), "its save is still to come");
            let cut = Cut { count: 0, turned: true, picked: true };
            model.update(&mut cx.clone(), |m, cx| {
                m.loaded = true;
                m.start(super::super::picture::Source::Builtin, cut, cx);
            });
            while model.read_with(&cx, |m, _| m.making()) {
                cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
            }
            let moves = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.game.as_ref().unwrap().moves);
            card.key("shift");
            let (from, to) = card.view(|v, _| {
                let s = v.stage.get().unwrap();
                (s.slot(0, v.resting(&s)), s.table.center())
            });
            for covered in [true, false] {
                card.press(from);
                card.drag(point(from.x, from.y - px(20.0)));
                assert!(card.view(|v, _| v.hand.is_some()));
                if covered {
                    // The table is still drawn under these.
                    card.view(|v, cx| v.set_aside(Some(Aside::Subjects), cx));
                }
                card.drag(to);
                card.lift(to);
                assert_eq!(moves(&cx), u32::from(!covered));
                card.view(|v, cx| v.set_aside(None, cx));
            }
            // The subjects lie over the table only: the tools are still there.
            let tools = card.view(|v, _| f32::from(v.stage.get().unwrap().tray.bottom()) + 4.0);
            for covered in [true, false] {
                let mut seen = std::collections::BTreeSet::new();
                card.click_all_over(tools..Shown::<JigsawView>::SIZE.1, |v, cx| {
                    seen.insert((v.frame.model.read(cx).game.as_ref().unwrap().moves, v.edges));
                    (v.choosing, v.aside, v.selected) = (None, covered.then_some(Aside::Subjects), Some(0));
                });
                assert!(if covered { seen.len() == 1 } else { seen.len() > 2 }, "{covered}: {seen:?}");
            }
        });
    }

    #[test]
    fn a_new_puzzle_is_chosen_with_the_keyboard() {
        in_shell(async |cx| {
            let model = cx.update(Jigsaw::create);
            let mut card = Shown::new(&cx, |window, cx| JigsawView::new(model.clone(), Surface::Sidebar, window, cx));
            let made = async |cx: &gpui::AsyncApp| {
                while model.read_with(cx, |m, _| m.making()) {
                    cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
                }
            };
            model.update(&mut cx.clone(), |m, cx| {
                m.loaded = true;
                m.start(Source::Builtin, Cut { count: 0, turned: false, picked: true }, cx);
            });
            made(&cx).await;
            let at = |card: &mut Shown<JigsawView>| card.view(|v, _| v.picker.at());
            let go = |card: &mut Shown<JigsawView>, to: Choice| {
                for _ in 0..COUNTS.len() + 12 {
                    if card.view(|v, _| v.picker.at()) == Some(to) {
                        return;
                    }
                    card.key("right");
                }
                panic!("{to:?} is not on the card");
            };
            // N and Escape put the choices away, a card at a time.
            card.key("n");
            let start = at(&mut card);
            assert!(matches!(start, Some(Choice::Count(_))));
            card.key("n");
            assert!(card.view(|v, _| v.choosing.is_none()) && at(&mut card).is_none());
            card.key("n");
            go(&mut card, Choice::Online);
            card.key("enter");
            assert_eq!(card.view(|v, cx| (v.aside, v.picker.at() == Some(Choice::Subject(v.frame.model.read(cx).subject())))), (Some(Aside::Subjects), true));
            card.key("escape");
            assert!(card.view(|v, _| v.aside.is_none() && v.choosing.is_some()) && at(&mut card) == start);
            card.key("escape");
            assert!(card.view(|v, _| v.choosing.is_none() && v.selected.is_none()));
            // How many pieces and whether they are turned, then the picture:
            // the ring stays where it is until that.
            card.key("n");
            for choice in [Choice::Count(1), Choice::Turned] {
                go(&mut card, choice);
                card.key("space");
                assert_eq!(at(&mut card), Some(choice));
            }
            go(&mut card, Choice::Same);
            card.key("enter");
            assert_eq!(card.view(|v, _| (v.choosing.is_none(), v.picker.at())), (true, None));
            made(&cx).await;
            assert_eq!(model.read_with(&cx, |m, _| m.game.as_ref().map(|g| (g.turned, count_near(g.len())))), Some((true, 1)));
            // Solved, Enter leads on to the choices.
            model.update(&mut cx.clone(), |m, _| {
                let g = m.game.as_mut().unwrap();
                (0..g.len()).for_each(|p| while g.pieces[p].turn != 0 { g.turn(p); });
                (0..g.len()).for_each(|p| { g.put(p, g.home(p)); });
                assert!(g.won());
            });
            card.key("enter");
            assert!(card.view(|v, _| v.choosing.is_some()) && matches!(at(&mut card), Some(Choice::Count(_))));
        });
    }

    /// Which of [`COUNTS`] a puzzle of `n` pieces is closest to.
    fn count_near(n: usize) -> usize {
        (0..COUNTS.len()).min_by_key(|i| (COUNTS[*i] as usize).abs_diff(n)).unwrap()
    }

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
                    // A knob's tip, askew, reaches a little further.
                    let small = s.cell * s.shrink * (1.0 + 2.0 * REACH + ASKEW * 0.4);
                    assert!(small < s.pitch.0 && small < s.pitch.1, "{count} at {aspect}: neighbours in the tray never touch");
                    let filled = (s.pitch.0 * s.slots as f32, s.pitch.1 * s.lines as f32);
                    assert!((filled.0 - f32::from(s.tray.size.width)).abs() < 0.1 && (filled.1 - f32::from(s.tray.size.height)).abs() < 0.1, "{count} at {aspect}: whole slots only");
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
            for scroll in [0.0, s.pitch.0 * 2.0] {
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
        // However far it is scrolled, the first slot on show is whole; at
        // the end the last piece is on show.
        assert_eq!([0.0, 0.4, 0.6, 2.0].map(|k| s.passed(k * s.pitch.0)), [0, 0, 1, 2]);
        assert_eq!(s.passed(s.scroll_max(294)) + s.slots, 294usize.div_ceil(s.lines));
        assert_eq!(s.units(s.at((1500, -250))), (1500, -250));
    }

    /// The keyboard's piece of a large puzzle, after a small one took its
    /// place.
    #[test]
    fn the_keyboard_moves_only_pieces_of_this_puzzle() {
        let mut g = Game::new(0, (4, 3), 1, false);
        assert_eq!(nudged(&g, 299, (500, 0)), None);
        let first = nudged(&g, 5, (500, 0)).unwrap();
        assert!(g.table().0.0 < first.0 && first.0 < g.table().0.1);
        g.put(5, (3000, 100));
        assert_eq!(nudged(&g, 5, (500, 100)), Some((3500, 200)));
        g.put(5, g.home(5));
        assert_eq!(nudged(&g, 5, (500, 0)), None, "placed for good");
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
