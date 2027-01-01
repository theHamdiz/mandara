//! The minefield: one view for the bar's panel, the sidebar card and the
//! desktop widget.
//!
//! The field is one canvas: a rounded quad per cell, eight shaped digits
//! and two glyphs, drawn when something changes and never while idle. The
//! panel takes the size the level needs; a narrow card turns a wide field
//! on its side so its cells stay large enough to hit.
//!
//! Left click opens (on a number with its flags: the rest around it), right
//! click flags, a middle click opens around a number; a finger taps to open
//! and holds to flag. Arrows move a cursor, Enter or Space open, F flags, M
//! switches flag mode, U takes a losing click back, N starts a new game: the
//! arrows and Enter pick its level.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, Entity, Font, FontWeight, HitboxBehavior, Hsla, InteractiveElement, IntoElement, KeyDownEvent, LongPressEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Size, StatefulInteractiveElement, Styled, TextAlign, TextRun, TouchPhase, TransformationMatrix, Window,
    canvas, div, fill, point, prelude::FluentBuilder as _, px, size,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_theme::{Color, MandaraPalette};

use super::super::chrome::{Frame, GAP, GameView, HEADER_H, Look, PAD, TOOLS_H, is_press, no_bounds, track_bounds};
use super::super::clock::format_ms;
use super::super::picker::{Choices, Choosing, Picker};
use super::board::{Face, Game, Level, MAX_CELLS, State};
use super::model::Mines;
use crate::bidi::Bidi as _;
use crate::games::sudoku::view::Surface;
use crate::kit::tokens;

/// The card's width at scale 1.
pub const REF_W: f32 = 340.0;
const INNER_W: f32 = REF_W - 2.0 * PAD;
/// Largest cell, and the most room a field takes in the panel.
const MAX_CELL: f32 = 34.0;
const MAX_FIELD: (f32, f32) = (760.0, 560.0);
/// The most height a field takes in a card of the reference width: just
/// enough for an Expert field on its side.
const MAX_CARD_FIELD: f32 = 580.0;
/// A card turns a wide field on its side when its cells would be smaller.
const TURN_BELOW: f32 = 18.0;
/// Shares of a cell: the line between cells, corners, digits and glyphs.
const LINE_FRAC: f32 = 0.06;
const RADIUS_FRAC: f32 = 0.18;
const DIGIT_FRAC: f32 = 0.6;
const GLYPH_FRAC: f32 = 0.62;
const FIELD_RADIUS: f32 = 10.0;
const FIELD_PAD: f32 = 4.0;
/// How closed cells stand off the field, and under the pointer.
const CLOSED_ALPHA: f32 = 0.12;
const HOVER_ALPHA: f32 = 0.2;
const BLAST_ALPHA: f32 = 0.55;
const RING_PX: f32 = 2.0;
/// Colours of the numbers 1 to 8: hues that tell them apart.
const NUMBER_HUES: [f32; 8] = [255.0, 150.0, 25.0, 295.0, 55.0, 200.0, 340.0, 95.0];
const NUMBER_CHROMA: f32 = 0.15;
const NUMBER_L: (f32, f32) = (0.8, 0.48);
const NUMBER_CONTRAST: f32 = 4.5;
/// Element-id slots.
const ID_CANCEL: usize = 0;
const ID_AGAIN: usize = 1;
const ID_UNDO: usize = 2;
const ID_NEW: usize = 3;
const ID_FLAG: usize = 4;

/// How a field of cells is laid out in a card.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Layout {
    pub cols: usize,
    pub rows: usize,
    pub cell: f32,
    /// Drawn on its side: columns are the field's rows.
    pub turned: bool,
}

impl Layout {
    /// In the panel: cells as large as fit, up to [`MAX_CELL`].
    pub fn panel((w, h): (u8, u8)) -> Self {
        let cell = MAX_CELL.min((MAX_FIELD.0 / f32::from(w)).floor()).min((MAX_FIELD.1 / f32::from(h)).floor());
        Self { cols: w.into(), rows: h.into(), cell, turned: false }
    }

    /// In a card with `room` px across, at width scale `u`: cells as large
    /// as fit across, unless that makes them huge or the card too tall.
    pub fn card((w, h): (u8, u8), room: f32, u: f32) -> Self {
        let turned = w > h && room / f32::from(w) < TURN_BELOW;
        let (cols, rows) = if turned { (h, w) } else { (w, h) };
        Self { cols: cols.into(), rows: rows.into(), cell: (room / f32::from(cols)).min(MAX_CELL * u).min(MAX_CARD_FIELD * u / f32::from(rows)), turned }
    }

