//! Grouped lists: the macOS-style building blocks Studio's system pages
//! share, so About, Maintenance, Profiles, Privacy and the hardware pages
//! read as one calm design.
//!
//! * [`section`]: a small header (title, caption, controls at the end)
//!   over an inset [`group`].
//! * [`group`]: one surface in the card design picked under Themes →
//!   Components, its rows divided by inset hairlines (no stacked cards).
//! * [`Row`]: a bare icon, a title over a muted caption and its
//!   controls at the end; on a narrow page the controls drop under the
//!   text instead of squeezing it.
//! * [`status`]: a dot and a word: the one place a row shows a colour.
//!
//! In Material 3 a group is an expressive list instead: every row a
//! [`segment`] of its own, a hair apart, with the group's large corners at
//! its ends.

use gpui::{
    AnyElement, Div, FontWeight, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui;
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};
use mandara_ui::components::surfaces::Surface as _;
use mandara_ui::icons::icon;
use mandara_ui::m3;
use mandara_ui::style::ClipRounded as _;

use crate::tokens::*;

/// The gap between two segments of a Material list.
pub(super) const SEGMENT_GAP_PX: f32 = m3::LIST_GAP;

/// `row` as the `index`th of a Material list's `count` segments.
pub(super) fn segment(row: impl IntoElement, index: usize, count: usize, p: &MandaraPalette) -> Div {
    div()
        .w_full()
        .flex_none()
        .with_corners(m3::segment_corners(index, count))
        .bg(p.surface_container.hsla())
        .clip_rounded()
        .child(row)
}

/// The least height of a row and its padding above and below.
fn row_heights() -> (f32, f32) {
    if m3::on() { (MATERIAL_ROW_MIN_H_PX, MATERIAL_ROW_PAD_Y_PX) } else { (GROUP_ROW_MIN_H_PX, GROUP_ROW_PAD_Y_PX) }
}

/// A row's title, in `el`.
pub(super) fn titled(el: Div) -> Div {
    if m3::on() { m3::set(el, m3::BODY_LARGE) } else { el.text_size(px(TEXT_13_5_PX)).font_weight(FontWeight::MEDIUM) }
}

/// The quiet words under it.
pub(super) fn captioned(el: Div, p: &MandaraPalette) -> Div {
    let el = el.text_color(p.on_surface_variant.hsla());
    if m3::on() { m3::set(el, m3::BODY_MEDIUM) } else { el.text_size(px(TEXT_12_PX)).line_height(px(CAPTION_LINE_PX)) }
}

/// A section's title, in `el`.
pub(super) fn section_title(el: Div, p: &MandaraPalette) -> Div {
    if m3::on() { m3::set(el, m3::TITLE_SMALL).text_color(p.primary.hsla()) } else { el.text_size(px(TEXT_15_PX)).font_weight(FontWeight::SEMIBOLD) }
}

/// A group's corner radius: the card design's, or Studio's own.
pub(super) fn radius() -> f32 {
    mandara_ui::style::studio_card_metrics().map_or(GROUP_RADIUS_PX, |(r, _)| r)
}

/// An inset group: `rows` on one surface, divided by hairlines that start
/// after the rows' icons (`inset`: they have one).
pub(super) fn group(rows: Vec<AnyElement>, inset: bool, p: &MandaraPalette) -> Div {
    if m3::on() {
        let count = rows.len();
        let rows = rows.into_iter().enumerate().map(|(i, row)| segment(row, i, count, p));
        return div().w_full().row().flex_col().gap(px(SEGMENT_GAP_PX)).children(rows);
    }
    let line = hairline(p);
    let start = if inset {
        GROUP_ROW_PAD_X_PX + GROUP_MARK_PX + GROUP_ROW_GAP_PX
    } else {
        GROUP_ROW_PAD_X_PX
    };
    let mut body = div()
        .clipped_card_surface(radius(), Fill(p.surface_container, None), Vec::new(), p)
        .row()
        .flex_col();
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            body = body.child(
                div()
                    .w_full()
                    .pad_start(px(start))
                    .child(div().h(px(BORDER_1_PX)).w_full().bg(line)),
            );
        }
        body = body.child(row);
    }
    body
}

/// The hairline between rows and above a group's footer.
pub(super) fn hairline(p: &MandaraPalette) -> gpui::Hsla {
    p.on_surface
        .with_alpha(if p.is_dark {
            GROUP_HAIRLINE_DARK_ALPHA
        } else {
            GROUP_HAIRLINE_LIGHT_ALPHA
        })
        .hsla()
}

