//! What the puzzle games' views share: the surface they sit on (panel,
//! sidebar card or desktop widget) with its size, keyboard focus and clock
//! ticks, and the small controls around a board.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled, Subscription, Task, Window, canvas, div, point, prelude::FluentBuilder as _, px, relative, size,
};
use mandara_config::desktop_cards as dc;
use mandara_core::ToGpui;
use mandara_theme::catalog::ensure_contrast;
use mandara_theme::{Color, MandaraPalette};

use super::attention::{self, Opening, Played};
use super::picker::Picker;
use super::sudoku::view::{GameStyle, Surface};
use super::{Game, SIDEBAR_WIDTH_PX, measure_width, sidebar_card};
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::{text, tokens};

/// Reference sizes (logical px at scale 1).
pub const PAD: f32 = tokens::LG;
pub const GAP: f32 = tokens::MD;
pub const HEADER_H: f32 = 48.0;
pub const BOARD_RADIUS: f32 = 16.0;
pub const TOOLS_H: f32 = 44.0;
const TOOL_ICON: f32 = 17.0;
fn tool_label() -> f32 {
    text::caption()
}
const TOOL_RADIUS: f32 = 10.0;
const BOX_RADIUS: f32 = 10.0;
const BOX_PAD_X: f32 = 10.0;
const BOX_LABEL: f32 = 9.5;
/// Words never get smaller than this, however narrow the card.
const MIN_TEXT_PX: f32 = 10.0;
const BOX_VALUE: f32 = 16.0;
const TITLE: f32 = 18.0;
const DETAIL: f32 = 12.0;
/// Characters of a name that a small card has no room for in large letters.
const LONG_NAME: usize = 15;
const BUTTON: f32 = 34.0;
const OVERLAY_TITLE: f32 = 20.0;
/// Characters of a title that fills more than two lines of a small card.
const LONG_TITLE: usize = 44;
/// A quiet button stands this far off the plates it lies on.
const CHIP_LIFT: f32 = 0.10;
pub const TEXT: f32 = 12.5;
const CHIP_H: f32 = 32.0;
const CHIP_PAD_X: f32 = 14.0;
const TITLE_LINE: f32 = 1.3;
const LEAD_LINE_PX: f32 = 1.5;
const HOVER_OPACITY: f32 = 0.86;
/// Switched off: quieter than the rest, and still plain to see on light
/// surfaces.
pub const OFF_OPACITY: f32 = 0.55;
/// What small words need to stand out from what they lie on.
pub const READABLE: f32 = 4.5;
const TOOL_ON_ALPHA: f32 = 0.2;
/// The play clock is redrawn as its seconds change.
const TICK: Duration = Duration::from_secs(1);

/// A game's palette, accent and width scale, for its controls.
#[derive(Copy, Clone)]
pub struct Look<'a> {
    pub p: &'a MandaraPalette,
    pub accent: Color,
    pub u: f32,
}

