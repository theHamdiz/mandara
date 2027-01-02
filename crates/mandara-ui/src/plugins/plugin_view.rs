//! Draws a third-party plugin's view (`wit/plugin.wit`, `ui.view`) with
//! Mandara's own components, in every theme, light or dark, left to right
//! or right to left. Shared by the shell (bar, panel, sidebar, desktop) and
//! Studio (plugin tabs), which each pass a [`Frame`]: where events go and
//! how image handles resolve.
//!
//! Everything a plugin sends is data. Sizes are clamped, icons come from
//! the bundled set, images only through host-issued handles, and canvas
//! marks are plain rectangles, ellipses and lines. Views were already
//! checked against the node, text and mark limits
//! ([`mandara_plugins::extension::check_view`]); the walk here still caps
//! depth and the nodes it draws, since children are indices and a few
//! nodes could list each other.
//!
//! State that must survive a re-render (a field's text and caret, a
//! list's scroll, focus) is keyed by the plugin's node ids and lives only
//! while the node is drawn.

// AI agents: follow the rules for plugin code in docs/performance.md.

mod field;
mod private;
mod pointer;

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, PathBuilder, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    StyledImage as _, prelude::FluentBuilder as _, px, relative, uniform_list,
};
use mandara_core::ToGpui;
use mandara_plugins::wasm::{Align, EventValue, ImageEntry, KeyPress, Kind, Mark, Node, PluginEvent, RenderContext, Shape, Style, SurfaceKind, Tone, View};
use mandara_theme::{Color, MandaraPalette};

use crate::bidi::Bidi as _;
use crate::components::glass;
use crate::icons::icon;
use crate::components::surfaces::Surface as _;
use crate::kit::{card, text, tokens};
use crate::m3;
use crate::style::ClipRounded as _;
use crate::scrollbar::{ScrollbarState, overlay_scrollbar};
use crate::text_field::TextField;

/// Deepest nesting drawn.
const MAX_DEPTH: u32 = 32;
/// Most nodes drawn per view (a list's rows count when they show).
const MAX_DRAWN: usize = mandara_plugins::extension::MAX_VIEW_NODES;
/// Largest width / height / min size a node may ask for (logical px).
const MAX_DIM_PX: f32 = 4096.0;
/// Largest padding, gap and radius (logical px).
const MAX_SPACE_PX: f32 = 64.0;
/// Font sizes a node may ask for.
const MIN_TEXT_PX: f32 = 6.0;
const MAX_TEXT_PX: f32 = 96.0;
/// Default icon size.
const ICON_PX: f32 = 16.0;
/// Button geometry: the compact height of Mandara's panel buttons (their
/// shape follows the person's button design), and a quiet button's tint.
/// Fixed because a plugin's layout is built around it.
const BUTTON_H_PX: f32 = 28.0;
const BUTTON_PAD_X_PX: f32 = tokens::MD;
/// A button's height in Material, off the bar.
const MATERIAL_BUTTON_H_PX: f32 = 40.0;
/// How far a filled button's hover moves towards its text colour.
const BUTTON_HOVER_MIX: f32 = 0.08;
const BUTTON_GAP_PX: f32 = 6.0;
const BUTTON_TINT_ALPHA: f32 = 0.08;
/// Segmented control geometry: track, segment, inset and radii, the
/// track's tint and the raised segment's shadow. Fixed so plugin views lay
/// out the same everywhere; the colours come from the live palette.
const SEGMENT_H_PX: f32 = 28.0;
const SEGMENT_PAD_X_PX: f32 = 10.0;
const SEGMENT_INSET_PX: f32 = 2.0;
const SEGMENT_TRACK_RADIUS_PX: f32 = 9.0;
const SEGMENT_RADIUS_PX: f32 = 7.0;
const SEGMENT_TRACK_ALPHA: f32 = 0.07;
const SEGMENT_SHADOW_ALPHA: f32 = 0.18;
const SEGMENT_SHADOW_BLUR_PX: f32 = 3.0;
/// How far a dark theme's raised segment lifts towards the text colour.
const SEGMENT_RAISE_DARK: f32 = 0.2;
/// An inset group: its radius, row padding and the hairline between rows
/// (inset from the leading edge, like a settings list), on the shared
/// spacing scale.
const GROUP_RADIUS_PX: f32 = 12.0;
const GROUP_ROW_PAD_X_PX: f32 = tokens::MD;
const GROUP_ROW_PAD_Y_PX: f32 = tokens::SM + tokens::XS / 2.0;
const GROUP_TINT_ALPHA: f32 = 0.045;
const HAIRLINE_ALPHA: f32 = 0.08;
/// Meter geometry and track alpha.
const METER_H_PX: f32 = 4.0;
const METER_MIN_W_PX: f32 = 40.0;
const TRACK_ALPHA: f32 = 0.1;
/// A divider's thickness and alpha.
const DIVIDER_PX: f32 = 1.0;
const DIVIDER_ALPHA: f32 = 0.12;
/// Disabled controls are drawn at this opacity.
const DISABLED_ALPHA: f32 = 0.45;
/// A focused interactive node's ring.
const FOCUS_RING_ALPHA: f32 = 0.5;
const FOCUS_RING_PX: f32 = 2.0;
/// Hover tint on clickable nodes.
const HOVER_ALPHA: f32 = 0.07;
/// Default scroll area and list heights, and a list row's default height.
const SCROLL_H_PX: f32 = 240.0;
const LIST_ROW_H_PX: f32 = 36.0;
const LIST_MIN_ROW_PX: f32 = 16.0;
/// Placeholder rows a list draws while the plugin hasn't sent them yet.
const PLACEHOLDER_ALPHA: f32 = 0.06;
/// A camera that is off shows its icon this large in its picture's place.
const OFF_ICON: f32 = 0.28;
/// A canvas's narrowest width and default height, and an image's default size.
const CANVAS_MIN_W_PX: f32 = 48.0;
const CANVAS_H_PX: f32 = 120.0;
const IMAGE_PX: f32 = 64.0;
/// A canvas line's thickness.
const LINE_PX: f32 = 2.0;
/// How long a slider on a bar is unless the plugin says so (elsewhere it
/// fills its parent, and a bar item has no width of its own to fill).
const BAR_SLIDER_PX: f32 = 96.0;
/// The corners of what lights up under the pointer on a bar, unless the
/// plugin rounds it itself.
const BAR_HOVER_RADIUS_PX: f32 = 6.0;
/// What a bar item's context calls the way its bar runs.
pub(crate) const HORIZONTAL: &str = "horizontal";
pub(crate) const VERTICAL: &str = "vertical";
/// Grid columns allowed.
const MAX_GRID_COLUMNS: u32 = 12;

/// Where events go: the host delivers them to the plugin (and runs what it
/// queued), then re-renders.
pub type Sink = Rc<dyn Fn(PluginEvent, &mut Window, &mut App)>;

/// Resolves an image handle to what it stands for (`None`: not this
/// plugin's, or no longer allowed). Every picture is decoded at the size it
/// is drawn: by the shared bounded thumbnail worker, or, when nothing of it
/// may stay on disk, by [`private`].
pub type Images = Rc<dyn Fn(u64, &App) -> Option<ImageEntry>>;

/// What an icon's or image's text starts with when it names an app's icon, a
/// window's live picture or what the camera sees.
const APP_ICON: &str = "app:";
const WINDOW_PICTURE: &str = "window:";
const CAMERA_PICTURE: &str = "camera:";

/// What the renderer needs from its host.
#[derive(Clone)]
pub struct Frame {
    /// Unique per plugin surface: element ids and node state hang off it.
    pub key: SharedString,
    pub context: RenderContext,
    pub sink: Sink,
    pub images: Images,
    /// The plugin, whose panel its bar item's parts may open.
    pub plugin: Rc<str>,
    /// Where events go that are no gesture of the person's: the pointer
    /// resting on a part.
    pub passive: Sink,
    /// It may show live pictures of windows (`windows.preview`).
    pub previews: bool,
    /// It may show what its camera sees here (`camera.use`).
    pub camera: bool,
    /// The colour emoji family, for text that is only emoji.
    pub emoji: Option<SharedString>,
}

impl Frame {
    fn event(&self, node: &Node, value: EventValue) -> PluginEvent {
        PluginEvent { context: self.context.clone(), node: node.id.clone(), action: node.action.clone(), value }
    }

