//! Review catalog writes before recording the user's activation request.

mod scroll;

use mandara_ui::components::glass::Lit as _;
use super::{Job, StudioView, button, layout};
use crate::tokens::*;
use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk, tr};
use mandara_services::app_themes::approval::Review;
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Keep long multi-client manifests bounded during each view build.
const ROWS_PER_PAGE: usize = 16;
/// Scrim opacity over the page; light themes need a softer dim.
const SCRIM_DARK: f32 = 0.52;
const SCRIM_LIGHT: f32 = 0.36;
/// Clear space kept around the popup on every side.
const POPUP_INSET_PX: f32 = 24.0;
/// Comfortable reading width; narrow windows use the space available.
const POPUP_MAX_W_PX: f32 = 620.0;
/// Drop shadow under the popup, over the dimmed page.
const POPUP_SHADOW_ALPHA: f32 = 0.32;
const POPUP_SHADOW_Y_PX: f32 = 18.0;
const POPUP_SHADOW_BLUR_PX: f32 = 48.0;

/// Next popup control under Tab / Shift+Tab. Empty order stays at 0; both
/// directions wrap so focus never leaves the modal.
fn wrap_tab(current: Option<usize>, len: usize, shift: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if shift {
        match current {
            Some(0) | None => len - 1,
            Some(index) => index - 1,
        }
    } else {
        match current {
            Some(index) if index + 1 == len => 0,
            Some(index) => index + 1,
            None => 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { File, Command, Action }
struct Line {
    kind: Kind,
    text: SharedString,
}
pub(super) struct Pending {
    id: SharedString,
    fingerprint: String,
    lines: Arc<[Line]>,
    shared_palette: bool,
    approve_on_confirm: bool,
    focus: Vec<FocusHandle>,
    page: usize,
    scroll: gpui::ScrollHandle,
    scrollbar: std::rc::Rc<mandara_ui::scrollbar::ScrollbarState>,
}
impl From<Review> for Pending {
    fn from(review: Review) -> Self {
        let mut lines = Vec::with_capacity(review.files.len() + review.commands.len() + review.actions.len());
        lines.extend(review.files.into_iter().map(|path| Line {
            kind: Kind::File,
            text: path.to_string_lossy().into_owned().into(),
        }));
        lines.extend(review.commands.into_iter().map(|command| Line {
            kind: Kind::Command,
            text: command.into(),
        }));
        lines.extend(review.actions.into_iter().map(|action| Line {
            kind: Kind::Action,
            text: match action.as_str() {
                "kde-color-scheme" => tk("Apply the color scheme to KDE apps and notify running apps.").into(),
                "qt-color-scheme" => tk("Point qt6ct / qt5ct at Mandara's colour palette.").into(),
                "firefox-theme" => tk("Enable browser theming and publish the shared app palette.").into(),
                _ => action.into(),
            },
        }));
        Self {
            id: review.id.into(),
            fingerprint: review.fingerprint,
            lines: lines.into(),
            shared_palette: review.shared_palette,
            approve_on_confirm: false,
            focus: Vec::new(),
            page: 0,
            scroll: gpui::ScrollHandle::new(),
            scrollbar: mandara_ui::scrollbar::ScrollbarState::new(),
        }
    }
}

impl Pending {
    /// A review that was opened by an activation needs an explicit approval
    /// before its fingerprint is recorded and its files are written.
    pub(super) fn for_approval(review: Review) -> Self {
        let mut pending = Self::from(review);
        pending.approve_on_confirm = true;
        pending
    }

    /// Keep one handle per control that is visible on the current page.
    fn focus_order(&mut self, cx: &mut Context<StudioView>) -> Vec<FocusHandle> {
        let paging = if self.lines.len().div_ceil(ROWS_PER_PAGE) > 1 { 2 } else { 0 };
        let count = 2 + paging + usize::from(self.approve_on_confirm);
        self.focus.resize_with(count, || cx.focus_handle().tab_index(0).tab_stop(true));
        self.focus.clone()
    }
}

// The warning is normal-sized text; the accent role is too faint in light mode.
fn warning_ink(palette: &MandaraPalette) -> mandara_theme::Color {
    palette.on_surface
}

fn page_range(page: usize, len: usize) -> std::ops::Range<usize> {
    let page = page.min(len.div_ceil(ROWS_PER_PAGE).max(1) - 1);
    let start = page * ROWS_PER_PAGE;
    start..(start + ROWS_PER_PAGE).min(len)
}

impl StudioView {
    pub(super) fn template_review(
        &self,
        palette: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(review) = &self.app_templates.review else {
            return div().into_any_element();
        };
        let pages = review.lines.len().div_ceil(ROWS_PER_PAGE).max(1);
        let mut close = div()
            .id("app-template-review-close")
            .size(px(DIM_30_PX))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(palette.primary.with_alpha(ALPHA_8).hsla())
            .hover(move |style| style.bg(palette.primary.with_alpha(ALPHA_12).hsla()))
            .lit_button(DIM_30_PX)
            .focusable()
            .tab_index(0)
            .focus(move |style| style.border_2().border_color(palette.primary.hsla()))
            .child(icon("close", ICON_14_PX, palette.on_surface))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_template_review(cx)));
        if let Some(handle) = review.focus.first() {
            close = close.track_focus(handle);
        }
        let mut panel = div().id("app-template-review").flex().flex_col().gap(px(SPACE_12_PX)).p(px(SPACE_16_PX)).rounded(px(RADIUS_16_PX)).bg(palette.surface_container.hsla())
            .flex_shrink_1()
            .min_h_0()
            .child(layout::controls_row().flex_shrink_0().text_size(px(TEXT_13_5_PX)).child(t("Review")).child(review.id.clone()).child(div().flex_1()).child(close))
            .child(div().flex_shrink_0().text_size(px(TEXT_12_PX)).child(mandara_ui::bidi::paragraph(t("Review files and commands before enabling this template. Commands can change other files too. Updates need a new review."))));
        if review.shared_palette {
            panel = panel.child(div().flex_shrink_0().text_size(px(TEXT_12_PX)).text_color(warning_ink(palette).hsla()).child(mandara_ui::bidi::paragraph(t("Review and approve the shared browser palette first. Other Pywal apps will read these colors too."))));
        }
        let focused = palette.surface_container_high.hsla();
        let mut rows = div()
            .id("app-template-review-lines")
            .focusable()
            .tab_index(0)
            .focus(move |style| style.bg(focused))
            .track_scroll(&review.scroll)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if let Some(review) = &this.app_templates.review
                    && scroll::key(&review.scroll, &event.keystroke)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .h_full()
            .flex_shrink_1()
            .min_h_0()
            .gap(px(SPACE_8_PX))
            .max_h(px(DIM_320_PX))
            .overflow_y_scroll();
        if let Some(handle) = review.focus.get(1) {
            rows = rows.track_focus(handle);
        }
        for line in &review.lines[page_range(review.page, review.lines.len())] {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_4_PX))
                    .child(
                        div()
                            .text_size(px(TEXT_11_5_PX))
                            .text_color(palette.on_surface_variant.hsla())
                            .child(match line.kind {
                                Kind::Command => t("Commands"),
                                Kind::File => t("Files"),
                                Kind::Action => t("Actions"),
                            }),
                    )
                    .child(div().text_size(px(TEXT_12_PX)).child(if line.kind == Kind::Action { SharedString::from(tr(&line.text)) } else { line.text.clone() })),
            );
        }
        panel = panel.child(
            mandara_ui::scrollbar::with_scrollbar(
                rows,
                &review.scroll,
                &review.scrollbar,
                palette,
            )
            .flex_shrink_1()
            .min_h_0(),
        );
        if pages > 1 {
            let [previous_icon, next_icon] = layout::paging_icons();
            let mut previous = button(
                "app-template-review-previous",
                previous_icon,
                t("Previous"),
                false,
                palette,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(review) = &mut this.app_templates.review {
                    review.page = review.page.saturating_sub(1);
                    review.scroll.set_offset(gpui::Point::default());
                }
                cx.notify();
            }));
            if let Some(handle) = review.focus.get(2) {
                previous = previous.track_focus(handle);
            }
            let mut next = button(
                "app-template-review-next",
                next_icon,
                t("Next"),
                false,
                palette,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(review) = &mut this.app_templates.review {
                    review.page = (review.page + 1).min(pages - 1);
                    review.scroll.set_offset(gpui::Point::default());
                }
                cx.notify();
            }));
            if let Some(handle) = review.focus.get(3) {
                next = next.track_focus(handle);
            }
            panel = panel.child(
                layout::controls_row()
                    .flex_shrink_0()
                    .items_center()
                    .child(previous)
                    .child(div().text_size(px(TEXT_12_PX)).child(tf(
                        "Page {page} of {pages}",
                        &[("page", &(review.page + 1)), ("pages", &pages)],
                    )))
                    .child(next),
            );
        }
        if review.approve_on_confirm {
            let mut enable = button("app-template-review-enable", "check", t("Enable"), true, palette)
                .flex_shrink_0()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(review) = this.app_templates.review.take() {
                        this.app_templates.review_focus = None;
                        this.approve_review(review, cx);
                    }
                }));
            if let Some(handle) = review.focus.get(if pages > 1 { 4 } else { 2 }) {
                enable = enable.track_focus(handle);
            }
            panel = panel.child(enable);
        }
        panel.into_any_element()
    }

    /// The review popup, centered over the page so it opens where the user is.
    pub(crate) fn template_review_layer(
        &mut self,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.app_templates.review.as_ref()?;
        let first = self.app_templates.review_focus.is_none();
        let focus = self
            .app_templates
            .review_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if first {
            focus.focus(window, cx);
        }
        let tab_order = self
            .app_templates
            .review
            .as_mut()
            .map(|review| review.focus_order(cx))
            .unwrap_or_default();
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - POPUP_INSET_PX * 2.0).clamp(0.0, POPUP_MAX_W_PX);
        let height = (f32::from(viewport.height) - POPUP_INSET_PX * 2.0).max(0.0);
        let body = self.template_review(p, cx);
        let scrim = if p.is_dark { SCRIM_DARK } else { SCRIM_LIGHT };
        Some(
            div()
                .id("app-template-review-layer")
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .track_focus(&focus)
                .bg(gpui::black().opacity(scrim))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_template_review(cx)))
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => {
                            this.close_template_review(cx);
                            cx.stop_propagation();
                        }
                        // Walk only the popup's controls; Tab must never land
                        // on the dimmed page behind the scrim.
                        "tab" => {
                            cx.stop_propagation();
                            if tab_order.is_empty() {
                                return;
                            }
                            let current = tab_order.iter().position(|handle| handle.is_focused(window));
                            let next = wrap_tab(current, tab_order.len(), event.keystroke.modifiers.shift);
                            tab_order[next].focus(window, cx);
                        }
                        _ => {}
                    }
                }))
                .child(
                    div()
                        .id("app-template-review-popup")
                        .flex()
                        .flex_col()
                        .w(px(width))
                        .max_h(px(height))
                        .overflow_hidden()
                        .rounded(px(RADIUS_16_PX))
                        .bg(mandara_ui::glass::opaque(p.surface_container_low, p).hsla())
                        .shadow({
                            let mut s = mandara_core::glass_rim(p.specular_rim_light, p.specular_rim_shadow);
                            s.push(gpui::BoxShadow {
                                color: gpui::black().opacity(POPUP_SHADOW_ALPHA),
                                offset: gpui::point(px(0.0), px(POPUP_SHADOW_Y_PX)),
                                blur_radius: px(POPUP_SHADOW_BLUR_PX),
                                spread_radius: px(0.0),
                                inset: false,
                            });
                            s
                        })
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn close_template_review(&mut self, cx: &mut Context<Self>) {
        self.app_templates.review = None;
        self.app_templates.review_focus = None;
        cx.notify();
    }

    pub(super) fn approve_review(&mut self, review: Pending, cx: &mut Context<Self>) {
        let mut next = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .clone();
        if let Err(error) = next.approve(&review.id, &review.fingerprint) {
            self.app_templates.error = Some(error.to_string());
            self.app_templates.busy = false;
            cx.notify();
            return;
        }
        let review_id = review.id.to_string();
        let review_fingerprint = review.fingerprint;
        let query = cx.try_global::<crate::perf::ShellQuery>().cloned();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        let task = cx.spawn(async move |view, cx| {
            let query = super::shell_with_edits(query, cx).await;
            let remote = super::request_shell_export(
                query,
                vec![
                    "theme".into(),
                    "apps".into(),
                    "enable".into(),
                    review_id.clone(),
                    review_fingerprint.clone(),
                ],
                true,
            )
            .await;
            let error = match remote {
                Ok(Some(report)) => {
                    // Without it the switch here would stay off, unexplained.
                    let reloaded = cx.update(mandara_ui::state::reload_config_from_disk).await;
                    let errors: Vec<String> = reloaded.err().into_iter().chain(super::format_report_errors(&report)).collect();
                    (!errors.is_empty()).then(|| errors.join("\n"))
                }
                Ok(None) => {
                    let report = cx
                        .update(|cx| {
                            let mut approval_error = None;
                            mandara_ui::state::update_config(cx, |config| {
                                if let Err(error) = config
                                    .integrations
                                    .app_themes
                                    .approve(&review_id, &review_fingerprint)
                                {
                                    approval_error = Some(error.to_string());
                                }
                            });
                            if let Some(error) = approval_error {
                                return Err(error);
                            }
                            let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
                            Ok(mandara_ui::state::export_app_themes_report(palette, cx))
                        });
                    match report {
                        Ok(task) => super::format_report_errors(task.await.as_ref()),
                        Err(error) => Some(error),
                    }
                }
                Err(error) => Some(error),
            };
            let _ = view.update(cx, |this, cx| {
                if token.load(Ordering::Acquire) {
                    return;
                }
                this.app_templates.error = error;
                this.app_templates.busy = false;
                cx.notify();
            });
        });
        self.app_templates.job = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_palette_warning_meets_normal_text_contrast_in_both_modes() {
        // WCAG AA requires at least 4.5:1 for this text size.
        const MIN_CONTRAST: f32 = 4.5;
        for dark in [false, true] {
            let palette = mandara_theme::engine::default_palette(dark);
            assert!(
                warning_ink(&palette).contrast_ratio(palette.surface_container) >= MIN_CONTRAST
            );
        }
    }

    #[test]
    fn every_destination_and_command_is_reachable_on_bounded_review_pages() {
        let count = ROWS_PER_PAGE * 2 + 1;
        let visible = (0..count.div_ceil(ROWS_PER_PAGE))
            .flat_map(|page| page_range(page, count))
            .collect::<Vec<_>>();
        assert_eq!(visible, (0..count).collect::<Vec<_>>());
        assert_eq!(page_range(usize::MAX, count), count - 1..count);
        assert_eq!(page_range(0, 0), 0..0);
    }
    #[test]
    fn native_actions_remain_visible_when_no_setup_commands_are_present() {
        let pending = Pending::from(Review {
            id: "community:kde".into(), revision: "test".into(), files: Vec::new(), commands: Vec::new(),
            actions: vec!["kde-color-scheme".into(), "firefox-theme".into()], fingerprint: "review".into(), shared_palette: true,
        });
        assert_eq!(pending.lines.len(), 2);
        assert!(pending.lines.iter().all(|line| line.kind == Kind::Action));
        assert!(pending.lines[0].text.contains("KDE"));
        assert!(pending.lines[1].text.contains("shared app palette"));
    }

    #[test]
    fn review_popup_tab_wraps_in_both_directions() {
        assert_eq!(wrap_tab(Some(0), 3, true), 2);
        assert_eq!(wrap_tab(Some(2), 3, true), 1);
        assert_eq!(wrap_tab(None, 3, true), 2);
        assert_eq!(wrap_tab(Some(2), 3, false), 0);
        assert_eq!(wrap_tab(Some(0), 3, false), 1);
        assert_eq!(wrap_tab(None, 3, false), 0);
        assert_eq!(wrap_tab(None, 0, false), 0);
    }
}