    pub fn field(&self) -> (f32, f32) {
        (self.cols as f32 * self.cell, self.rows as f32 * self.cell)
    }

    /// The game's cell at a drawn column and row.
    pub fn cell_at(&self, col: usize, row: usize) -> usize {
        if self.turned { col * self.rows + row } else { row * self.cols + col }
    }

    /// Where a game's cell is drawn.
    pub fn place(&self, cell: usize) -> (usize, usize) {
        if self.turned { (cell / self.rows, cell % self.rows) } else { (cell % self.cols, cell / self.cols) }
    }
}

/// Height of a card around a field `field` px tall.
fn card_height(field: f32, u: f32) -> f32 {
    (2.0 * PAD + HEADER_H + TOOLS_H + 2.0 * GAP + 2.0 * FIELD_PAD) * u + field
}

/// The panel's size for a field.
pub fn panel_size(field: (u8, u8)) -> (f32, f32) {
    let (w, h) = Layout::panel(field).field();
    (REF_W.max(w + 2.0 * (PAD + FIELD_PAD)), card_height(h, 1.0))
}

/// How wide a cell of a field is in a card at width scale `u`.
#[cfg(test)]
pub(in crate::games) fn card_cell(field: (u8, u8), u: f32) -> f32 {
    Layout::card(field, (INNER_W - 2.0 * FIELD_PAD) * u, u).cell
}

fn set_panel(cell: &Cell<Size<Pixels>>, field: (u8, u8)) {
    let (w, h) = panel_size(field);
    cell.set(size(px(w), px(h)));
}

/// A card's size at `width` px for a field.
pub fn card_size(field: (u8, u8), width: f32) -> (f32, f32) {
    let u = width / REF_W;
    (width, card_height(Layout::card(field, (INNER_W - 2.0 * FIELD_PAD) * u, u).field().1, u))
}

pub fn level_name(level: Level) -> SharedString {
    match level {
        Level::Beginner => t("Beginner"),
        Level::Intermediate => t("Intermediate"),
        Level::Expert => t("Expert"),
        Level::Custom => t("Custom"),
    }
    .into()
}

pub struct MinesView {
    frame: Frame<Mines>,
    /// The panel's size, which follows the level.
    panel: Option<Rc<Cell<Size<Pixels>>>>,
    field: Rc<Cell<Bounds<Pixels>>>,
    layout: Layout,
    hover: Option<usize>,
    pressed: Option<usize>,
    /// The keyboard's cell, once an arrow key asked for it.
    cursor: Option<usize>,
    choosing: bool,
    picker: Picker<Choice>,
    /// The game the cells above belong to.
    dealt: u64,
}

/// What the card for a new game offers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Level(Level),
    Keep,
}

impl Choosing for MinesView {
    type Choice = Choice;

    fn picker(&self) -> &Picker<Choice> {
        &self.picker
    }

    fn choices(&self, cx: &App) -> Option<Choices<Choice>> {
        let g = self.frame.model.read(cx).game.as_ref().filter(|_| self.choosing)?;
        Some(Choices { all: Level::ALL.into_iter().map(Choice::Level).chain([Choice::Keep]).collect(), main: Some(Choice::Level(g.level)) })
    }

    fn take(&mut self, choice: Choice, _: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Level(level) => self.start(|m, cx| m.new_game(Some(level), None, cx), cx),
            Choice::Keep => self.choose(false, cx),
        }
    }
}

impl MinesView {
    pub fn new(model: Entity<Mines>, surface: Surface, panel: Option<Rc<Cell<Size<Pixels>>>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Some(size) = panel.clone() {
            // The panel reads its size before this view draws: set it as the
            // field changes, or it would follow a frame late.
            cx.observe(&model, move |_, m, cx| {
                if let Some(g) = &m.read(cx).game {
                    set_panel(&size, (g.shape.w, g.shape.h));
                }
            })
            .detach();
        }
        Self { frame: Frame::new(model, surface, window, cx), panel, field: no_bounds(), layout: Layout::panel((9, 9)), hover: None, pressed: None, cursor: None, choosing: false, picker: Picker::default(), dealt: 0 }
    }