    fn element_id(&self, node: &Node, at: usize) -> ElementId {
        if node.id.is_empty() { ElementId::Name(format!("{}#{at}", self.key).into()) } else { ElementId::Name(format!("{}/{}", self.key, node.id).into()) }
    }

    fn on_bar(&self) -> bool {
        self.context.surface == SurfaceKind::Bar
    }

    /// Whether it draws on a bar that runs up a side of the screen.
    fn on_side_bar(&self) -> bool {
        self.on_bar() && self.context.instance == VERTICAL
    }

    fn state_key(&self, node: &Node, what: &str) -> SharedString {
        format!("{}/{}/{what}", self.key, node.id).into()
    }
}

/// The theme colour of a tone.
pub fn tone_color(t: Tone, p: &MandaraPalette) -> Color {
    match t {
        Tone::Normal => p.on_surface,
        Tone::Muted => p.on_surface_variant,
        Tone::Accent => p.primary,
        Tone::Error => p.urgent_coral,
        Tone::Success => p.success_emerald,
        Tone::Warning => p.warning_amber,
    }
}

/// A plugin-supplied number made safe for layout: finite and in range.
fn clamp(v: f32, max: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, max) } else { 0.0 }
}

/// Draws `view` (already checked) for `frame`.
pub fn render(view: View, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let view = Rc::new(view);
    request_focus(&view, frame, window, cx);
    let mut drawn = 0;
    node(&view, view.root, 0, p, frame, &mut drawn, window, cx)
}

/// Gives keyboard focus to `view.focus` once each time the plugin names a
/// different node (re-rendering never steals focus back).
fn request_focus(view: &View, frame: &Frame, window: &mut Window, cx: &mut App) {
    let asked = window.use_keyed_state(SharedString::from(format!("{}/focus-asked", frame.key)), cx, |_, _| String::new());
    if asked.read(cx).as_str() == view.focus {
        return;
    }
    asked.update(cx, |a, _| a.clone_from(&view.focus));
    let Some(target) = view.nodes.iter().find(|n| !n.id.is_empty() && n.id == view.focus) else { return };
    if target.kind == Kind::Input {
        let field = field_state(target, frame, window, cx);
        field.update(cx, |f, cx| f.focus(window, cx));
    } else {
        let focus = focus_handle(target, frame, window, cx);
        focus.focus(window, cx);
        // The plugin wants its keys: in a floating panel too.
        crate::floating::note_takes_keys(&focus);
    }
}