impl Look<'_> {
    pub fn s(&self, v: f32) -> f32 {
        v * self.u
    }

    pub fn px(&self, v: f32) -> Pixels {
        px(v * self.u)
    }

    pub fn on_accent(&self) -> Color {
        self.accent.best_on(self.p.on_primary, self.p.on_surface)
    }

    /// The size of small words, `v` at the reference width.
    pub fn small(&self, v: f32) -> Pixels {
        px((v * self.u).max(MIN_TEXT_PX))
    }

    /// The colour of small words that lie on `plate`.
    pub fn quiet_on(&self, plate: Color) -> Color {
        // (On glass the palette's own is ready for what shows through.)
        if plate.alpha() < 1.0 {
            return self.p.on_surface_variant;
        }
        ensure_contrast(self.p.on_surface_variant, plate, READABLE)
    }

    /// The head of the card: the game's name, and its level or size under it.
    pub fn title(&self, name: impl Into<SharedString>, detail: impl IntoElement) -> Div {
        let name = name.into();
        // A small card has room for a long name in small letters only.
        let size = if self.u < 1.0 && name.chars().count() > LONG_NAME { self.small(DETAIL) } else { self.px(TITLE) };
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .text_start()
            .child(div().truncate().text_size(size).line_height(relative(TITLE_LINE)).font_weight(FontWeight::BOLD).text_color(self.accent.hsla()).child(words(name)))
            .child(div().truncate().text_size(self.small(DETAIL)).text_color(self.quiet_on(self.p.surface_container).hsla()).font_features(tabular_nums()).child(detail))
    }

    /// A small labelled number.
    pub fn value(&self, label: impl Into<SharedString>, value: impl Into<SharedString>, lit: bool) -> Div {
        div()
            .h_full()
            .flex_none()
            .px(self.px(BOX_PAD_X))
            .rounded(self.px(BOX_RADIUS))
            .bg(self.p.surface_container_high.hsla())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(div().text_size(self.small(BOX_LABEL)).text_color(self.quiet_on(self.p.surface_container_high).hsla()).child(label.into()))
            .child(div().text_size(self.px(BOX_VALUE)).font_weight(FontWeight::SEMIBOLD).font_features(tabular_nums()).text_color(if lit { self.accent.hsla() } else { self.p.on_surface.hsla() }).child(value.into()))
    }

    /// A round icon button in the header; `act` only while it is `enabled`.
    pub fn round(&self, id: impl Into<ElementId>, glyph: &'static str, enabled: bool, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        div()
            .id(id)
            .size(self.px(BUTTON))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(self.p.surface_container_high.hsla())
            .when(enabled, |el| el.cursor_pointer().hover(|st| st.opacity(HOVER_OPACITY)).on_click(act))
            .when(!enabled, |el| el.opacity(OFF_OPACITY))
            .child(icon(glyph, self.s(BUTTON) * crate::kit::metrics::icon_button_glyph(), self.p.on_surface_variant))
    }

    pub fn header(&self) -> Div {
        div().h(self.px(HEADER_H)).flex_none().row().items_center().gap(self.px(tokens::SM))
    }

    /// The row of [`Self::tool`]s under a board.
    pub fn tools(&self) -> Div {
        div().h(self.px(TOOLS_H)).flex_none().row().gap(self.px(tokens::XS))
    }

    /// A tool's share of its row: equal parts where there is room, by the
    /// length of the names on a small card, so that none is cut short.
    pub fn share(&self, tool: Stateful<Div>) -> Stateful<Div> {
        if self.u < 1.0 { tool.flex_auto().min_w(px(0.0)) } else { tool.flex_1().min_w(px(0.0)) }
    }

    /// An icon with its name under it; `on`: a mode that is switched on;
    /// `act` only while it is `enabled`.
    pub fn tool(&self, id: impl Into<ElementId>, glyph: &'static str, label: impl Into<SharedString>, enabled: bool, on: bool, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
        // One that is on stays so under the pointer.
        let hover = if on { self.accent.with_alpha(TOOL_ON_ALPHA + crate::kit::alpha::HOVER) } else { self.p.on_surface.with_alpha(crate::kit::alpha::HOVER) };
        self.share(div().id(id))
            .h_full()
            .rounded(self.px(TOOL_RADIUS))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .when(on, |el| el.bg(self.accent.with_alpha(TOOL_ON_ALPHA).hsla()))
            .when(enabled, |el| el.cursor_pointer().hover(move |st| st.bg(hover.hsla())).on_click(act))
            .when(!enabled, |el| el.opacity(OFF_OPACITY))
            .child(icon(glyph, self.s(TOOL_ICON), if on { self.accent } else { self.p.on_surface_variant }))
            .child(div().max_w_full().truncate().text_size(self.small(tool_label())).text_color(self.quiet_on(self.p.surface_container).hsla()).child(label.into()))
    }

    /// A round-ended button; `main`: the one the eye should land on.
    pub fn chip(&self, id: impl Into<ElementId>, text: impl Into<SharedString>, main: bool) -> Stateful<Div> {
        div()
            .id(id)
            .h(self.px(CHIP_H))
            .px(self.px(CHIP_PAD_X))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(self.small(TEXT))
            .font_features(tabular_nums())
            .bg(if main { self.accent.hsla() } else { self.p.surface_container_high.tinted(self.p.on_surface, CHIP_LIFT).hsla() })
            .text_color(if main { self.on_accent().hsla() } else { self.p.on_surface.hsla() })
            .hover(|st| st.opacity(HOVER_OPACITY))
            .whitespace_nowrap()
            .child(words(text))
    }

    /// The button that leads on, among chips where a filled one is the
    /// choice made.
    pub fn lead(&self, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
        self.chip(id, text, false).bg(gpui::transparent_black()).border(px(LEAD_LINE_PX)).border_color(self.accent.hsla()).text_color(self.accent.hsla()).font_weight(FontWeight::SEMIBOLD)
    }

    /// A wrapping, centred row of [`Self::chip`]s.
    pub fn chips(&self, chips: impl IntoIterator<Item = Stateful<Div>>) -> Div {
        div().row().flex_wrap().justify_center().gap(self.px(tokens::SM)).children(chips)
    }

    /// A quiet text button (closing a chooser).
    pub fn quiet(&self, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
        div().id(id).text_size(self.small(TEXT)).text_color(self.p.on_surface_variant.hsla()).cursor_pointer().hover(|st| st.opacity(HOVER_OPACITY)).child(words(text))
    }

    /// A line of secondary text.
    pub fn line(&self, text: impl Into<String>) -> Div {
        div().text_size(self.small(TEXT)).text_center().text_color(self.p.on_surface_variant.hsla()).font_features(tabular_nums()).child(crate::bidi::paragraph(text.into()))
    }

    /// What a [`Self::cover`] says under `title`: a message or the choices
    /// for a new game.
    pub fn over(&self, title: impl Into<SharedString>) -> Div {
        let title = title.into();
        // A long one leaves a small card room for what stands under it.
        let size = if self.u < 1.0 && title.chars().count() > LONG_TITLE { self.small(TEXT) } else { self.px(OVERLAY_TITLE) };
        div()
            .w_full()
            .flex_none()
            .my_auto()
            .flex()
            .flex_col()
            .items_center()
            .gap(self.px(GAP))
            .child(div().text_size(size).text_center().font_weight(FontWeight::SEMIBOLD).text_color(self.accent.hsla()).child(words(title)))
    }

    /// A card with `content` over the board. It is opaque, so a view leaves
    /// out the board it covers; what a small one has no room for scrolls,
    /// also to the choice the keyboard is at.
    pub fn cover<C: Copy + PartialEq>(&self, content: Div, focus: &FocusHandle, picker: &Picker<C>) -> Stateful<Div> {
        let focus = focus.clone();
        picker
            .scrolls(div().id("game-cover"))
            .absolute()
            .inset_0()
            // Clicks here don't reach the board, nor the card that takes the
            // keyboard on one.
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| focus.focus(window, cx))
            .overflow_y_scroll()
            .rounded(self.px(BOARD_RADIUS))
            .bg(self.p.surface_container.hsla())
            .flex()
            .flex_col()
            .p(self.px(PAD))
            .child(content)
    }

    /// A message in place of the game (loading).
    pub fn message(&self, text: impl Into<String>) -> AnyElement {
        div().flex_1().flex().items_center().justify_center().child(self.line(text)).into_any_element()
    }
}