    /// The game's cell under a window position.
    fn cell_at(&self, at: Point<Pixels>) -> Option<usize> {
        let b = self.field.get();
        let part = |v: Pixels, n: usize| ((f32::from(v) / self.layout.cell) as usize).min(n - 1);
        b.contains(&at).then(|| self.layout.cell_at(part(at.x - b.origin.x, self.layout.cols), part(at.y - b.origin.y, self.layout.rows)))
    }

    /// Lets go of the cells of another field than the one there is: a
    /// command may have dealt a new one since.
    fn catch_up(&mut self, cx: &App) {
        let dealt = self.frame.model.read(cx).dealt();
        if std::mem::replace(&mut self.dealt, dealt) != dealt {
            (self.hover, self.pressed, self.cursor) = (None, None, None);
        }
    }

    fn act(&mut self, act: impl FnOnce(&mut Mines, &mut Context<Mines>) -> bool, cx: &mut Context<Self>) {
        self.frame.model.update(cx, |m, cx| act(m, cx));
    }

    /// Opens the choices for a new game, or puts them away.
    fn choose(&mut self, choosing: bool, cx: &mut Context<Self>) {
        // What the pointer had begun on the field is over.
        (self.choosing, self.pressed) = (choosing, None);
        self.picker.reset();
        cx.notify();
    }

    /// Starts a new game with `deal`.
    fn start(&mut self, deal: impl FnOnce(&mut Mines, &mut Context<Mines>), cx: &mut Context<Self>) {
        self.choose(false, cx);
        (self.cursor, self.hover) = (None, None);
        self.frame.model.update(cx, deal);
    }

    fn step(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        let l = self.layout;
        self.cursor = Some(match self.cursor {
            None => l.cell_at(l.cols / 2, l.rows / 2),
            Some(c) => {
                let (col, row) = l.place(c);
                let go = |v: usize, d: i32, n: usize| (v as i32 + d).clamp(0, n as i32 - 1) as usize;
                l.cell_at(go(col, dx, l.cols), go(row, dy, l.rows))
            }
        });
        cx.notify();
    }
}

/// What a key does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Step(i32, i32),
    Open,
    Flag,
    FlagMode,
    Undo,
    New,
    Escape,
}

pub fn key_action(key: &str, command: bool) -> Option<Key> {
    if command {
        return (key == "z").then_some(Key::Undo);
    }
    Some(match key {
        "left" | "a" => Key::Step(-1, 0),
        "right" | "d" => Key::Step(1, 0),
        "up" | "w" => Key::Step(0, -1),
        "down" | "s" => Key::Step(0, 1),
        "f" => Key::Flag,
        "m" => Key::FlagMode,
        "u" | "backspace" => Key::Undo,
        "n" => Key::New,
        "escape" => Key::Escape,
        k if is_press(k) => Key::Open,
        _ => return None,
    })
}

impl GameView for MinesView {
    type Model = Mines;

    fn frame(&mut self) -> &mut Frame<Mines> {
        &mut self.frame
    }

    fn closed(&mut self) {
        self.choosing = false;
        self.picker.reset();
        (self.cursor, self.hover, self.pressed) = (None, None, None);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.catch_up(cx);
        if self.choice_key(e, window, cx) {
            return;
        }
        let k = &e.keystroke;
        match key_action(&k.key, k.modifiers.control || k.modifiers.platform) {
            Some(Key::New) => {
                self.choose(!self.choosing, cx);
                self.ring_at_start(cx);
            }
            Some(Key::Escape) if self.choosing => self.choose(false, cx),
            Some(Key::Escape) if self.frame.release(window, cx) => {}
            Some(Key::Escape) | None => return,
            Some(_) if self.choosing => {}
            Some(Key::Step(dx, dy)) => self.step(dx, dy, cx),
            Some(Key::Open) => {
                // Enter after a finished game starts the next one.
                let over = self.frame.model.read(cx).game.as_ref().is_some_and(Game::over);
                match (over, self.cursor) {
                    (true, _) => self.start(Mines::next, cx),
                    (false, Some(c)) => self.act(|m, cx| m.click(c, cx), cx),
                    (false, None) => self.step(0, 0, cx),
                }
            }
            Some(Key::Flag) => match self.cursor {
                Some(c) => self.act(|m, cx| m.mark(c, cx), cx),
                None => self.step(0, 0, cx),
            },
            Some(Key::FlagMode) if self.frame.model.read(cx).game.as_ref().is_some_and(Game::over) => {}
            Some(Key::FlagMode) => self.frame.model.update(cx, |m, cx| m.toggle_flag_mode(cx)),
            Some(Key::Undo) => self.act(Mines::undo, cx),
        }
        cx.stop_propagation();
    }
}