/// A group's header: the title, an optional caption and controls at the
/// end, aligned with the rows' text.
pub(super) fn header(
    title: impl Into<SharedString>,
    caption: Option<SharedString>,
    trailing: Vec<AnyElement>,
    p: &MandaraPalette,
) -> AnyElement {
    div()
        .row()
        .flex_wrap()
        .items_end()
        .gap(px(SPACE_12_PX))
        .px(px(SPACE_4_PX))
        .child(
            div()
                .flex_1()
                .min_w(px(DIM_200_PX))
                .row()
                .flex_col()
                .cross_start()
                .gap(px(SPACE_3_PX))
                .child(section_title(div(), p).child(mandara_ui::bidi::paragraph(title.into())))
                .when_some(caption, |el, c| {
                    el.child(
                        div()
                            .max_w(px(TEXT_MEASURE_PX))
                            .text_size(px(TEXT_12_5_PX))
                            .line_height(px(LEADING_17_PX))
                            .text_color(p.on_surface_variant.hsla())
                            .child(mandara_ui::bidi::paragraph(c)),
                    )
                }),
        )
        .children(trailing)
        .into_any_element()
}

/// A header over a group.
pub(super) fn section(header: AnyElement, body: impl IntoElement) -> Div {
    div()
        .w_full()
        .min_w(px(0.0))
        .row()
        .flex_col()
        .gap(px(GROUP_HEADER_GAP_PX))
        .child(header)
        .child(body)
}

/// A row's state: a small dot in `tone` and a muted word.
pub(super) fn status(
    label: impl Into<SharedString>,
    tone: Color,
    p: &MandaraPalette,
) -> AnyElement {
    div()
        .flex_none()
        .row()
        .items_center()
        .gap(px(SPACE_6_PX))
        .text_size(px(TEXT_12_PX))
        .text_color(p.on_surface_variant.hsla())
        .child(
            div()
                .size(px(DIM_6_PX))
                .flex_none()
                .rounded_full()
                .bg(tone.hsla()),
        )
        .child(label.into())
        .into_any_element()
}

/// A row's icon: the bare glyph in `tone`, as heavy as the text beside it.
/// Never on a tinted square or disc: it names the row, it isn't a button.
pub(super) fn mark(glyph: &'static str, tone: Color) -> Div {
    div()
        .size(px(GROUP_MARK_PX))
        .flex_none()
        .row()
        .items_center()
        .justify_center()
        .child(icon(glyph, ICON_17_PX, tone))
}

/// [`mark`] for an icon the person chose (a picture or a named icon).
pub(super) fn mark_any(glyph: &str, tone: Color) -> Div {
    div()
        .size(px(GROUP_MARK_PX))
        .flex_none()
        .row()
        .items_center()
        .justify_center()
        .child(mandara_ui::icons::any_icon(glyph, ICON_17_PX, tone))
}

/// [`mark`] beside a page's own headline (a title over a caption).
pub(super) fn mark_large(glyph: &'static str, tone: Color) -> Div {
    div().flex_none().child(icon(glyph, ICON_26_PX, tone))
}

/// One figure of a [`figures`] strip.
pub(super) struct Figure {
    pub label: SharedString,
    pub value: SharedString,
    pub caption: Option<SharedString>,
}

/// Figures side by side, divided by hairlines instead of a box each.
/// `flush`: inside a card, whose padding the outer cells use.
pub(super) fn figures(list: Vec<Figure>, fit: super::grid::GridFit, flush: bool, face: SharedString, p: &MandaraPalette) -> AnyElement {
    let cells = list.into_iter().map(|f| {
        div()
            .child(cell_label(f.label, p))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_family(face.clone())
                    .text_size(px(GROUP_FIGURE_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(mandara_ui::fonts::tabular_nums())
                    .child(SharedString::from(mandara_ui::bidi::ltr_isolate(&f.value))),
            )
            .when_some(f.caption, |el, c| el.child(div().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(c))))
    });
    strip(cells, fit, flush, p)
}