/// Text whose closing "…" or "!" stays at the end in either direction.
fn words(text: impl Into<SharedString>) -> AnyElement {
    crate::bidi::paragraph(text)
}

/// Whether a press on a board is a keyboard's Enter or Space.
pub fn is_press(key: &str) -> bool {
    matches!(key, "enter" | "space" | " ")
}

/// A view of one game: which model it shows, and its [`Frame`].
pub trait GameView: Render + Sized + 'static {
    type Model: Played + Game;
    fn frame(&mut self) -> &mut Frame<Self::Model>;
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>);
    /// The panel closed: forget a half-made choice, a held piece, a cursor.
    fn closed(&mut self);
}

/// The surface a game's view sits on.
pub struct Frame<T: 'static> {
    pub model: Entity<T>,
    pub focus: FocusHandle,
    surface: Surface,
    opened: Opening,
    /// The input region last set on the desktop.
    input: Option<(f32, f32)>,
    /// Ends play on the desktop widget once the keyboard stays away.
    settle: Option<Task<()>>,
    /// The sidebar card's laid-out width.
    measured: Rc<Cell<f32>>,
    _subscriptions: Vec<Subscription>,
}

impl<T: Played + Game> Frame<T> {
    pub fn new<V: GameView<Model = T>>(model: Entity<T>, surface: Surface, window: &mut Window, cx: &mut Context<V>) -> Self {
        let mut subscriptions = Vec::with_capacity(5);
        subscriptions.push(super::join::<V, T>(cx));
        subscriptions.push(cx.observe(&model, |_, _, cx| cx.notify()));
        subscriptions.push(cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()));
        if matches!(surface, Surface::Panel(_)) {
            // A closed panel isn't drawn again until it opens, so it can't
            // notice by itself.
            subscriptions.push(cx.observe(&crate::state::shell(cx), |this: &mut V, _, cx| {
                if this.frame().opened.followed(attention::panel_open(T::ID, cx)) {
                    this.closed();
                }
            }));
        }
        if !matches!(surface, Surface::Panel(_)) {
            // The card's own look (and, on the desktop, its size).
            subscriptions.push(cx.observe(&crate::state::config(cx), |_, _, cx| cx.notify()));
        }
        if matches!(surface, Surface::Desktop { .. }) {
            // Some compositors take the keyboard away and give it back
            // around a click, so a loss counts once it lasts.
            subscriptions.push(cx.observe_window_activation(window, |this: &mut V, window, cx| {
                if window.is_window_active() {
                    this.frame().settle = None;
                    return;
                }
                this.frame().settle = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(crate::dismiss::DEACTIVATE_SETTLE).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.frame().settle = None;
                        if !window.is_window_active() {
                            let view = cx.entity_id();
                            this.frame().model.clone().update(cx, |m, cx| attention::left(m, view, cx));
                        }
                    });
                }));
            }));
        }
        Self { model, focus: cx.focus_handle(), surface, opened: Opening::default(), input: None, settle: None, measured: Rc::new(Cell::new(SIDEBAR_WIDTH_PX)), _subscriptions: subscriptions }
    }

    pub fn is_panel(&self) -> bool {
        matches!(self.surface, Surface::Panel(_))
    }

    /// The card's width in logical px and its style: the panel at reference
    /// size, a card in the sidebar as wide as it is, a widget by its options.
    pub fn width(&self, reference: f32, cx: &App) -> (f32, GameStyle) {
        match &self.surface {
            Surface::Panel(_) => (reference, GameStyle::Solid),
            Surface::Sidebar => (self.measured.get().max(1.0), sidebar_card::style(crate::state::config(cx).read(cx).get(), T::ID)),
            Surface::Desktop { widget } => {
                let cfg = crate::state::config(cx).read(cx).get();
                crate::cards::placed(cfg, widget, T::ID, cx).map_or((reference, GameStyle::default()), |w| {
                    let o: dc::GameCardOptions = dc::as_card(w).map(dc::options).unwrap_or_default();
                    (o.width(T::ID) * w.place.scale(), o.style)
                })
            }
        }
    }

    /// The view's colours in this `style`.
    pub fn palette(&self, style: GameStyle, window: &mut Window, cx: &mut App) -> MandaraPalette {
        sidebar_card::palette(&self.surface, style, window, cx)
    }

    /// Per-frame upkeep before the view draws at `card` size: focus as the
    /// panel opens, the desktop's input region, loading the save and the
    /// clock's next tick. `false`: the panel is closed, draw nothing.
    pub fn begin<V: GameView<Model = T>>(&mut self, card: (f32, f32), window: &mut Window, cx: &mut Context<V>) -> bool {
        match &self.surface {
            Surface::Panel(p) => {
                if p.progress() <= 0.0 {
                    return false;
                }
                // Not again in the last frames of a closing panel.
                if self.opened.drawn(attention::panel_open(T::ID, cx)) {
                    self.focus.focus(window, cx);
                }
            }
            Surface::Desktop { .. } => crate::cards::now_playing::card_input(&mut self.input, card.0, card.1, window),
            Surface::Sidebar => {}
        }
        if self.focus.is_focused(window) {
            crate::floating::note_takes_keys(&self.focus);
        }
        if !self.model.read(cx).loaded() {
            self.model.update(cx, |m, cx| m.ensure_loaded(cx));
        }
        let now = Instant::now();
        let clock = self.model.read(cx).clock();
        if clock.running() && self.model.read(cx).shows_clock() {
            let into = Duration::from_millis(clock.elapsed_ms(now) % TICK.as_millis() as u64);
            crate::plugins::panel_fx::redraw_in(TICK - into, window, cx);
        }
        true
    }

    /// Wraps the game's `body`, whose cells are `cell` px wide, in the
    /// surface's plate, keys and focus.
    pub fn wrap<V: GameView<Model = T>>(&self, body: impl IntoElement, card: (f32, f32), cell: f32, look: Look, style: GameStyle, cx: &Context<V>) -> Stateful<Div> {
        let p = look.p;
        let plate = sidebar_card::plate(&self.surface, style, p, look.u);
        let foot = sidebar_card::has_foot(&self.surface, T::ID, cx).then(|| sidebar_card::foot(T::ID, cell, look));
        let h = card.1 + if foot.is_some() { sidebar_card::FOOT_H + look.s(GAP) } else { 0.0 };
        let root = div()
            .id(T::ID)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key != "escape" {
                    // There is no board yet: what a key began, the save
                    // would replace as it arrives.
                    if !this.frame().model.read(cx).loaded() {
                        return;
                    }
                    this.frame().touched(cx);
                }
                this.key(e, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.frame().focus.clone().focus(window, cx);
                    this.frame().touched(cx);
                }),
            )
            .font_family(crate::fonts::fonts(cx).ui.clone())
            .text_color(p.on_surface.hsla())
            .child(plate.w(px(card.0)).h(px(h)).p(look.px(PAD)).flex().flex_col().gap(look.px(GAP)).child(body).children(foot));
        match self.surface {
            Surface::Panel(_) => root.size_full(),
            Surface::Desktop { .. } => root.size_full().p(px(crate::cards::SHADOW_PAD_PX)),
            Surface::Sidebar => root.relative().w_full().h(px(h)).child(measure_width(self.measured.clone())),
        }
    }

    /// A key or a click on a card keeps its clock going.
    pub fn touched<V: 'static>(&mut self, cx: &mut Context<V>) {
        if !self.is_panel() {
            let view = cx.entity_id();
            self.model.update(cx, |m, cx| attention::touched(m, view, cx));
        }
    }

    /// Escape on the desktop widget lets go of the keyboard; whether it was
    /// taken (elsewhere Escape closes the panel or the sidebar).
    pub fn release<V: 'static>(&mut self, window: &mut Window, cx: &mut Context<V>) -> bool {
        if !matches!(self.surface, Surface::Desktop { .. }) {
            return false;
        }
        window.blur(cx);
        let view = cx.entity_id();
        self.model.update(cx, |m, cx| attention::left(m, view, cx));
        true
    }
}

/// Reports a board's bounds in the window as it is laid out, for pointer
/// positions.
pub fn track_bounds(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// Bounds of nothing, before a board is laid out.
pub fn no_bounds() -> Rc<Cell<Bounds<Pixels>>> {
    Rc::new(Cell::new(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(0.0), px(0.0)) }))
}