/// Everything the canvas needs, taken from the model before painting.
struct Painting {
    layout: Layout,
    faces: [Face; MAX_CELLS],
    hover: Option<usize>,
    pressed: Option<usize>,
    cursor: Option<usize>,
    closed: Hsla,
    lit: Hsla,
    accent: Hsla,
    flag: Hsla,
    ink: Hsla,
    muted: Hsla,
    blast: Hsla,
    numbers: [Hsla; 8],
    font: Font,
}

impl Painting {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let l = self.layout;
        let text = px(l.cell * DIGIT_FRAC);
        let shape = |s: &'static str, color: Hsla, window: &Window| {
            let run = TextRun { len: s.len(), font: self.font.clone(), color, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(s.into(), text, &[run], None)
        };
        const DIGITS: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
        let digits: [ShapedLine; 8] = std::array::from_fn(|i| shape(DIGITS[i], self.numbers[i], window));
        let ask = shape("?", self.ink, window);
        let line = (l.cell * LINE_FRAC).max(1.0) / 2.0;
        let radius = px(l.cell * RADIUS_FRAC);
        let centred = |line: &ShapedLine, at: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let _ = line.paint(point(at.origin.x + (at.size.width - line.width) / 2.0, at.origin.y), at.size.height, TextAlign::Left, None, window, cx);
        };
        for row in 0..l.rows {
            for col in 0..l.cols {
                let cell = l.cell_at(col, row);
                let origin = bounds.origin + point(px(col as f32 * l.cell), px(row as f32 * l.cell));
                let square = Bounds { origin, size: size(px(l.cell), px(l.cell)) };
                let tile = square.dilate(px(-line));
                let face = self.faces[cell];
                let raised = matches!(face, Face::Closed | Face::Flag | Face::Ask | Face::WrongFlag);
                let sunk = self.pressed == Some(cell) && face == Face::Closed;
                if raised && !sunk {
                    window.paint_quad(fill(tile, if self.hover == Some(cell) { self.lit } else { self.closed }).corner_radii(radius));
                } else if face == Face::Blast {
                    window.paint_quad(fill(tile, self.blast).corner_radii(radius));
                }
                let glyph = |name: &'static str, color: Hsla, window: &mut Window, cx: &App| {
                    let at = mark_box(square, window.scale_factor());
                    let _ = window.paint_svg(at, name.into(), None, TransformationMatrix::unit(), color, cx);
                };
                match face {
                    Face::Open(n @ 1..=8) => centred(&digits[usize::from(n) - 1], square, window, cx),
                    Face::Open(_) | Face::Closed => {}
                    Face::Ask => centred(&ask, square, window, cx),
                    Face::Flag => glyph("icons/flag.svg", self.flag, window, cx),
                    Face::WrongFlag => glyph("icons/close.svg", self.flag, window, cx),
                    Face::Mine => glyph("icons/mine.svg", self.muted, window, cx),
                    Face::Blast => glyph("icons/mine.svg", self.ink, window, cx),
                }
                if self.cursor == Some(cell) {
                    window.paint_quad(gpui::quad(tile, radius, gpui::transparent_black(), px(RING_PX), self.accent, gpui::BorderStyle::Solid));
                }
            }
        }
    }
}

/// Where a flag or a mine goes in its cell, on whole screen pixels: placed
/// between them, the same drawing came out a pixel larger in some cells, and
/// small mines lost their spikes in the others.
fn mark_box(cell: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let side = (f32::from(cell.size.width) * GLYPH_FRAC * scale).round().max(1.0);
    let whole = |from: Pixels, len: Pixels| px(((f32::from(from) + f32::from(len) / 2.0) * scale - side / 2.0).round() / scale);
    Bounds { origin: point(whole(cell.origin.x, cell.size.width), whole(cell.origin.y, cell.size.height)), size: size(px(side / scale), px(side / scale)) }
}

/// The numbers' colours on the field.
pub fn number_colors(field: Color, p: &MandaraPalette) -> [Color; 8] {
    let l = if p.is_dark { NUMBER_L.0 } else { NUMBER_L.1 };
    NUMBER_HUES.map(|hue| mandara_theme::catalog::ensure_contrast(Color::oklch(l, NUMBER_CHROMA, hue), field, NUMBER_CONTRAST))
}