/// Short facts side by side (what it is, its version), in words: the
/// [`figures`] strip at the size of text, two lines at most.
pub(super) fn facts<const N: usize>(list: [(&'static str, SharedString); N], fit: super::grid::GridFit, p: &MandaraPalette) -> AnyElement {
    let cells = list.into_iter().map(|(label, value)| {
        div().child(cell_label(label.into(), p)).child(
            div()
                .max_w_full()
                .text_size(px(TEXT_13_5_PX))
                .font_weight(FontWeight::MEDIUM)
                .font_features(mandara_ui::fonts::tabular_nums())
                .text_start()
                .clamp_text(2)
                .child(mandara_ui::bidi::paragraph(value)),
        )
    });
    strip(cells, fit, false, p)
}

fn cell_label(label: SharedString, p: &MandaraPalette) -> Div {
    div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(label))
}

/// `cells` in a grid ruled by hairlines, no box around any of them.
fn strip(cells: impl ExactSizeIterator<Item = Div>, fit: super::grid::GridFit, flush: bool, p: &MandaraPalette) -> AnyElement {
    let line = hairline(p);
    let rtl = mandara_i18n::language().is_rtl();
    let rows = cells.len().div_ceil(fit.cols);
    let cells = cells.enumerate().map(|(i, cell)| {
        let (col, row) = (i % fit.cols, i / fit.cols);
        cell.min_w(px(0.0))
            .when(!flush || col > 0, |el| el.pad_start(px(SPACE_16_PX)))
            .when(!flush || col + 1 < fit.cols, |el| el.pad_end(px(SPACE_16_PX)))
            .when(!flush || row > 0, |el| el.pt(px(SPACE_14_PX)))
            .when(!flush || row + 1 < rows, |el| el.pb(px(SPACE_14_PX)))
            .row()
            .flex_col()
            .cross_start()
            .gap(px(SPACE_4_PX))
            .when(col > 0 && !rtl, |el| el.border_l_1().border_color(line))
            .when(col > 0 && rtl, |el| el.border_r_1().border_color(line))
            .when(row > 0, |el| el.border_t_1().border_color(line))
    });
    fit.render(cells)
}

/// One row of a group.
pub(super) struct Row {
    glyph: Option<&'static str>,
    accent: bool,
    title: SharedString,
    caption: Option<SharedString>,
    mono: Option<SharedString>,
    trailing: Vec<AnyElement>,
    wrap: bool,
    /// Keep a caption line even when the row has none, so it matches a captioned row.
    caption_slot: bool,
}

/// A row titled `title`, with `glyph` before it.
pub(super) fn row(glyph: Option<&'static str>, title: impl Into<SharedString>) -> Row {
    Row {
        glyph,
        accent: false,
        title: title.into(),
        caption: None,
        mono: None,
        trailing: Vec::new(),
        wrap: false,
        caption_slot: false,
    }
}

/// Height of a caption line, shared by captioned rows and rows that reserve one.
pub(super) const CAPTION_LINE_PX: f32 = LEADING_17_PX;

/// A captioned row's content height above the padding, for tests and matching.
#[cfg(test)]
pub(super) fn captioned_content_px(title_line: f32, caption: bool) -> f32 {
    title_line
        + if caption {
            SPACE_3_PX + CAPTION_LINE_PX
        } else {
            0.0
        }
}

impl Row {
    /// Reserve the caption line so this row is as tall as a captioned row.
    pub fn caption_slot(mut self) -> Self {
        self.caption_slot = true;
        self
    }

    /// The muted line under the title.
    pub fn caption(mut self, caption: impl Into<SharedString>) -> Self {
        self.caption = Some(caption.into()).filter(|c: &SharedString| !c.is_empty());
        self
    }

    /// The caption may wrap (long help) instead of ending in an ellipsis.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }

    /// The icon in the accent (the current choice, a running state).
    pub fn accent(mut self, on: bool) -> Self {
        self.accent = on;
        self
    }

    /// A value in the mono font on the trailing side (paths, builds).
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.mono = Some(value.into());
        self
    }

    /// A control at the row's end.
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing.push(el.into_any_element());
        self
    }

    /// The row; with `stack` (a narrow page) its controls go under the text.
    pub fn render(self, stack: bool, mono: SharedString, p: &MandaraPalette) -> AnyElement {
        let caption = self.caption.map(|c| {
            captioned(div().w_full(), p)
                .when(!self.wrap, |el| el.truncate().text_start().child(c.clone()))
                .when(self.wrap, |el| el.child(mandara_ui::bidi::paragraph(c)))
        });
        let slot = (caption.is_none() && self.caption_slot)
            .then(|| div().w_full().h(px(CAPTION_LINE_PX)).flex_none());
        let text = div()
            .flex_1()
            .min_w(px(0.0))
            .row()
            .flex_col()
            .cross_start()
            .gap(px(SPACE_3_PX))
            .child(
                titled(div().w_full()).child(mandara_ui::bidi::paragraph(self.title)),
            )
            .children(caption)
            .children(slot);
        let value = self.mono.map(|v| {
            div()
                .min_w(px(0.0))
                .max_w(px(GROUP_VALUE_MAX_W_PX))
                .truncate()
                .font_family(mono)
                .text_size(px(TEXT_12_5_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(v)
                .into_any_element()
        });
        let has_trailing = value.is_some() || !self.trailing.is_empty();
        let controls = div()
            .flex_none()
            .max_w_full()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_8_PX))
            .children(value)
            .children(self.trailing);
        let lead = div()
            .flex_1()
            .min_w(px(0.0))
            .row()
            .items_center()
            .gap(px(GROUP_ROW_GAP_PX))
            .children(self.glyph.map(|g| mark(g, if self.accent { p.primary } else { p.on_surface_variant })))
            .child(text);
        let (min_h, pad_y) = row_heights();
        let row = div()
            .w_full()
            .min_h(px(min_h))
            .px(px(GROUP_ROW_PAD_X_PX))
            .py(px(pad_y))
            .row();
        if stack && has_trailing {
            let indent = if self.glyph.is_some() {
                GROUP_MARK_PX + GROUP_ROW_GAP_PX
            } else {
                0.0
            };
            row.flex_col()
                .cross_start()
                .gap(px(SPACE_10_PX))
                .child(lead.w_full())
                .child(controls.pad_start(px(indent)))
                .into_any_element()
        } else {
            row.items_center()
                .gap(px(SPACE_16_PX))
                .child(lead)
                .when(has_trailing, |el| el.child(controls))
                .into_any_element()
        }
    }
}

