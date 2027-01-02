//! Collapsible page sections ("folds"): every settings group on a page,
//! and the long bespoke cards, sit in one. The first fold on a page starts
//! open so a page never looks empty; the rest start closed with a one-line
//! preview of what's inside, so a page reads as a short table of contents.
//! On pages split into short tabs every group starts open.
//! Search results open everything. Your choices are remembered per page
//! ([`crate::ui_state::UiState::sections`]); "Expand all / Collapse all"
//! sits next to the title of pages with several folds.

use mandara_ui::components::glass::Lit as _;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_i18n::t;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::components::surfaces::{CardSurface as _, Fill, Surface as _};

use super::StudioView;
use crate::tokens::*;

/// Pages with at least this many folds get "Expand all / Collapse all".
pub(super) const TOOLBAR_MIN_FOLDS: usize = 3;
/// Round an open fold's rows; its title starts where their text does.
const FOLD_BODY_PAD_PX: f32 = SPACE_6_PX;
const FOLD_PAD_X_PX: f32 = FOLD_BODY_PAD_PX + GROUP_ROW_PAD_X_PX;
/// Labels shown in a closed fold's preview line.
pub(super) const PREVIEW_LABELS: usize = 4;

/// What a fold shows in its header.
pub(super) struct FoldHead {
    pub title: SharedString,
    /// One line under the title while closed (what's inside).
    pub preview: String,
    /// How many settings it holds ("6").
    pub badge: Option<String>,
    /// Right-aligned extras (the group's Reset).
    pub trailing: Option<AnyElement>,
    /// Its body is a Material list's segments already, drawn to follow the
    /// header's ([`super::grouped::segment`]).
    pub segments: bool,
    /// Closed until opened, even as the page's first fold (bespoke
    /// sections; the first settings group opens instead).
    pub closed: bool,
}

/// "Height, Corner roundness, Opacity and 3 more".
pub(super) fn preview_of<'a>(labels: impl IntoIterator<Item = &'a str>) -> String {
    let labels: Vec<&str> = labels.into_iter().collect();
    let shown: Vec<String> = labels.iter().take(PREVIEW_LABELS).map(|l| mandara_i18n::tr(l)).collect();
    let rest = labels.len().saturating_sub(PREVIEW_LABELS);
    let list = mandara_i18n::list(&shown);
    if rest == 0 { list } else { mandara_i18n::tf("{list} and {count} more", &[("list", &list), ("count", &rest)]) }
}

impl StudioView {
    /// Stable, untranslated page and tab identity for a fold. Matching group
    /// titles on different Bars tabs must not share saved expansion state.
    pub(super) fn fold_key(&self, name: &str) -> String {
        if self.section == crate::registry::Section::Bars { format!("Bars/{}/{name}", self.bars_tab.slug()) }
        else if self.section == crate::registry::Section::LoginScreen && self.auth_tab == super::auth_page::AuthTab::Lock { format!("LockScreen/{name}") }
        else { format!("{:?}/{name}", self.section) }
    }

    /// Pages split into tabs show a few short groups at a time: they all
    /// start open. Sidebars holds two long lists and keeps the table of
    /// contents.
    fn opens_every_group(&self) -> bool {
        self.section == crate::registry::Section::Bars || !crate::registry::section_tabs::of(self.section).is_empty()
    }

    /// Whether the fold `key` on this page is open: your choice, else its
    /// default (the page's first settings group opens).
    pub(super) fn fold_open(&self, key: &str) -> bool {
        let default = self.fold_keys.iter().find(|(k, _)| k == key).is_some_and(|(_, open)| *open);
        !self.query.is_empty() || self.ui.fold_state(key).unwrap_or(default)
    }

    /// Whether the next fold is open, asked before it is drawn; `closed` as in
    /// its [`FoldHead`].
    pub(super) fn fold_opens(&self, key: &str, closed: bool) -> bool {
        !self.query.is_empty() || self.ui.fold_state(key).unwrap_or_else(|| self.opens_unasked(closed))
    }

    /// Whether the next fold starts open: every group of a tab, else the
    /// page's first settings group.
    fn opens_unasked(&self, closed: bool) -> bool {
        !closed && (self.opens_every_group() || !self.fold_keys.iter().any(|(_, open)| *open))
    }

    /// A collapsible section; `body` is only built while it's open.
    pub(super) fn fold(&mut self, name: &str, head: FoldHead, p: &MandaraPalette, cx: &mut Context<Self>, body: impl FnOnce(&mut Self, &mut Context<Self>) -> AnyElement) -> AnyElement {
        let key = self.fold_key(name);
        self.fold_at(key, head, p, cx, body)
    }

    /// Registers an explicit fold identity and builds its body only when open.
    /// Clear `fold_keys` once per render, then call in display order: registration
    /// decides the first-open default and the expand/collapse toolbar targets.
    pub(super) fn fold_at(&mut self, key: String, head: FoldHead, p: &MandaraPalette, cx: &mut Context<Self>, body: impl FnOnce(&mut Self, &mut Context<Self>) -> AnyElement) -> AnyElement {
        let fold = self.fold_row(key, head, p, cx, body);
        if mandara_ui::m3::on() {
            return fold.into_any_element();
        }
        // Shaped and lifted in the card designs of Themes → Components.
        div().clipped_card_surface(RADIUS_20_PX, Fill(p.surface_container, None), Vec::new(), p).child(fold).into_any_element()
    }