impl Render for MinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shape = self.frame.model.read(cx).game.as_ref().map(|g| (g.shape.w, g.shape.h)).unwrap_or_else(super::model::live_size);
        let (width, style) = self.frame.width(REF_W, cx);
        let (card, u) = if self.frame.is_panel() {
            self.layout = Layout::panel(shape);
            let card = panel_size(shape);
            if let Some(cell) = &self.panel {
                set_panel(cell, shape);
            }
            (card, 1.0)
        } else {
            let u = width / REF_W;
            self.layout = Layout::card(shape, (INNER_W - 2.0 * FIELD_PAD) * u, u);
            (card_size(shape, width), u)
        };
        if !self.frame.begin(card, window, cx) {
            return div().into_any_element();
        }
        self.catch_up(cx);
        self.forget_choice(cx);
        let palette = crate::glass::surface_palette(window, cx);
        let model = self.frame.model.clone();
        let m = model.read(cx);
        let look = Look { p: &palette, accent: m.settings.accent.color(&palette), u };
        let body = match &m.game {
            None => look.message(t("Loading…")),
            Some(g) => div().flex().flex_col().gap(look.px(GAP)).child(self.header(m, g, look)).child(self.field(m, g, look, cx)).child(self.tools(m, g, look, cx)).into_any_element(),
        };
        self.frame.wrap(body, card, self.layout.cell, look, style, cx).into_any_element()
    }
}

impl MinesView {
    fn header(&self, m: &Mines, g: &Game, look: Look) -> AnyElement {
        let title = match g.state {
            State::Won => t("Cleared!"),
            State::Lost(_) => t("A mine went off"),
            _ => t("Minesweeper"),
        };
        look.header()
            .child(look.title(title, level_name(g.level)))
            .child(look.value(t("Mines"), crate::bidi::ltr_isolate(&g.left().to_string()), false))
            .when(m.settings.timer, |el| el.child(look.value(t("Time"), format_ms(m.clock.elapsed_ms(Instant::now())), g.state == State::Won && m.new_best)))
            .into_any_element()
    }