fn focus_handle(n: &Node, frame: &Frame, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(frame.state_key(n, "focus"), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone()
}

/// Where a field's typing goes: refreshed on every render, so a plugin that
/// changes the node's action (or a reloaded plugin's new sink) is followed.
type FieldRoute = Rc<std::cell::RefCell<(Frame, Node)>>;

fn field_state(n: &Node, frame: &Frame, window: &mut Window, cx: &mut App) -> Entity<TextField> {
    let template = Node { children: Vec::new(), options: Vec::new(), marks: Vec::new(), ..n.clone() };
    let route: Entity<FieldRoute> = window.use_keyed_state(frame.state_key(n, "route"), cx, {
        let (frame, template) = (frame.clone(), template.clone());
        move |_, _| Rc::new(std::cell::RefCell::new((frame, template)))
    });
    let route = route.read(cx).clone();
    *route.borrow_mut() = (frame.clone(), template);
    let entity = window.use_keyed_state(frame.state_key(n, "field"), cx, move |_, cx| {
        let on_commit: crate::text_field::OnCommit = Rc::new(move |value, window, cx| {
            let (frame, template) = route.borrow().clone();
            if !template.disabled {
                (frame.sink)(frame.event(&template, EventValue::Text(value)), window, cx);
            }
        });
        TextField::new(String::new(), String::new(), true, on_commit, cx).max_bytes(mandara_plugins::extension::MAX_PAYLOAD_BYTES)
    });
    entity.update(cx, |f, _| f.sync(&n.text));
    entity
}

/// Applies a node's style to `el`.
fn styled(el: gpui::Stateful<gpui::Div>, s: &Style) -> gpui::Stateful<gpui::Div> {
    let dim = |v: f32| clamp(v, MAX_DIM_PX);
    let space = |v: f32| clamp(v, MAX_SPACE_PX);
    let mut el = el;
    if dim(s.width) > 0.0 {
        el = el.w(px(dim(s.width))).flex_none();
    }
    if dim(s.height) > 0.0 {
        el = el.h(px(dim(s.height)));
    }
    if dim(s.min_width) > 0.0 {
        el = el.min_w(px(dim(s.min_width)));
    }
    if dim(s.min_height) > 0.0 {
        el = el.min_h(px(dim(s.min_height)));
    }
    if space(s.padding) > 0.0 {
        el = el.p(px(space(s.padding)));
    }
    if space(s.radius) > 0.0 {
        el = el.rounded(if m3::on() { m3::corner(m3::plugin::corner_of(space(s.radius))) } else { px(space(s.radius)) });
    }
    if s.grow {
        el = el.flex_1().min_w(px(0.0));
    }
    el
}

fn aligned(el: gpui::Stateful<gpui::Div>, a: Align) -> gpui::Stateful<gpui::Div> {
    match a {
        Align::Auto => el,
        Align::Start => el.items_start(),
        Align::Center => el.items_center(),
        Align::End => el.items_end(),
        Align::Stretch => el,
    }
}

/// [`aligned`] for a column, whose children start where reading does.
fn aligned_column(el: gpui::Stateful<gpui::Div>, a: Align) -> gpui::Stateful<gpui::Div> {
    match a {
        Align::Start => el.cross_start(),
        Align::End => el.cross_end(),
        _ => aligned(el, a),
    }
}

fn text_px(n: &Node, default: f32) -> f32 {
    if n.style.size > 0.0 && n.style.size.is_finite() { n.style.size.clamp(MIN_TEXT_PX, MAX_TEXT_PX) } else { default }
}

fn gap(n: &Node, default: f32) -> f32 {
    let g = clamp(n.style.gap, MAX_SPACE_PX);
    if g > 0.0 { g } else { default }
}

/// The app id in an icon's `app:<id>`. An id, never a path: a plugin names an
/// app here, it doesn't choose which of your files is drawn.
fn app_icon_id(text: &str) -> Option<&str> {
    text.strip_prefix(APP_ICON).filter(|id| !id.is_empty() && !id.contains(['/', '\\', '\0']))
}

fn interactive(n: &Node) -> bool {
    !n.action.is_empty() && !n.disabled
}

#[allow(clippy::too_many_arguments)]
fn node(view: &Rc<View>, i: u32, depth: u32, p: &MandaraPalette, frame: &Frame, drawn: &mut usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(n) = view.nodes.get(i as usize).filter(|_| depth < MAX_DEPTH && *drawn < MAX_DRAWN) else { return div().into_any_element() };
    *drawn += 1;
    let at = *drawn;
    let color = tone_color(n.style.tone, p);
    let id = frame.element_id(n, at);
    let mut children = |window: &mut Window, cx: &mut App| -> Vec<AnyElement> { n.children.iter().map(|c| node(view, *c, depth + 1, p, frame, drawn, window, cx)).collect() };
    let el: AnyElement = match n.kind {
        Kind::Row => aligned(styled(pointer::listen(div().id(id), n, p, frame).row().items_center().gap(px(gap(n, 0.0))), &n.style), n.style.align).children(children(window, cx)).into_any_element(),
        Kind::Column => aligned_column(styled(pointer::listen(div().id(id), n, p, frame).flex().flex_col().gap(px(gap(n, 0.0))), &n.style), n.style.align).children(children(window, cx)).into_any_element(),
        Kind::Card => {
            let surface = if m3::on() { m3::card(p) } else { card(p) };
            let body = styled(surface.id(id).flex().flex_col().gap(px(gap(n, tokens::SM))), &n.style).children(children(window, cx));
            clickable(body, n, p, frame, window, cx)
        }
        Kind::Grid => {
            let cols = n.index.clamp(1, MAX_GRID_COLUMNS) as u16;
            styled(div().id(id).grid().grid_cols(cols).gap(px(gap(n, tokens::SM))), &n.style)
                .children(crate::bidi::grid_cells(children(window, cx), usize::from(cols), || div().into_any_element()))
                .into_any_element()
        }
        Kind::Scroll => {
            let h = if n.style.height > 0.0 { clamp(n.style.height, MAX_DIM_PX) } else { SCROLL_H_PX };
            let bar = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(id.clone()), "scrollbar".into()), cx, |_, _| (gpui::ScrollHandle::new(), ScrollbarState::new()));
            let (handle, state) = bar.read(cx).clone();
            // The padding scrolls with the rows; the bar stays at the edge.
            let place = Style { padding: 0.0, radius: 0.0, ..n.style };
            let rows = styled(div().id(id.clone()), &Style { padding: n.style.padding, radius: n.style.radius, ..bare_style() }).size_full().flex().flex_col().gap(px(gap(n, 0.0))).overflow_y_scroll().track_scroll(&handle).children(children(window, cx));
            styled(div().id(ElementId::NamedChild(std::sync::Arc::new(id), "area".into())).relative(), &place)
                .h(px(h))
                .when(place.min_height <= 0.0, |el| el.min_h(px(0.0)))
                .child(rows)
                .child(overlay_scrollbar(&handle, &state, p))
                .into_any_element()
        }
        Kind::List => list(view, n, i, depth, p, frame, window, cx),
        Kind::Text => {
            let el = styled(div().id(id), &n.style)
                .text_color(color.hsla())
                .map(|el| {
                    let size = text_px(n, text::body());
                    if m3::on() {
                        return m3::set(el, m3::plugin::type_of(size, n.style.bold));
                    }
                    el.text_size(px(size)).when(n.style.bold, |el| el.font_weight(FontWeight::SEMIBOLD))
                })
                .when_some(frame.emoji.clone().filter(|_| crate::fonts::emoji_only(&n.text)), |el, family| el.font_family(family))
                .child(crate::bidi::paragraph(n.text.clone()));
            clickable(el, n, p, frame, window, cx)
        }
        Kind::Icon => {
            // An app's own icon, by its app id (feature `ui.app-icon`).
            if let Some(app) = app_icon_id(&n.text) {
                let icon = crate::plugins::workspaces::app_icon(app, text_px(n, ICON_PX), color, false, p);
                return clickable(styled(div().id(id), &n.style).child(icon), n, p, frame, window, cx);
            }
            let name = crate::icons::ICON_NAMES.iter().find(|x| **x == n.text).copied().unwrap_or("circle");
            clickable(styled(div().id(id), &n.style).child(icon(name, text_px(n, ICON_PX), color)), n, p, frame, window, cx)
        }
        Kind::Button => {
            // One filled primary action, plain text buttons and quiet
            // tinted ones: never a wall of filled pills.
            let active = interactive(n);
            let (bg, fg, hover) = if m3::on() { material_button(n.style.tone, p, active) } else { button_colors(n.style.tone, color, p, active) };
            let (height, pad) = if m3::on() && !frame.on_bar() { (MATERIAL_BUTTON_H_PX, tokens::LG) } else { (BUTTON_H_PX, BUTTON_PAD_X_PX) };
            // Shaped by the person's button design (Themes → Components),
            // like Mandara's own buttons; the classic design is a pill.
            let icon_only = n.text.is_empty();
            let el = crate::components::buttons::designed(styled(div().id(id.clone()), &n.style).h(px(height)).px(px(pad)), id, height, icon_only, crate::components::buttons::Ink { bg, hover, outline: None }, Some(p), move |el| {
                el.rounded_full().when_some(bg, |el, bg| el.bg(bg.hsla())).when(active, |el| el.hover(move |s| s.bg(hover.hsla())))
            });
            // What is in it wears its ink: an icon on a filled button is as
            // readable as the label beside it.
            let inked = (fg != p.on_surface && !n.children.is_empty()).then(|| MandaraPalette { on_surface: fg, ..p.clone() });
            let inside = inked.as_ref().unwrap_or(p);
            let parts: Vec<AnyElement> = n.children.iter().map(|c| node(view, *c, depth + 1, inside, frame, drawn, window, cx)).collect();
            let el = el.row()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(BUTTON_GAP_PX))
                .text_color(fg.hsla())
                .text_size(px(text_px(n, text::body_s())))
                .font_weight(FontWeight::MEDIUM)
                .children(parts)
                .when(!n.text.is_empty(), |el| el.child(n.text.clone()));
            clickable(el, n, p, frame, window, cx)
        }
        Kind::Group if m3::on() => {
            let rows = children(window, cx);
            let count = rows.len();
            let tone = m3::Tone::surface(p);
            styled(div().id(id).flex().flex_col().w_full().gap(px(m3::LIST_GAP)), &Style { radius: 0.0, ..n.style })
                .children(rows.into_iter().enumerate().map(|(at, row)| {
                    div()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .min_h(px(m3::item_height(false)))
                        .px(px(tokens::LG))
                        .py(px(GROUP_ROW_PAD_Y_PX))
                        .with_corners(m3::segment_corners(at, count))
                        .bg(tone.bg.hsla())
                        .child(row)
                }))
                .into_any_element()
        }
        Kind::Group => {
            let rows = children(window, cx);
            let count = rows.len();
            let hairline = p.on_surface.with_alpha(HAIRLINE_ALPHA);
            let mut group = styled(div().id(id).flex().flex_col().w_full().rounded(px(GROUP_RADIUS_PX)).bg(p.on_surface.with_alpha(GROUP_TINT_ALPHA).hsla()), &n.style).clip_rounded();
            for (at, row) in rows.into_iter().enumerate() {
                group = group.child(div().flex().flex_col().px(px(GROUP_ROW_PAD_X_PX)).py(px(GROUP_ROW_PAD_Y_PX)).child(row));
                if at + 1 < count {
                    group = group.child(div().pad_start(px(GROUP_ROW_PAD_X_PX)).child(div().h(px(DIVIDER_PX)).bg(hairline.hsla())));
                }
            }
            group.into_any_element()
        }
        Kind::Meter if m3::on() => {
            let fills = meter_fills_parent(n.style.width);
            styled(div().id(id), &Style { height: 0.0, ..n.style })
                .when(fills, |el| el.w_full().min_w(px(METER_MIN_W_PX)))
                .when(!fills, |el| el.flex_none())
                .child(crate::components::progress::bar(fraction(n.value), METER_H_PX, color, color, m3::Roles::of(p).tonal.secondary_container, crate::style::progress_design()))
                .into_any_element()
        }
        Kind::Meter => styled(div().id(id), &n.style)
            .h(px(METER_H_PX))
            .when(meter_fills_parent(n.style.width), |el| el.w_full().min_w(px(METER_MIN_W_PX)))
            // `styled` may set `grow` after an explicit width's `flex_none`;
            // restore the fixed size so the meter does not stretch in a row.
            .when(!meter_fills_parent(n.style.width), |el| el.flex_none())
            .rounded_full()
            .bg(p.on_surface.with_alpha(TRACK_ALPHA).hsla())
            .child(div().h_full().rounded_full().w(relative(fraction(n.value))).bg(color.hsla()))
            .into_any_element(),
        Kind::Spacer => div().flex_1().into_any_element(),
        Kind::Divider => styled(div().id(id), &n.style).h(px(DIVIDER_PX)).w_full().flex_none().bg(p.on_surface.with_alpha(DIVIDER_ALPHA).hsla()).into_any_element(),
        Kind::Input => field::draw(n, id, p, frame, window, cx),
        Kind::Toggle => {
            let on = n.value >= 0.5;
            let el = styled(div().id(id), &n.style).row()
                .items_center()
                .gap(px(tokens::SM))
                .when(!n.text.is_empty(), |el| el.child(div().flex_1().min_w(px(0.0)).text_size(px(text_px(n, text::body()))).text_color(p.on_surface.hsla()).child(n.text.clone())))
                .child(if m3::on() && !frame.on_bar() { crate::plugins::panel_fx::switch(on, p) } else { crate::components::toggles::switch(on, crate::style::toggle_design(), p) });
            control(pointer::listen(el, n, p, frame), n, EventValue::Checked(!on), p, frame, window, cx)
        }
        Kind::Slider => pointer::listen_scroll(slider(n, id, frame.element_id(n, at + MAX_DRAWN), p, frame), n, frame).into_any_element(),
        Kind::Choice => choice(n, id, p, frame, window, cx),
        Kind::Image => image(n, id, p, frame, window, cx),
        Kind::Canvas => canvas_marks(n, id, p),
    };
    el
}