/// A group's empty state: a quiet line where its rows would be.
pub(super) fn empty(
    title: impl Into<SharedString>,
    caption: impl Into<SharedString>,
    p: &MandaraPalette,
) -> AnyElement {
    div()
        .px(px(GROUP_ROW_PAD_X_PX))
        .py(px(SPACE_16_PX))
        .row()
        .flex_col()
        .cross_start()
        .gap(px(SPACE_3_PX))
        .child(
            titled(div()).child(title.into()),
        )
        .child(
            captioned(div().max_w(px(TEXT_MEASURE_PX)), p)
                .child(mandara_ui::bidi::paragraph(caption)),
        )
        .into_any_element()
}

/// A state worth knowing (a service that can't be reached, nothing to
/// show yet): an icon in `tone`, the title and the reason, which may wrap.
pub(super) fn notice_row(
    glyph: &'static str,
    tone: Color,
    title: impl Into<SharedString>,
    caption: impl Into<SharedString>,
    p: &MandaraPalette,
) -> AnyElement {
    let (min_h, pad_y) = row_heights();
    div()
        .w_full()
        .min_h(px(min_h))
        .px(px(GROUP_ROW_PAD_X_PX))
        .py(px(pad_y))
        .row()
        .items_center()
        .gap(px(GROUP_ROW_GAP_PX))
        .child(mark(glyph, tone))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .row()
                .flex_col()
                .cross_start()
                .gap(px(SPACE_3_PX))
                .child(
                    titled(div()).child(mandara_ui::bidi::paragraph(title.into())),
                )
                .child(
                    captioned(div().max_w(px(TEXT_MEASURE_PX)), p)
                        .child(mandara_ui::bidi::paragraph(caption)),
                ),
        )
        .into_any_element()
}

/// [`notice_row`] on its own group surface.
pub(super) fn notice(
    glyph: &'static str,
    tone: Color,
    title: impl Into<SharedString>,
    caption: impl Into<SharedString>,
    p: &MandaraPalette,
) -> AnyElement {
    group(vec![notice_row(glyph, tone, title, caption, p)], false, p).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserved_caption_line_matches_a_captioned_row() {
        let title = TEXT_13_5_PX;
        let captioned = captioned_content_px(title, true);
        let reserved = captioned_content_px(title, true);
        let plain = captioned_content_px(title, false);
        assert_eq!(captioned, reserved);
        assert_eq!(captioned - plain, SPACE_3_PX + CAPTION_LINE_PX);
        let row = |content: f32| (content + 2.0 * GROUP_ROW_PAD_Y_PX).max(GROUP_ROW_MIN_H_PX);
        assert_eq!(row(captioned), row(reserved));
        assert!(
            row(captioned) > row(plain)
                || row(plain) == GROUP_ROW_MIN_H_PX && row(captioned) >= GROUP_ROW_MIN_H_PX
        );
    }
}