    fn field(&self, m: &Mines, g: &Game, look: Look, cx: &Context<Self>) -> AnyElement {
        let p = look.p;
        let plate = crate::glass::opaque(p.surface_container_high, p);
        let (w, h) = self.layout.field();
        let mut faces = [Face::Closed; MAX_CELLS];
        for (c, face) in faces.iter_mut().enumerate().take(g.len()) {
            *face = g.face(c);
        }
        let mut font = gpui::font(crate::fonts::fonts(cx).ui.clone());
        font.weight = FontWeight::BOLD;
        let idle = g.over() || self.choosing;
        // Nothing shows through the card over the field.
        let painting = (!self.choosing).then(|| Painting {
            layout: self.layout,
            faces,
            hover: self.hover.filter(|_| !idle),
            pressed: m.laying.or(self.pressed).filter(|_| !idle),
            cursor: self.cursor.filter(|_| !idle),
            closed: plate.mix(p.on_surface, CLOSED_ALPHA).hsla(),
            lit: plate.mix(p.on_surface, HOVER_ALPHA).hsla(),
            accent: look.accent.hsla(),
            flag: mandara_theme::catalog::ensure_contrast(p.urgent_coral, plate, 3.0).hsla(),
            ink: p.on_surface.hsla(),
            muted: p.on_surface_variant.hsla(),
            // Laid over the plate: a mix would pass through other hues.
            blast: p.urgent_coral.with_alpha(BLAST_ALPHA).hsla(),
            numbers: number_colors(plate, p).map(|c| c.hsla()),
            font,
        });
        let view = cx.entity();
        let over = self.choosing.then(|| {
            let levels = Level::ALL.into_iter().map(|level| self.offer(look.chip(("mines-level", level as usize), level_name(level), level == g.level), Choice::Level(level), look, cx));
            let best = m.records().filter(|r| r.best_ms > 0).map(|r| tf("Best: {time}", &[("time", &format_ms(r.best_ms))]));
            look.over(t("New game"))
                .child(look.chips(levels))
                .children(best.map(|b| look.line(b)))
                .child(self.offer_words(look.quiet(("mines", ID_CANCEL), t("Keep playing")), Choice::Keep, look, cx))
        });
        let field = div()
            .id("mines-field")
            .relative()
            .w(px(w))
            .h(px(h))
            .when(!g.over(), |el| el.cursor_pointer())
            .child(track_bounds(self.field.clone()))
            .child(
                canvas(
                    |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        if let Some(painting) = &painting {
                            painting.paint(bounds, window, cx);
                        }
                        let (moved, held) = (view.downgrade(), view);
                        let over = hitbox.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = moved.update(cx, |this, cx| {
                                    this.catch_up(cx);
                                    let hover = over.is_hovered(window).then(|| this.cell_at(e.position)).flatten();
                                    if this.hover != hover {
                                        this.hover = hover;
                                        // A press that leaves its cell isn't a click.
                                        this.pressed = this.pressed.filter(|p| hover == Some(*p));
                                        cx.notify();
                                    }
                                });
                            }
                        });
                        // Holding a finger on a cell flags it.
                        window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && e.phase == TouchPhase::Started && hitbox.is_hovered(window) && !window.default_prevented() {
                                window.capture_long_press(&held);
                                window.prevent_default();
                                cx.stop_propagation();
                                held.update(cx, |this, cx| {
                                    this.frame.touched(cx);
                                    if let Some(c) = this.cell_at(e.start_position) {
                                        this.act(|m, cx| m.mark(c, cx), cx);
                                    }
                                });
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.catch_up(cx);
                    this.pressed = this.cell_at(e.position);
                    this.cursor = None;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    this.catch_up(cx);
                    if let Some(c) = this.pressed.take().filter(|c| this.cell_at(e.position) == Some(*c)) {
                        this.act(|m, cx| m.click(c, cx), cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.frame.touched(cx);
                    if let Some(c) = this.cell_at(e.position) {
                        this.act(|m, cx| m.mark(c, cx), cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.frame.touched(cx);
                    if let Some(c) = this.cell_at(e.position) {
                        this.act(|m, cx| m.chord(c, cx), cx);
                    }
                }),
            );
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(h + 2.0 * look.s(FIELD_PAD)))
            .flex()
            .justify_center()
            .child(div().p(look.px(FIELD_PAD)).rounded(look.px(FIELD_RADIUS)).when(!self.choosing, |el| el.bg(plate.hsla())).child(field))
            .when(m.preparing && !self.choosing, |el| {
                // A quiet word over the field while it is worked out.
                let word = div().px(look.px(PAD)).py(look.px(tokens::SM)).rounded_full().bg(crate::glass::opaque(p.surface_container, p).hsla()).child(look.line(t("Preparing…")));
                el.child(div().absolute().inset_0().flex().items_center().justify_center().child(word))
            })
            .children(over.map(|over| look.cover(over, &self.frame.focus, &self.picker)))
            .into_any_element()
    }

    fn tools(&self, m: &Mines, g: &Game, look: Look, cx: &Context<Self>) -> Div {
        if g.over() {
            let best = m.records().filter(|r| r.best_ms > 0);
            let line = match (g.state, best) {
                (State::Won, Some(_)) if m.new_best => t("Your best time yet").to_string(),
                (State::Won, _) if g.assisted => t("A click was taken back, so this time isn't a record").to_string(),
                (_, Some(r)) => tf("Best: {time}", &[("time", &format_ms(r.best_ms))]),
                _ => String::new(),
            };
            return look
                .tools()
                .gap(look.px(tokens::SM))
                .items_center()
                .child(div().flex_1().min_w(px(0.0)).child(look.line(line).text_start()))
                .when(m.can_undo() && !self.choosing, |el| el.child(look.chip(("mines", ID_UNDO), t("Undo"), false).on_click(cx.listener(|this, _, _, cx| this.act(Mines::undo, cx)))))
                .child(look.chip(("mines", ID_AGAIN), t("New game"), true).on_click(cx.listener(|this, _, _, cx| this.start(Mines::next, cx))));
        }
        look.tools()
            .child(look.tool(("mines", ID_FLAG), "flag", t("Flag mode"), !self.choosing, m.flag_mode, cx.listener(|this, _, _, cx| {
                this.frame.model.update(cx, |m, cx| m.toggle_flag_mode(cx));
            })))
            .child(look.tool(("mines", ID_NEW), "refresh", t("New game"), true, self.choosing, cx.listener(|this, _, _, cx| this.choose(!this.choosing, cx))))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::testing::{Shown, in_shell};
    use super::*;

    #[test]
    fn a_covered_field_takes_no_part_and_its_tools_are_off() {
        in_shell(async |cx| {
            let model = cx.update(Mines::create);
            let mut card = Shown::new(&cx, |window, cx| MinesView::new(model.clone(), Surface::Sidebar, None, window, cx));
            card.key("n");
            assert!(!card.view(|v, _| v.choosing), "its save is still to come");
            model.update(&mut cx.clone(), |m, cx| {
                m.loaded = true;
                m.settings.no_guess = false;
                m.new_game(Some(Level::Beginner), Some(1), cx);
            });
            card.key("shift");
            let at = card.view(|v, _| v.field.get().center());
            card.press(at);
            assert!(card.view(|v, _| v.pressed.is_some()));
            card.key("n");
            card.key("n");
            assert!(card.view(|v, _| v.pressed.is_none()));
            card.lift(at);
            assert!(model.read_with(&cx, |m, _| m.game.as_ref().is_some_and(|g| g.state == State::Fresh)));
            // Only the tools lie under the field.
            let tools = card.view(|v, _| f32::from(v.field.get().bottom()) + 4.0);
            let flags = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.flag_mode);
            let mut switched = 0;
            for choosing in [true, false] {
                switched = 0;
                let model = model.clone();
                card.click_all_over(tools..Shown::<MinesView>::SIZE.1, |v, cx| {
                    v.choosing = choosing;
                    model.update(cx, |m, _| switched += usize::from(std::mem::take(&mut m.flag_mode)));
                });
                switched += usize::from(flags(&cx));
                assert_eq!(switched > 0, !choosing);
            }
            assert!(switched > 0);
        });
    }