fn fraction(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// Fill, text and hover colours for a plugin button. Non-interactive
/// buttons keep their resting fill on hover.
fn button_colors(tone: Tone, color: Color, p: &MandaraPalette, active: bool) -> (Option<Color>, Color, Color) {
    let (bg, fg) = match tone {
        Tone::Accent => (Some(p.primary), p.on_primary),
        Tone::Muted => (None, p.primary),
        Tone::Normal => (Some(p.on_surface.with_alpha(BUTTON_TINT_ALPHA)), p.on_surface),
        _ => (Some(color.with_alpha(BUTTON_TINT_ALPHA)), color),
    };
    let hover = if active {
        bg.map_or(p.on_surface.with_alpha(HOVER_ALPHA), |c| c.mix(fg, BUTTON_HOVER_MIX))
    } else {
        bg.unwrap_or_else(|| p.on_surface.with_alpha(0.0))
    };
    (bg, fg, hover)
}

/// Material's tones for a plugin button: filled, tonal, or text alone.
fn material_button(tone: Tone, p: &MandaraPalette, active: bool) -> (Option<Color>, Color, Color) {
    let m = match tone {
        Tone::Accent => m3::Tone::primary(p),
        Tone::Error => m3::Tone::error_container(p),
        Tone::Success | Tone::Warning => m3::Tone::tertiary_container(p),
        Tone::Normal => m3::Tone::secondary_container(p),
        Tone::Muted => return (None, p.primary, p.primary.with_alpha(if active { m3::HOVER } else { 0.0 })),
    };
    (Some(m.bg), m.fg, if active { m.hovered() } else { m.bg })
}

/// Buttons draw their own design-aware hover via `buttons::designed`;
/// `control` only adds the generic surface wash to other clickable nodes.
fn uses_generic_hover(kind: Kind) -> bool {
    kind != Kind::Button
}

/// A clickable node: hover tint, focus ring, Enter / Space to activate and
/// other keys sent to the plugin.
fn clickable(el: gpui::Stateful<gpui::Div>, n: &Node, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let el = pointer::listen(el, n, p, frame);
    if !interactive(n) {
        return el.when(n.disabled, |el| el.opacity(DISABLED_ALPHA)).into_any_element();
    }
    control(el, n, EventValue::Activate, p, frame, window, cx)
}

fn control(el: gpui::Stateful<gpui::Div>, n: &Node, click: EventValue, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    if !interactive(n) {
        return el.when(n.disabled, |el| el.opacity(DISABLED_ALPHA)).into_any_element();
    }
    let focus = (!n.id.is_empty()).then(|| focus_handle(n, frame, window, cx));
    // A drawing that takes clicks is a board: it gets keys as well.
    if let Some(focus) = focus.as_ref().filter(|f| n.kind == Kind::Canvas && f.is_focused(window)) {
        crate::floating::note_takes_keys(focus);
    }
    let (sink, f, template, value) = (frame.sink.clone(), frame.clone(), n.clone(), click.clone());
    let (ksink, kf, ktemplate) = (frame.sink.clone(), frame.clone(), n.clone());
    el.cursor_pointer()
        .when(uses_generic_hover(n.kind), |el| el.when(frame.on_bar() && n.style.radius <= 0.0, |el| el.rounded(px(crate::style::radius(BAR_HOVER_RADIUS_PX)))).hover(|s| s.bg(p.on_surface.with_alpha(HOVER_ALPHA).hsla())))
        .when_some(focus, |el, focus| {
            el.track_focus(&focus).focus_visible(|s| s.border(px(FOCUS_RING_PX)).border_color(p.primary.with_alpha(FOCUS_RING_ALPHA).hsla())).on_key_down(move |e: &KeyDownEvent, window, cx| {
                let k = &e.keystroke;
                cx.stop_propagation();
                let value = match k.key.as_str() {
                    // Released, it is a click.
                    "enter" | "space" if !k.modifiers.modified() => return,
                    "enter" | "space" if !k.modifiers.control && !k.modifiers.alt => click.clone(),
                    _ => EventValue::Key(KeyPress { key: k.key.clone(), ctrl: k.modifiers.control, alt: k.modifiers.alt, shift: k.modifiers.shift, super_key: k.modifiers.platform }),
                };
                ksink(kf.event(&ktemplate, value), window, cx);
            })
        })
        .on_click(move |_, window, cx| sink(f.event(&template, value.clone()), window, cx))
        .into_any_element()
}

/// A style that asks for nothing.
const fn bare_style() -> Style {
    Style { width: 0.0, height: 0.0, min_width: 0.0, min_height: 0.0, padding: 0.0, gap: 0.0, radius: 0.0, size: 0.0, grow: false, bold: false, align: Align::Auto, tone: Tone::Normal }
}

/// The length of an upright slider, `None` for one lying down. It stands up
/// on a side bar, and wherever the plugin makes it taller than it is wide.
fn upright_length(s: &Style, side_bar: bool) -> Option<f32> {
    let (w, h) = (clamp(s.width, MAX_DIM_PX), clamp(s.height, MAX_DIM_PX));
    if w > 0.0 && h > w || side_bar && w <= h {
        return Some(if h > 0.0 { h } else { BAR_SLIDER_PX });
    }
    None
}

fn slider(n: &Node, id: ElementId, track: ElementId, p: &MandaraPalette, frame: &Frame) -> gpui::Stateful<gpui::Div> {
    let (min, max) = if n.min.is_finite() && n.max.is_finite() && n.max > n.min { (n.min, n.max) } else { (0.0, 1.0) };
    let step = if n.step.is_finite() && n.step > 0.0 { n.step } else { 0.0 };
    let at = if n.value.is_finite() { ((n.value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    let (sink, f, template) = (frame.sink.clone(), frame.clone(), n.clone());
    let last = Rc::new(Cell::new(n.value));
    let change = move |v: f32, window: &mut Window, cx: &mut App| {
        if template.disabled {
            return;
        }
        let mut value = min + v * (max - min);
        if step > 0.0 {
            value = (min + ((value - min) / step).round() * step).clamp(min, max);
        }
        // One event per value the person reaches, not per pointer move.
        if last.replace(value) != value {
            sink(f.event(&template, EventValue::Number(value)), window, cx);
        }
    };
    let el = match upright_length(&n.style, frame.on_side_bar()) {
        Some(length) => styled(div().id(id), &Style { width: 0.0, height: 0.0, ..n.style }).flex_none().child(crate::slider::upright(track, at, length, p, change)),
        None => styled(div().id(id), &n.style)
            .when(n.style.width <= 0.0, |el| if frame.on_bar() { el.w(px(BAR_SLIDER_PX)).flex_none() } else { el.w_full() })
            .child(crate::kit::slider(track, at, p, change)),
    };
    // Setting it is no click on the bar item, which would open its panel.
    // (The slider hears the press before this does.)
    el.when(frame.on_bar(), |el| el.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())).when(n.disabled, |el| el.opacity(DISABLED_ALPHA))
}

fn choice(n: &Node, id: ElementId, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let hugging = frame.on_bar() && n.style.width <= 0.0;
    let material = m3::on();
    let height = if material && !frame.on_bar() { m3::GROUP_H } else { SEGMENT_H_PX };
    // As glass the chosen option is a drop that flows to the next.
    let (under, over) = glass::mark(|| ElementId::NamedChild(std::sync::Arc::new(id.clone()), "mark".into()), Some(SEGMENT_RADIUS_PX), || glass::mark_fill(p)).unzip();
    let glassy = under.is_some();
    let mut track = styled(div().id(id), &if material { Style { radius: 0.0, padding: 0.0, height: 0.0, ..n.style } } else { n.style })
        .when(n.style.width <= 0.0 && !hugging, |el| el.w_full())
        .row()
        .items_center()
        .h(px(height))
        .gap(px(SEGMENT_INSET_PX))
        .when(!material, |el| el.p(px(SEGMENT_INSET_PX)).rounded(px(SEGMENT_TRACK_RADIUS_PX)).bg(p.on_surface.with_alpha(SEGMENT_TRACK_ALPHA).hsla()))
        .when(n.disabled, |el| el.opacity(DISABLED_ALPHA))
        .when(glassy, |el| el.relative())
        .children(under);
    // The chosen segment sits raised on the track: the surface itself in
    // light themes, a lifted tint of it in dark ones.
    let raised = if p.is_dark { p.surface_base.mix(p.on_surface, SEGMENT_RAISE_DARK) } else { p.surface_base };
    for (at, option) in n.options.iter().enumerate() {
        let chosen = at as u32 == n.index;
        let option_id = SharedString::from(format!("{}/{}/opt{at}", frame.key, n.id));
        let segment = if material {
            m3::option(option_id, at, n.options.len(), height, chosen, p).when(!hugging, |el| el.flex_1().min_w(px(0.0))).truncate().child(option.label.clone())
        } else {
            div()
            .id(option_id)
            // A bar item is as wide as its options; elsewhere they share the width.
            .when(!hugging, |el| el.flex_1().min_w(px(0.0)))
            .h_full()
            .px(px(SEGMENT_PAD_X_PX))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(SEGMENT_RADIUS_PX))
            .text_size(px(text_px(n, text::body_s())))
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .when(chosen && glassy, |el| el.relative().text_color(p.on_surface.hsla()).child(glass::Chosen(at)))
            .when(chosen && !glassy, |el| {
                el.bg(raised.hsla()).text_color(p.on_surface.hsla()).shadow(vec![gpui::BoxShadow {
                    color: gpui::black().opacity(SEGMENT_SHADOW_ALPHA),
                    offset: point(px(0.0), px(DIVIDER_PX)),
                    blur_radius: px(SEGMENT_SHADOW_BLUR_PX),
                    spread_radius: px(0.0),
                    inset: false,
                }])
            })
            .when(!chosen, |el| el.text_color(p.on_surface_variant.hsla()))
            .child(option.label.clone())
        };
        let segment = if interactive(n) && !chosen {
            let (sink, f, template, value) = (frame.sink.clone(), frame.clone(), n.clone(), option.value.clone());
            segment.cursor_pointer().when(!material, |el| el.hover(|s| s.text_color(p.on_surface.hsla()))).on_click(move |_, window, cx| sink(f.event(&template, EventValue::Choice(value.clone())), window, cx))
        } else {
            segment
        };
        track = track.child(segment);
    }
    track = track.children(over);
    // Keyboard: focus the control, then ← / → (in reading order) and
    // Home / End pick an option.
    if interactive(n) && !n.id.is_empty() && !n.options.is_empty() {
        let focus = focus_handle(n, frame, window, cx);
        let (sink, f, template) = (frame.sink.clone(), frame.clone(), n.clone());
        track = track.track_focus(&focus).focus(|s| s.border(px(FOCUS_RING_PX)).border_color(p.primary.with_alpha(FOCUS_RING_ALPHA).hsla())).on_key_down(move |e: &KeyDownEvent, window, cx| {
            let (count, at) = (template.options.len(), (template.index as usize).min(template.options.len() - 1));
            let rtl = mandara_i18n::language().is_rtl();
            let next = match e.keystroke.key.as_str() {
                "right" if !rtl => (at + 1).min(count - 1),
                "left" if rtl => (at + 1).min(count - 1),
                "left" | "right" => at.saturating_sub(1),
                "home" => 0,
                "end" => count - 1,
                _ => return,
            };
            cx.stop_propagation();
            if next != at {
                sink(f.event(&template, EventValue::Choice(template.options[next].value.clone())), window, cx);
            }
        });
    }
    track.into_any_element()
}

fn image(n: &Node, id: ElementId, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let w = if n.style.width > 0.0 { clamp(n.style.width, MAX_DIM_PX) } else { IMAGE_PX };
    let h = if n.style.height > 0.0 { clamp(n.style.height, MAX_DIM_PX) } else { w };
    let radius = clamp(n.style.radius, MAX_SPACE_PX);
    let whole = n.options.iter().any(|o| o.value == "fit" && o.label == "contain");
    let fit = if whole { gpui::ObjectFit::Contain } else { gpui::ObjectFit::Cover };
    let soft = p.on_surface.with_alpha(PLACEHOLDER_ALPHA).hsla();
    if n.image == 0 && n.text == CAMERA_PICTURE {
        // What the plugin's own camera sees, drawn by the host. On only while
        // it can be seen here.
        let key = ElementId::NamedChild(std::sync::Arc::new(id.clone()), frame.key.to_string().into());
        let (live, watch) = if frame.camera { super::external::camera_picture(key, &frame.plugin, window, cx) } else { (None, div().into_any_element()) };
        let shell = styled(div().id(id), &n.style).w(px(w)).h(px(h)).flex_none().flex().items_center().justify_center().rounded(px(radius)).overflow_hidden().bg(soft).relative();
        let shell = match live {
            Some(image) => shell.child(gpui::img(gpui::ImageSource::Render(image)).size_full().rounded(px(radius)).object_fit(fit)),
            None => shell.child(icon("camera", w.min(h) * OFF_ICON, p.on_surface_variant)),
        };
        return clickable(shell.child(watch), n, p, frame, window, cx);
    }
    if let Some(of) = n.text.strip_prefix(WINDOW_PICTURE).filter(|_| n.image == 0) {
        // A live picture of a window, drawn by the host: the plugin only
        // names it. Without the grant, or once it closed, a soft placeholder.
        // Captured only while it can be seen: a long list scrolls past most.
        let mut probe = None;
        let shot = of.parse().ok().filter(|_| frame.previews).and_then(|window_id| {
            let key = ElementId::NamedChild(std::sync::Arc::new(id.clone()), frame.key.to_string().into());
            let (seen, watch) = crate::window_pictures::in_view(key.clone(), window, cx);
            probe = Some(watch);
            seen.then(|| crate::window_pictures::picture(key, window_id, w, window, cx)).flatten()
        });
        let shell = styled(div().id(id), &n.style).w(px(w)).h(px(h)).flex_none().flex().rounded(px(radius)).overflow_hidden().bg(soft);
        // (A flex child keeps both sizes; a block one follows its own shape.)
        let shell = shell.children(shot.map(|image| gpui::img(gpui::ImageSource::Render(image)).size_full().rounded(px(radius)).object_fit(gpui::ObjectFit::Contain))).relative().children(probe);
        return clickable(shell, n, p, frame, window, cx);
    }
    let source = (n.image != 0).then(|| (frame.images)(n.image, cx)).flatten();
    if let Some(entry) = source.as_ref().filter(|e| whole || !e.origin.is_cached()) {
        let key = ElementId::NamedChild(std::sync::Arc::new(id.clone()), frame.key.to_string().into());
        let (seen, watch) = crate::window_pictures::in_view(key.clone(), window, cx);
        let picture = seen.then(|| private::picture(key, entry.clone(), (w, h), whole, window, cx)).flatten();
        let shell = styled(div().id(id), &n.style).w(px(w)).h(px(h)).flex_none().flex().rounded(px(radius)).overflow_hidden().relative();
        let shell = match picture {
            Some(image) => shell.child(gpui::img(gpui::ImageSource::Render(image)).size_full().rounded(px(radius)).object_fit(fit)),
            None => shell.bg(soft),
        };
        return clickable(shell.child(watch), n, p, frame, window, cx);
    }
    let drawn = source.and_then(|entry| {
        let path = entry.path;
        // Decoded once at the physical size it is drawn at, by the shared
        // bounded thumbnail worker (cached on disk, never full size here).
        let scale = window.scale_factor();
        let job = (path, crate::wallpaper::fit_size(w * scale), crate::wallpaper::fit_size(h * scale) | crate::wallpaper::FIT_JOB);
        let thumbs = crate::wallpaper::thumbnails(cx);
        let ready = thumbs.read(cx).get_job(&job).cloned();
        if ready.is_none() && !thumbs.read(cx).failed_job(&job) {
            redraw_when_made(window, &thumbs, cx);
            thumbs.update(cx, |t, cx| t.request_jobs([job], cx));
        }
        ready
    });
    if let Some(path) = &drawn {
        remember_shown(window.window_handle().window_id(), &id, path, cx);
    }
    let shell = styled(div().id(id), &n.style).w(px(w)).h(px(h)).flex_none().rounded(px(radius)).overflow_hidden();
    // A soft placeholder until the picture is decoded; none behind it after
    // (pictures with transparency keep their own shape).
    let shell = match drawn {
        Some(path) => shell.child(gpui::img(path).size_full().rounded(px(radius)).object_fit(gpui::ObjectFit::Cover)),
        None => shell.bg(soft),
    };
    clickable(shell, n, p, frame, window, cx)
}

/// Picture elements remembered by [`remember_shown`]; past it the map
/// starts over and lets go of its pictures (one still on screen is read
/// again on its next draw).
const MAX_SHOWN_PICTURES: usize = 256;

/// A plugin image element in one window: one plugin's bar draws the same
/// element ids on every monitor, each at its own scale.
type ShownKey = (gpui::WindowId, ElementId);

thread_local! {
    /// The fitted picture each plugin image element drew last.
    static SHOWN: std::cell::RefCell<std::collections::HashMap<ShownKey, PathBuf>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Records that element `id` draws `path` in `window`. The picture it drew
/// before leaves GPUI's image cache and the atlases unless another element
/// still draws it: a view showing album covers kept every cover it ever
/// showed. Bars on monitors with different scales draw their own copies
/// under the same ids, so each window's are its own, and a closed window's
/// (a floating panel docked again, a monitor unplugged) go too.
fn remember_shown(window: gpui::WindowId, id: &ElementId, path: &std::path::Path, cx: &mut App) {
    let gone = SHOWN.with_borrow_mut(|shown| supersede(shown, (window, id.clone()), path, || cx.windows().iter().map(|w| w.window_id()).collect()));
    if !gone.is_empty() {
        // Deferred: the window being drawn is reached only outside its update.
        cx.defer(move |cx| {
            for old in &gone {
                crate::image_cache::forget_path(old, cx);
            }
        });
    }
}

/// [`remember_shown`]'s bookkeeping: `id` now draws `path`. Returns the
/// pictures no element draws any more: the one `id` drew before, and those
/// of windows no longer open (`open` lists them, asked only when a picture
/// changes, so a redraw costs one lookup and no allocation).
fn supersede(shown: &mut std::collections::HashMap<ShownKey, PathBuf>, id: ShownKey, path: &std::path::Path, open: impl FnOnce() -> Vec<gpui::WindowId>) -> Vec<PathBuf> {
    if shown.get(&id).is_some_and(|p| p == path) {
        return Vec::new();
    }
    let open = open();
    let mut gone = Vec::new();
    shown.retain(|(window, _), p| {
        let keep = open.contains(window);
        if !keep {
            gone.push(std::mem::take(p));
        }
        keep
    });
    if shown.len() >= MAX_SHOWN_PICTURES && !shown.contains_key(&id) {
        gone.extend(std::mem::take(shown).into_values());
    }
    gone.extend(shown.insert(id, path.to_path_buf()));
    gone.sort_unstable();
    gone.dedup();
    gone.retain(|p| !shown.values().any(|q| q == p));
    gone
}

/// Most views remembered as waiting for a picture at once (each redraw
/// asks again while it still waits).
const MAX_WAITING_VIEWS: usize = 32;

thread_local! {
    /// The views drawing a picture the thumbnail worker hasn't made yet, and
    /// the one observer that redraws them when it finishes something.
    static WAITING: std::cell::RefCell<(Option<gpui::Subscription>, smallvec::SmallVec<[gpui::EntityId; 4]>)> = const { std::cell::RefCell::new((None, smallvec::SmallVec::new_const())) };
}

/// Redraws the view being rendered once the thumbnail worker finishes a
/// job. Each waiting view is notified once, then forgotten.
pub(crate) fn redraw_when_made(window: &Window, thumbs: &gpui::Entity<crate::wallpaper::Thumbnails>, cx: &mut App) {
    let view = window.current_view();
    let observing = WAITING.with(|w| {
        let mut w = w.borrow_mut();
        if !w.1.contains(&view) {
            if w.1.len() >= MAX_WAITING_VIEWS {
                w.1.remove(0);
            }
            w.1.push(view);
        }
        w.0.is_some()
    });
    if !observing {
        let subscription = cx.observe(thumbs, |_, cx| {
            let views = WAITING.with(|w| std::mem::take(&mut w.borrow_mut().1));
            for view in views {
                if cx.entity_alive(view) {
                    cx.notify(view);
                }
            }
        });
        WAITING.with(|w| w.borrow_mut().0 = Some(subscription));
    }
}

fn canvas_marks(n: &Node, id: ElementId, p: &MandaraPalette) -> AnyElement {
    let h = if n.style.height > 0.0 { clamp(n.style.height, MAX_DIM_PX) } else { CANVAS_H_PX };
    // Without a width a canvas fills its parent (charts span their card).
    let el = styled(div().id(id), &n.style).relative().h(px(h)).flex_none();
    let mut el = if n.style.width > 0.0 { el.w(px(clamp(n.style.width, MAX_DIM_PX))) } else { el.w_full().min_w(px(CANVAS_MIN_W_PX)) };
    let mut lines: Vec<(Mark, Color)> = Vec::new();
    for m in &n.marks {
        let color = tone_color(m.tone, p).with_alpha(if m.opacity > 0.0 && m.opacity.is_finite() { m.opacity.min(1.0) } else { 1.0 });
        let (x, y) = (unit(m.x), unit(m.y));
        match m.shape {
            Shape::Rect | Shape::Ellipse => {
                let (mw, mh) = (unit(m.width).min(1.0 - x), unit(m.height).min(1.0 - y));
                let shape = div().absolute().left(relative(x)).top(relative(y)).w(relative(mw)).h(relative(mh)).bg(color.hsla());
                el = el.child(if m.shape == Shape::Ellipse { shape.rounded_full() } else { shape.rounded(px(clamp(m.radius, MAX_SPACE_PX))) });
            }
            Shape::Line => lines.push((*m, color)),
        }
    }
    if !lines.is_empty() {
        el = el.child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let size = bounds.size;
                    for (m, color) in &lines {
                        let mut path = PathBuilder::stroke(px(LINE_PX));
                        let at = |fx: f32, fy: f32| point(bounds.origin.x + size.width * unit(fx), bounds.origin.y + size.height * unit(fy));
                        path.move_to(at(m.x, m.y));
                        path.line_to(at(m.x + m.width, m.y + m.height));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color.hsla());
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
    }
    el.into_any_element()
}

/// A mark coordinate clamped to the canvas.
fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// A virtual list: `index` rows of a uniform height; the plugin sends the
/// rows `value .. value + children` and gets a `range` event when the rows
/// on screen move outside them. Rows not sent yet draw as placeholders.
#[allow(clippy::too_many_arguments)]
fn list(view: &Rc<View>, n: &Node, i: u32, depth: u32, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let count = n.index.min(mandara_plugins::extension::MAX_LIST_ROWS) as usize;
    let start = if n.value.is_finite() && n.value > 0.0 { n.value as usize } else { 0 };
    // At least a readable row: tiny rows would put thousands on screen.
    let row_h = if n.style.min_height > 0.0 { clamp(n.style.min_height, MAX_DIM_PX).max(LIST_MIN_ROW_PX) } else { LIST_ROW_H_PX };
    let h = if n.style.height > 0.0 { clamp(n.style.height, MAX_DIM_PX) } else { SCROLL_H_PX };
    let asked = window.use_keyed_state(frame.state_key(n, "range"), cx, |_, _| Rc::new(Cell::new((u32::MAX, 0u32))));
    let asked = asked.read(cx).clone();
    let (view, frame2, palette, template) = (view.clone(), frame.clone(), p.clone(), n.clone());
    let sent = n.children.len();
    // GPUI sizes the rows by drawing one of them on its own: measure the
    // first row the plugin sent (all rows are the same size), so that probe
    // is covered and never mistaken for the rows on screen.
    let probe = start.min(count.saturating_sub(1));
    let on_screen = ((h / row_h).ceil() as usize).clamp(1, count.max(1));
    let bar = window.use_keyed_state(frame.state_key(n, "scrollbar"), cx, |_, _| (gpui::UniformListScrollHandle::new(), ScrollbarState::new()));
    let (scroll, state) = bar.read(cx).clone();
    let handle = scroll.0.borrow().base_handle.clone();
    let rows = uniform_list(frame.element_id(n, i as usize), count, move |range: Range<usize>, window, cx| {
        if let Some(want) = range_request(&range, start, sent, probe, on_screen)
            && asked.get() != want
        {
            asked.set(want);
            let (sink, event) = (frame2.sink.clone(), frame2.event(&template, EventValue::Range(want)));
            window.defer(cx, move |window, cx| sink(event, window, cx));
        }
        let mut drawn = 0;
        range
            .map(|row| {
                let shown = row.checked_sub(start).and_then(|k| template.children.get(k)).copied();
                let body = match shown {
                    Some(child) => node(&view, child, depth + 1, &palette, &frame2, &mut drawn, window, cx),
                    None => div().w_full().h(px(row_h * PLACEHOLDER_FILL)).rounded(px(tokens::SM)).bg(palette.on_surface.with_alpha(PLACEHOLDER_ALPHA).hsla()).into_any_element(),
                };
                // A row the plugin marks `grow` fills the list's width.
                div().id(row).h(px(row_h)).w_full().row().items_center().child(body).into_any_element()
            })
            .collect::<Vec<_>>()
    })
    .with_width_from_item(Some(probe))
    .track_scroll(&scroll)
    .size_full();
    // In a column with less room than that, it shrinks and scrolls.
    crate::scrollbar::with_scrollbar(rows, &handle, &state, p).h(px(h)).min_h(px(0.0)).w_full().into_any_element()
}

/// The `range` a virtual list's row callback asks the plugin for, if any:
/// rows `range` are wanted and the plugin sent `sent` rows from `start`.
/// GPUI also calls the callback for the single row `probe` to measure it;
/// while more than one row is `on_screen`, that probe isn't what's shown.
fn range_request(range: &Range<usize>, start: usize, sent: usize, probe: usize, on_screen: usize) -> Option<(u32, u32)> {
    let covered = range.start >= start && range.end <= start + sent;
    let is_probe = on_screen > 1 && range.len() == 1 && range.start == probe;
    (!covered && !is_probe).then(|| (range.start as u32, range.len() as u32))
}

/// How much of a placeholder row's height its bar fills.
const PLACEHOLDER_FILL: f32 = 0.6;

/// Whether a plugin meter should span its parent's width.
fn meter_fills_parent(style_width: f32) -> bool {
    !style_width.is_finite() || style_width <= 0.0
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    use super::*;

    thread_local! {
        static HEARD: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A card with an action, and in it a button and a part that only opens
    /// the plugin's panel.
    struct Parts;
    impl gpui::Render for Parts {
        fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let node = |id: &str, kind, action: &str, options: &[(&str, &str)], children| Node {
                id: id.into(), kind, text: String::new(), hint: String::new(), action: action.into(), value: 0.0, min: 0.0, max: 0.0, step: 0.0, index: 0, children,
                style: Style { width: 0.0, height: 0.0, min_width: 0.0, min_height: 0.0, padding: 0.0, gap: 0.0, radius: 0.0, size: 0.0, grow: false, bold: false, align: Align::Auto, tone: Tone::Normal },
                options: options.iter().map(|(v, l)| mandara_plugins::wasm::OptionItem { value: (*v).into(), label: (*l).into() }).collect(),
                image: 0, marks: Vec::new(), disabled: false,
            };
            let nodes = vec![node("card", Kind::Card, "card", &[], vec![1, 2]), node("button", Kind::Button, "button", &[], Vec::new()), node("app", Kind::Icon, "", &[("panel", "click")], Vec::new())];
            let sink: Sink = Rc::new(|event, _, _| HEARD.with_borrow_mut(|h| h.push(event.action)));
            let context = RenderContext { surface: mandara_plugins::wasm::SurfaceKind::Bar, outlet: String::new(), instance: String::new(), width: 0.0, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() };
            let frame = Frame { key: "test".into(), context, passive: sink.clone(), sink, images: Rc::new(|_, _| None), plugin: "test".into(), previews: false, camera: false, emoji: None };
            let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
            render(View { nodes, root: 0, focus: String::new() }, &palette, &frame, window, cx)
        }
    }

    /// One press of Enter, down and up.
    fn enter(window: &mut Window, cx: &mut App) {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.dispatch_event(gpui::PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false }), cx);
        window.dispatch_event(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
    }

    #[test]
    fn enter_presses_only_the_part_with_the_focus_and_once() {
        crate::test_app::run(&[|cx| {
            let window = cx.open_window(gpui::WindowOptions::default(), |_, cx| cx.new(|_| Parts)).unwrap();
            // (Without the view, which each drawing updates.)
            gpui::AnyWindowHandle::from(window)
                .update(cx, |_, window, cx| {
                    for heard in [&["card"][..], &["button"], &[]] {
                        window.draw(cx).clear(cx);
                        window.focus_next(cx);
                        window.draw(cx).clear(cx);
                        enter(window, cx);
                        assert_eq!(HEARD.take(), heard);
                    }
                })
                .unwrap();
        }]);
    }

    thread_local! {
        static VIEWPORTS: std::cell::RefCell<Vec<gpui::ScrollHandle>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A list and a scroll area of 240 px, each in a column of 180 px with a
    /// header of 40 px above it.
    struct Bounded;
    impl gpui::Render for Bounded {
        fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let node = |id: &str, kind, height: f32, min_height: f32, index, children| Node {
                id: id.into(), kind, text: String::new(), hint: String::new(), action: String::new(), value: 0.0, min: 0.0, max: 0.0, step: 0.0, index, children,
                style: Style { height, min_height, ..bare_style() },
                options: Vec::new(), image: 0, marks: Vec::new(), disabled: false,
            };
            let nodes = vec![
                node("both", Kind::Column, 0.0, 0.0, 0, vec![1, 4]),
                node("one", Kind::Column, 180.0, 0.0, 0, vec![2, 3]),
                node("head", Kind::Column, 0.0, 40.0, 0, Vec::new()),
                node("list", Kind::List, 240.0, 0.0, 20, Vec::new()),
                node("other", Kind::Column, 180.0, 0.0, 0, vec![5, 6]),
                node("head2", Kind::Column, 0.0, 40.0, 0, Vec::new()),
                node("area", Kind::Scroll, 240.0, 0.0, 0, vec![7]),
                node("tall", Kind::Column, 0.0, 500.0, 0, Vec::new()),
            ];
            let sink: Sink = Rc::new(|_, _, _| {});
            let context = RenderContext { surface: mandara_plugins::wasm::SurfaceKind::Panel, outlet: String::new(), instance: String::new(), width: 0.0, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() };
            let frame = Frame { key: "test".into(), context, passive: sink.clone(), sink, images: Rc::new(|_, _| None), plugin: "test".into(), previews: false, camera: false, emoji: None };
            let (list, area) = (nodes[3].clone(), frame.element_id(&nodes[6], 6));
            let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
            let drawn = render(View { nodes, root: 0, focus: String::new() }, &palette, &frame, window, cx);
            // The handles the two keep.
            let list = window.use_keyed_state(frame.state_key(&list, "scrollbar"), cx, |_, _| -> (gpui::UniformListScrollHandle, Rc<ScrollbarState>) { panic!("the list has none") });
            let area = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(area), "scrollbar".into()), cx, |_, _| -> (gpui::ScrollHandle, Rc<ScrollbarState>) { panic!("the area has none") });
            VIEWPORTS.set(vec![list.read(cx).0.0.borrow().base_handle.clone(), area.read(cx).0.clone()]);
            drawn
        }
    }

    #[test]
    fn what_scrolls_shrinks_into_the_room_its_column_leaves() {
        crate::test_app::run(&[|cx| {
            let window = cx.open_window(gpui::WindowOptions::default(), |_, cx| cx.new(|_| Bounded)).unwrap();
            gpui::AnyWindowHandle::from(window)
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    for (handle, content) in VIEWPORTS.take().iter().zip([20.0 * LIST_ROW_H_PX, 500.0]) {
                        let (tall, below) = (f32::from(handle.bounds().size.height), f32::from(handle.max_offset().y));
                        assert!((tall - 140.0).abs() < 1.0, "{tall} px tall");
                        assert!((below - (content - 140.0)).abs() < 1.0, "its end scrolls into view: {below}");
                    }
                })
                .unwrap();
        }]);
    }

    #[test]
    fn an_app_icon_is_named_by_its_id_never_a_path() {
        assert_eq!(app_icon_id("app:org.mozilla.firefox"), Some("org.mozilla.firefox"));
        assert_eq!(app_icon_id("app:Visual Studio Code"), Some("Visual Studio Code"));
        for bad in ["app:", "app:/home/me/private.png", "app:../../private", "app:a\\b", "volume"] {
            assert_eq!(app_icon_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_replaced_picture_is_forgotten_once_nothing_draws_it() {
        let mut shown = std::collections::HashMap::new();
        let window = gpui::WindowId::from(1);
        let open = || vec![window];
        let (a, b) = ((window, ElementId::Name("media#3".into())), (window, ElementId::Name("other#1".into())));
        let (one, two) = (std::path::Path::new("/c/cover-1.jpg"), std::path::Path::new("/c/cover-2.jpg"));
        let none: Vec<PathBuf> = Vec::new();
        assert_eq!(supersede(&mut shown, a.clone(), one, open), none, "the first picture replaces nothing");
        assert_eq!(supersede(&mut shown, a.clone(), one, || unreachable!("a redraw asks nothing")), none, "redrawing the same picture");
        assert_eq!(supersede(&mut shown, b.clone(), one, open), none);
        assert_eq!(supersede(&mut shown, a, two, open), none, "another element still draws cover 1");
        assert_eq!(supersede(&mut shown, b, two, open), vec![one.to_path_buf()], "nothing draws cover 1 any more");
        assert_eq!(shown.len(), 2);
        let mut forgotten = Vec::new();
        for i in 0..MAX_SHOWN_PICTURES + 1 {
            forgotten.extend(supersede(&mut shown, (window, ElementId::Name(format!("v#{i}").into())), std::path::Path::new(&format!("/c/v{i}.jpg")), open));
        }
        assert!(shown.len() <= MAX_SHOWN_PICTURES, "bounded: {}", shown.len());
        assert!(forgotten.contains(&two.to_path_buf()) && forgotten.contains(&std::path::PathBuf::from("/c/v0.jpg")), "starting over lets go of the pictures it held");
    }

    /// One plugin's bar on two monitors at different scales: the same
    /// element draws a copy fitted for each, and neither evicts the other.
    #[test]
    fn bars_on_monitors_with_different_scales_keep_their_own_copies() {
        let mut shown = std::collections::HashMap::new();
        let cover = ElementId::Name("plg-media-0#7".into());
        let (laptop, external) = (gpui::WindowId::from(1), gpui::WindowId::from(2));
        let (at_1_5, at_1) = (std::path::Path::new("/c/fit72x72-cover.jpg"), std::path::Path::new("/c/fit48x48-cover.jpg"));
        let both = || vec![laptop, external];
        for _ in 0..3 {
            assert!(supersede(&mut shown, (laptop, cover.clone()), at_1_5, both).is_empty());
            assert!(supersede(&mut shown, (external, cover.clone()), at_1, both).is_empty(), "redraws never evict the other monitor's copy");
        }
        // A new cover on one monitor lets go of that monitor's old copy only.
        let next = std::path::Path::new("/c/fit72x72-next.jpg");
        assert_eq!(supersede(&mut shown, (laptop, cover), next, both), vec![at_1_5.to_path_buf()]);
    }

    /// A floating panel docked again: its window closes, and the picture it
    /// drew goes once the bar draws another, even under the same element id.
    #[test]
    fn a_closed_windows_pictures_are_let_go() {
        let mut shown = std::collections::HashMap::new();
        let cover = ElementId::Name("plg-media-0#7".into());
        let (bar, floating) = (gpui::WindowId::from(1), gpui::WindowId::from(2));
        let (a, b) = (std::path::Path::new("/c/a.jpg"), std::path::Path::new("/c/b.jpg"));
        assert!(supersede(&mut shown, (bar, cover.clone()), a, || vec![bar, floating]).is_empty());
        assert!(supersede(&mut shown, (floating, cover.clone()), a, || vec![bar, floating]).is_empty());
        // The floating window closes; the bar moves on to cover B.
        assert_eq!(supersede(&mut shown, (bar, cover.clone()), b, || vec![bar]), vec![a.to_path_buf()], "nothing open draws A");
        assert_eq!(shown.len(), 1, "the closed window's entry is gone");
        // A closed window's picture still drawn by an open one stays.
        let other = gpui::WindowId::from(3);
        assert!(supersede(&mut shown, (other, cover.clone()), b, || vec![bar, other]).is_empty());
        // The bar's window closes too: B, still drawn in window 3, stays.
        assert!(supersede(&mut shown, (other, ElementId::Name("x#1".into())), a, || vec![other]).is_empty(), "B is still drawn in window 3");
        assert_eq!(shown.len(), 2);
    }

    /// One frame of a list: GPUI's sizing probe, then the rows on screen.
    fn frame(start: usize, sent: usize, on_screen: usize, visible: Range<usize>) -> Vec<(u32, u32)> {
        let probe = start.min(99);
        [probe..probe + 1, visible].iter().filter_map(|r| range_request(r, start, sent, probe, on_screen)).collect()
    }

    #[test]
    fn the_sizing_probe_is_never_reported_as_the_visible_rows() {
        // Issue #188: rows 0..8 sent, scrolled to row 10, four rows on screen.
        assert_eq!(frame(0, 8, 4, 10..14), [(10, 4)]);
        // The plugin answers with rows 10..18: nothing more is asked, and
        // row 0 is never requested again.
        assert_eq!(frame(10, 8, 4, 10..14), []);
        // Nothing sent yet: the probe still asks for nothing.
        assert_eq!(frame(0, 0, 4, 0..4), [(0, 4)]);
    }

    #[test]
    fn a_one_row_viewport_still_gets_its_range() {
        assert_eq!(range_request(&(10..11), 0, 8, 0, 1), Some((10, 1)));
        assert_eq!(range_request(&(0..1), 0, 0, 0, 1), Some((0, 1)));
        assert_eq!(range_request(&(3..4), 0, 8, 0, 4), None, "covered rows ask nothing");
    }

    #[test]
    fn a_slider_stands_up_on_a_side_bar_or_where_it_is_taller_than_wide() {
        let of = |width, height, side_bar| upright_length(&Style { width, height, ..bare_style() }, side_bar);
        assert_eq!(of(0.0, 0.0, true), Some(BAR_SLIDER_PX));
        assert_eq!(of(0.0, 140.0, true), Some(140.0));
        assert_eq!(of(24.0, 0.0, true), None, "a width alone lies down");
        assert_eq!(of(24.0, 120.0, false), Some(120.0));
        for (width, height) in [(0.0, 0.0), (0.0, 40.0), (120.0, 0.0), (120.0, 24.0), (f32::NAN, 40.0)] {
            assert_eq!(of(width, height, false), None, "{width} x {height}");
        }
    }

    /// Issue #248: explicit meter width must not be overridden by `w_full()`.
    #[test]
    fn meter_fills_parent_only_without_explicit_width() {
        assert!(meter_fills_parent(0.0));
        assert!(meter_fills_parent(-1.0));
        assert!(meter_fills_parent(f32::NAN));
        assert!(meter_fills_parent(f32::INFINITY));
        assert!(!meter_fills_parent(80.0));
        assert!(!meter_fills_parent(20.0));
    }

    #[test]
    fn plugin_buttons_keep_their_own_hover_instead_of_surface_wash() {
        for dark in [false, true] {
            let p = mandara_theme::engine::default_palette(dark);
            let (bg, fg, hover) = button_colors(Tone::Accent, p.primary, &p, true);
            assert_eq!(bg, Some(p.primary));
            assert_eq!(fg, p.on_primary);
            assert_eq!(hover, p.primary.mix(p.on_primary, BUTTON_HOVER_MIX));
            assert!(hover.alpha() > 0.99, "accent button hover stays opaque, not a translucent surface wash");

            let (_, _, idle_hover) = button_colors(Tone::Accent, p.primary, &p, false);
            assert_eq!(idle_hover, p.primary, "non-interactive buttons keep their resting fill");

            let (muted_bg, _, muted_idle) = button_colors(Tone::Muted, p.on_surface_variant, &p, false);
            assert_eq!(muted_bg, None);
            assert_eq!(muted_idle.alpha(), 0.0);
        }

        assert!(!uses_generic_hover(Kind::Button));
        assert!(uses_generic_hover(Kind::Card));
        assert!(uses_generic_hover(Kind::Toggle));
    }
}
