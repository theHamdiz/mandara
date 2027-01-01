//! What went wrong, or is worth knowing, inside a panel: one plain sentence,
//! the cause under it, and the way out as a button.
//!
//! - **Mandara** and **Liquid glass**: a soft wash of the kind's colour with
//!   a fine edge (on glass its lit rim); the words stay in the text colours
//!   and only the icon carries the colour.
//! - **Material 3**: a card of the highest surface with the kind's icon on a
//!   round badge in its container colours, and a text button.

use std::rc::Rc;

use gpui::{AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use super::glass::Lit as _;
use super::shapes::Shape;
use crate::bidi::Bidi as _;
use crate::icons::icon;
use crate::kit::text;
use crate::m3;

/// Corners, padding, gaps and icon: Mandara's, then Material's.
const RADIUS: (f32, f32) = (12.0, m3::CORNER_L);
const PAD_X: (f32, f32) = (12.0, 16.0);
const PAD_Y: (f32, f32) = (10.0, 12.0);
const GAP: (f32, f32) = (10.0, 12.0);
const ICON: f32 = 16.0;
/// Material's badge behind the icon.
const BADGE: f32 = 32.0;
/// A line of text; Mandara's icon is centred on the first.
const LINE: (f32, f32) = (18.0, 20.0);
/// The wash and its edge (dark, light theme).
const WASH: (f32, f32) = (0.12, 0.09);
const EDGE: (f32, f32) = (0.22, 0.26);
/// A button that leaves the words less than this goes below them.
const WORDS_MIN_W: f32 = 184.0;
const BUTTON_H: (f32, f32) = (28.0, 36.0);
const BUTTON_PAD: f32 = 12.0;
/// The space above and below the words of Material's smaller text.
const MATERIAL_INSET: f32 = 2.0;
/// The most lines of the cause; a server may send a page.
const LINES: usize = 4;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
    Success,
}

impl Level {
    const fn icon(self) -> &'static str {
        match self {
            Level::Error => "alert",
            Level::Warning => "alert",
            Level::Info => "info",
            Level::Success => "check",
        }
    }

    fn accent(self, p: &MandaraPalette) -> Color {
        match self {
            Level::Error => p.urgent_coral,
            Level::Warning => p.warning_amber,
            Level::Info => p.primary,
            Level::Success => p.success_emerald,
        }
    }

    /// Material's container of this kind and what is drawn on it.
    fn tone(self, p: &MandaraPalette) -> m3::Tone {
        let of = |accent: Color| {
            let (bg, fg) = super::tonal::container(accent, p.is_dark);
            m3::Tone { bg, fg }
        };
        match self {
            Level::Error => m3::Tone::error_container(p),
            Level::Info => m3::Tone::secondary_container(p),
            Level::Warning | Level::Success => of(self.accent(p)),
        }
    }
}

/// A notice, drawn by [`Notice::draw`].
pub struct Notice {
    kind: Level,
    icon: &'static str,
    title: Option<SharedString>,
    text: SharedString,
    action: Option<Action>,
    fixed: Option<usize>,
    lines: usize,
    below: Option<(AnyElement, f32)>,
}

struct Action {
    id: &'static str,
    label: SharedString,
    run: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// A notice saying `text`.
pub fn notice(kind: Level, text: impl Into<SharedString>) -> Notice {
    Notice { kind, icon: kind.icon(), title: None, text: text.into(), action: None, fixed: None, lines: LINES, below: None }
}

/// Lines of a message worth reading whole: a compiler's, a system tool's.
pub const ERROR_LINES: usize = 24;

/// The height of a notice of `lines` lines without a title.
pub fn height(lines: usize) -> f32 {
    let of = |line: f32, pad: f32, inset: f32| lines as f32 * line + pad * 2.0 + inset * 2.0;
    m3::or(of(LINE.0, PAD_Y.0, 0.0), of(m3::BODY_MEDIUM.line, PAD_Y.1, MATERIAL_INSET).max(BADGE + PAD_Y.1 * 2.0))
}

impl Notice {
    /// What failed, above the cause.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = name;
        self
    }