    /// [`Self::fold_at`] without a card of its own: one row of a card that
    /// holds several.
    pub(super) fn fold_row(&mut self, key: String, head: FoldHead, p: &MandaraPalette, cx: &mut Context<Self>, body: impl FnOnce(&mut Self, &mut Context<Self>) -> AnyElement) -> gpui::Div {
        let first_group = self.opens_unasked(head.closed);
        self.fold_keys.push((key.clone(), first_group));
        let open = self.fold_open(&key);
        let material = mandara_ui::m3::on();
        let (min_h, pad_x) = if material { (MATERIAL_ROW_MIN_H_PX, GROUP_ROW_PAD_X_PX) } else { (DIM_52_PX, FOLD_PAD_X_PX) };
        let toggle_key = key.clone();
        // A tab stop: Space or Enter opens and closes it, so the settings
        // inside are reachable from the keyboard.
        let header = super::keyboard::key_target(div().id(SharedString::from(format!("fold-{key}"))), p)
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .min_h(px(min_h))
            .px(px(pad_x))
            .py(px(SPACE_12_PX))
            .row()
            .items_center()
            .gap(px(SPACE_14_PX))
            .cursor_pointer()
            .when(!material, |el| el.surface_corners(RADIUS_20_PX))
            .hover(|el| el.bg(p.on_surface.with_alpha(ALPHA_3_5).hsla()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_3_PX))
                    .child(if material { mandara_ui::m3::set(div(), mandara_ui::m3::TITLE_MEDIUM) } else { div().text_size(px(TEXT_14_PX)).font_weight(FontWeight::SEMIBOLD) }.text_color(p.on_surface.hsla()).child(mandara_ui::bidi::paragraph(head.title)))
                    .when(!open && !head.preview.is_empty(), |el| el.child(super::grouped::captioned(div(), p).truncate().child(mandara_ui::bidi::paragraph(head.preview)))),
            )
            .children(head.trailing)
            .children(head.badge.map(|b| {
                div()
                    .flex_none()
                    .text_size(px(TEXT_12_PX))
                    .font_features(mandara_ui::fonts::tabular_nums())
                    .text_color(p.on_surface_variant.hsla())
                    .child(b)
            }))
            .child(icon(if open { "chevron-up" } else { "chevron-down" }, ICON_14_PX, p.on_surface_variant))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let now = !this.fold_open(&toggle_key);
                this.ui.sections.insert(toggle_key.clone(), now);
                crate::ui_state::save(&this.ui);
                cx.notify();
            }));
        let content = open.then(|| body(self, cx));
        if material {
            use super::grouped::{SEGMENT_GAP_PX, segment};
            // The header opens the list its settings go on with: how many
            // follow doesn't change its corners, only that some do.
            let list = div().w_full().row().flex_col().gap(px(SEGMENT_GAP_PX)).child(segment(header, 0, if open { 2 } else { 1 }, p));
            return list.children(content.map(|c| if head.segments { c } else { segment(div().p(px(FOLD_BODY_PAD_PX)).child(c), 1, 2, p).into_any_element() }));
        }
        div()
            .w_full()
            .row()
            .flex_col()
            .child(header)
            .children(content.map(|c| div().border_t_1().border_color(super::grouped::hairline(p)).p(px(FOLD_BODY_PAD_PX)).child(c)))
    }

    /// "Expand all · Collapse all" for the page just built (`None` with few
    /// folds, and in search results, where everything is open anyway).
    pub(super) fn fold_toolbar(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.fold_keys.len() < TOOLBAR_MIN_FOLDS || !self.query.is_empty() {
            return None;
        }
        let all_open = self.fold_keys.iter().all(|(k, _)| self.fold_open(k));
        let all_closed = self.fold_keys.iter().all(|(k, _)| !self.fold_open(k));
        let link = |id: &'static str, label: SharedString, enabled: bool| {
            div()
                .id(id)
                .h(px(DIM_30_PX))
                .px(px(SPACE_12_PX))
                .rounded_full()
                .row()
                .items_center()
                .text_size(px(TEXT_12_5_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if enabled && mandara_ui::m3::on() { p.primary.hsla() } else if enabled { p.on_surface.hsla() } else { p.on_surface_variant.with_alpha(ALPHA_50).hsla() })
                .when(enabled, |el| super::keyboard::key_target(el, p).cursor_pointer().hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla())))
                .lit_button(DIM_30_PX)
                .child(label)
        };
        let set_all = |open: bool| {
            move |this: &mut Self, _: &ClickEvent, _: &mut gpui::Window, cx: &mut Context<Self>| {
                for (k, _) in this.fold_keys.clone() {
                    this.ui.sections.insert(k, open);
                }
                crate::ui_state::save(&this.ui);
                cx.notify();
            }
        };
        Some(
            div()
                .row()
                .items_center()
                .gap(px(SPACE_4_PX))
                .child(link("folds-expand", t("Expand all").into(), !all_open).when(!all_open, |el| el.on_click(cx.listener(set_all(true)))))
                .child(link("folds-collapse", t("Collapse all").into(), !all_closed).when(!all_closed, |el| el.on_click(cx.listener(set_all(false)))))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_name_the_first_settings_and_count_the_rest() {
        assert_eq!(preview_of(["Height", "Opacity"]), "Height, Opacity");
        assert_eq!(preview_of(["A", "B", "C", "D", "E", "F"]), "A, B, C, D and 2 more");
        assert_eq!(preview_of(Vec::<&str>::new()), "");
    }
}