    /// A beginner's field that was read.
    fn dealt(cx: &gpui::AsyncApp) -> (Entity<Mines>, Shown<MinesView>) {
        let model = cx.update(Mines::create);
        let card = Shown::new(cx, |window, cx| MinesView::new(model.clone(), Surface::Sidebar, None, window, cx));
        model.update(&mut cx.clone(), |m, cx| {
            m.loaded = true;
            m.settings.no_guess = false;
            m.new_game(Some(Level::Beginner), Some(1), cx);
        });
        (model, card)
    }

    #[test]
    fn a_level_is_picked_with_the_keyboard() {
        in_shell(async |cx| {
            let (model, mut card) = dealt(&cx);
            let level = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.game.as_ref().unwrap().level);
            let at = |card: &mut Shown<MinesView>| card.view(|v, _| (v.choosing, v.picker.at()));
            card.key("n");
            assert_eq!(at(&mut card), (true, Some(Choice::Level(Level::Beginner))), "the ring is there at once");
            card.key("right");
            card.key("enter");
            assert_eq!((level(&cx), at(&mut card)), (Level::Intermediate, (false, None)));
            // Right to left, the next one is to the left.
            card.key("n");
            mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || card.key("left"));
            card.key("space");
            assert_eq!(level(&cx), Level::Expert);
            for close in ["n", "escape", "left"] {
                card.key("n");
                card.key("up");
                assert_eq!(at(&mut card), (true, Some(Choice::Level(Level::Intermediate))));
                if close == "left" {
                    card.key(close);
                    card.key(close);
                    assert_eq!(at(&mut card), (true, Some(Choice::Keep)));
                    card.key("enter");
                } else {
                    card.key(close);
                }
                assert_eq!((level(&cx), at(&mut card)), (Level::Expert, (false, None)), "{close}");
            }
            assert!(card.view(|v, _| v.cursor.is_none()), "nothing reached the field");
        });
    }

    /// A command deals a new field while the button is down.
    #[test]
    fn what_began_on_another_field_ends_with_it() {
        in_shell(async |cx| {
            let (model, mut card) = dealt(&cx);
            let deal = || {
                model.update(&mut cx.clone(), |m, cx| m.new_game(Some(Level::Beginner), Some(2), cx));
            };
            let state = || model.read_with(&cx, |m, _| m.game.as_ref().unwrap().state);
            card.key("shift");
            let at = card.view(|v, _| v.field.get().center());
            card.press(at);
            assert!(card.view(|v, _| v.pressed.is_some()));
            deal();
            // The lift may come before the next frame.
            card.view(|v, cx| {
                v.catch_up(cx);
                assert!(v.pressed.is_none());
            });
            card.lift(at);
            assert_eq!(state(), State::Fresh);
            card.key("right");
            assert!(card.view(|v, _| v.cursor.is_some()));
            deal();
            card.key("enter");
            assert_eq!(state(), State::Fresh, "the cursor was on the field before");
            card.click(at);
            assert_ne!(state(), State::Fresh);
        });
    }

    /// Every mine is drawn at one size, however the cells fall on the screen.
    #[test]
    fn marks_sit_on_whole_pixels_at_one_size() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for cell in [13.9, 14.3, 21.7, 28.0] {
                let boxes: Vec<_> = (0..30).map(|i| mark_box(Bounds { origin: point(px(i as f32 * cell + 0.4), px(9.6)), size: size(px(cell), px(cell)) }, scale)).collect();
                for b in &boxes {
                    let on = |v: Pixels| (f32::from(v) * scale - (f32::from(v) * scale).round()).abs() < 1e-2;
                    assert!(on(b.origin.x) && on(b.origin.y) && on(b.size.width), "{cell} at {scale}");
                    assert_eq!(b.size, boxes[0].size);
                }
            }
        }
    }

    #[test]
    fn every_level_fits_the_panel_with_cells_large_enough_to_hit() {
        for level in Level::ALL {
            let shape = level.shape().unwrap_or(super::super::board::Shape::custom(30, 24, 100));
            let l = Layout::panel((shape.w, shape.h));
            let (w, h) = panel_size((shape.w, shape.h));
            assert!(l.cell >= 23.0 && !l.turned, "{level:?}: {l:?}");
            assert!(w <= 800.0 && h <= 740.0, "{level:?}: {w} x {h}");
        }
    }

    #[test]
    fn a_cards_field_is_never_taller_than_a_screen_nor_wider_than_the_card() {
        for u in [0.8, 1.0, 1.5] {
            for w in 6..=30 {
                for h in 6..=24 {
                    let room = (INNER_W - 2.0 * FIELD_PAD) * u;
                    let l = Layout::card((w, h), room, u);
                    let (across, down) = l.field();
                    assert!(across <= room + 0.01 && down <= MAX_CARD_FIELD * u + 0.01, "{w} × {h}: {l:?}");
                    assert!(l.cell <= MAX_CELL * u, "{w} × {h}: {l:?}");
                }
            }
        }
        // The classic levels still fill the card.
        let room = INNER_W - 2.0 * FIELD_PAD;
        for level in [Level::Beginner, Level::Intermediate, Level::Expert] {
            let s = level.shape().unwrap();
            assert!((Layout::card((s.w, s.h), room, 1.0).field().0 - room).abs() < 0.01, "{level:?}");
        }
    }

    #[test]
    fn a_narrow_card_turns_a_wide_field_and_keeps_every_cell() {
        let l = Layout::card((30, 16), 304.0, 1.0);
        assert!(l.turned && l.cols == 16 && l.cell == 19.0);
        let wide = Layout::card((30, 16), 600.0, 2.0);
        assert!(!wide.turned && wide.cols == 30);
        for l in [l, wide] {
            let mut seen = [false; 480];
            for row in 0..l.rows {
                for col in 0..l.cols {
                    let cell = l.cell_at(col, row);
                    assert!(!std::mem::replace(&mut seen[cell], true));
                    assert_eq!(l.place(cell), (col, row));
                }
            }
            assert!(seen.iter().all(|s| *s));
        }
        // Neighbours stay neighbours on the turned field.
        let (a, b) = (l.place(31), l.place(32));
        assert_eq!((a.0.abs_diff(b.0), a.1.abs_diff(b.1)), (0, 1));
    }

    #[test]
    fn numbers_read_on_the_field_in_every_theme() {
        for p in mandara_theme::catalog::builtin().iter().flat_map(|t| [t.palette(true), t.palette(false)]) {
            for (i, c) in number_colors(p.surface_container_high, &p).into_iter().enumerate() {
                assert!(c.contrast_ratio(p.surface_container_high) >= NUMBER_CONTRAST - 0.05, "{} on {}", i + 1, p.name);
            }
        }
    }

    #[test]
    fn keys_move_open_and_flag() {
        assert_eq!(key_action("up", false), Some(Key::Step(0, -1)));
        assert_eq!(key_action("space", false), Some(Key::Open));
        assert_eq!(key_action("enter", false), Some(Key::Open));
        assert_eq!(key_action("f", false), Some(Key::Flag));
        assert_eq!(key_action("m", false), Some(Key::FlagMode));
        assert_eq!(key_action("z", true), Some(Key::Undo));
        assert_eq!(key_action("f", true), None);
        assert_eq!(key_action("7", false), None);
    }
}