    /// At most `lines` of text, where more of it matters.
    pub fn lines(mut self, lines: usize) -> Self {
        self.lines = lines;
        self
    }

    /// As tall as `lines` of text, whatever it says: [`height`]. For panels
    /// that work out their height before they are drawn.
    pub fn fixed(mut self, lines: usize) -> Self {
        self.fixed = Some(lines);
        self
    }

    /// `what` under the words, `h` tall with the space above it.
    pub fn below(mut self, what: impl IntoElement, h: f32) -> Self {
        self.below = Some((what.into_any_element(), h));
        self
    }

    /// The way out of it.
    pub fn action(mut self, id: &'static str, label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action = Some(Action { id, label: label.into(), run: Rc::new(run) });
        self
    }

    pub fn draw(self, p: &MandaraPalette) -> Div {
        let material = m3::on();
        let pick = |(own, material): (f32, f32)| px(m3::or(own, material));
        let accent = crate::plugins::panel_fx::readable(self.kind.accent(p), p);
        let radius = px(crate::style::radius(f32::from(pick(RADIUS))));
        let soft = if self.title.is_some() { p.on_surface_variant } else { p.on_surface };
        let share = |(dark, light): (f32, f32)| if p.is_dark { dark } else { light };
        let below_h = self.below.as_ref().map_or(0.0, |(_, h)| *h);
        let below = self.below;
        let words = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .when_some(self.title, |el, title| {
                let line = if material { m3::set(div(), m3::TITLE_SMALL) } else { div().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD) };
                el.child(line.line_height(pick(LINE)).text_color(p.on_surface.hsla()).child(crate::bidi::paragraph(title)))
            })
            .child(
                if material { m3::set(div(), m3::BODY_MEDIUM) } else { div().text_size(px(text::body_s())).line_height(px(LINE.0)) }
                    .text_color(soft.hsla())
                    .clamp_text(self.fixed.unwrap_or(self.lines))
                    .child(crate::bidi::paragraph(self.text)),
            )
            .children(below.map(|(el, h)| div().h(px(h)).flex().flex_col().justify_end().cross_start().child(el)));
        let said = div()
            .flex_1()
            .min_w(px(WORDS_MIN_W))
            .row()
            .items_start()
            .gap(pick(GAP))
            .when(material, |el| el.items_center())
            .child(match material {
                true => m3::badge(Shape::Circle, BADGE, self.kind.tone(p), self.icon),
                false => div().h(pick(LINE)).flex_none().flex().items_center().child(icon(self.icon, ICON, accent)),
            })
            .child(words.when(material, |el| el.py(px(MATERIAL_INSET))));
        div()
            .w_full()
            .flex_none()
            .when_some(self.fixed, |el, lines| el.h(px(height(lines) + below_h)))
            .rounded(radius)
            .map(|el| if material { el.bg(m3::Tone::surface_highest(p).bg.hsla()) } else { el.bg(accent.with_alpha(share(WASH)).hsla()).when(!crate::style::glass_controls(), |el| el.border_1().border_color(accent.with_alpha(share(EDGE)).hsla())).lit(radius) })
            .px(pick(PAD_X))
            .py(pick(PAD_Y))
            .row()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_x(pick(GAP))
            .gap_y(px(crate::kit::tokens::XS))
            .child(said)
            .children(self.action.map(|action| {
                let ink = crate::plugins::panel_fx::readable(p.primary, p);
                let hover = ink.with_alpha(if material { m3::HOVER } else { share(WASH) }).hsla();
                let label = if material { m3::set(div(), m3::LABEL_LARGE) } else { div().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD) };
                let button = label
                    .id(action.id)
                    .role(Role::Button)
                    .aria_label(action.label.clone())
                    .h(pick(BUTTON_H))
                    .flex_none()
                    .px(px(BUTTON_PAD))
                    // Its words line up with the edge; the hover reaches past.
                    .mr(px(-BUTTON_PAD / 2.0))
                    .row()
                    .items_center()
                    .rounded_full()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(ink.hsla())
                    .hover(move |s| s.bg(hover))
                    .child(crate::bidi::paragraph(action.label));
                crate::plugins::panel_fx::controls::action(button, p, action.run)
            }))
    }
}
