//! Studio → About → the updates card's skwir row: Mandara's Files app on a
//! home-folder install (#398). It says what Mandara's copy is and offers
//! Install, Update and Remove; checks run with the card's own (the same
//! interval as the shell's and plugins'). Logic in
//! `mandara_services::self_update::skwir`.

use mandara_ui::bidi::Bidi as _;
use std::sync::Arc;

use gpui::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::self_update::{self as su, skwir};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;

use super::StudioView;
use super::compositor_page::button;
use super::updates_card::{JobHandle, describe, lock, progress_bar, reporter, watch_job};
use crate::tokens::*;

/// The row's state.
#[derive(Default)]
pub(super) struct SkwirCard {
    /// What Mandara's copy is, and for which `[apps] skwir` it was read.
    status: Option<(bool, skwir::Status)>,
    /// A status read is running.
    reading: bool,
    pub(super) update: Option<skwir::SkwirUpdate>,
    job: Option<JobHandle>,
    /// The last install, update or removal said this.
    pub(super) message: Option<(bool, String)>,
}

impl SkwirCard {
    /// The check's answer, unless Mandara leaves skwir alone.
    pub(super) fn checked(&mut self, result: Result<Option<skwir::SkwirUpdate>, String>) {
        match result {
            Ok(update) => self.update = update,
            Err(e) => self.message = Some((false, e)),
        }
    }
}

impl StudioView {
    /// Reads the status (and the cached check) again, off the UI thread:
    /// on About's first show, after `[apps] skwir` changes and after an
    /// install, update or removal.
    pub(super) fn skwir_refresh(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.updates.skwir.reading {
            return;
        }
        self.updates.skwir.reading = true;
        let task = cx.background_executor().spawn(async move {
            let status = skwir::status(enabled);
            let cached = skwir::cached(&status);
            (status, cached)
        });
        cx.spawn(async move |this, cx| {
            let (status, cached) = task.await;
            let _ = this.update(cx, |view, cx| {
                let card = &mut view.updates.skwir;
                card.reading = false;
                card.update = cached.or_else(|| card.update.take().filter(|u| status.managed() && u.installed == status.installed));
                card.status = Some((enabled, status));
                cx.notify();
            });
        })
        .detach();
    }

    fn skwir_apply(&mut self, cx: &mut Context<Self>) {
        let card = &mut self.updates.skwir;
        let Some(update) = card.update.clone().filter(|u| u.available) else { return };
        if card.job.is_some() {
            return;
        }
        let job: JobHandle = Arc::default();
        lock(&job).step = t("Preparing…").to_string();
        card.job = Some(job.clone());
        card.message = None;
        let worker = job.clone();
        std::thread::spawn(move || {
            let result = skwir::apply(&update, &skwir::Layout::current(), &reporter(worker.clone()));
            lock(&worker).result = Some(result);
        });
        watch_job(job, cx, |view, result, cx| {
            let card = &mut view.updates.skwir;
            card.job = None;
            card.update = None;
            card.message = Some(match result {
                Ok(report) => match &report.incomplete {
                    // Installed, but not in the app menu: said, with how to retry.
                    Some(warning) => (false, format!("skwir: {} · {warning}", describe(&report))),
                    None => (true, format!("skwir: {}", describe(&report))),
                },
                Err(e) => (false, e),
            });
            let enabled = mandara_ui::state::config(cx).read(cx).get().apps.skwir;
            view.skwir_refresh(enabled, cx);
        });
        cx.notify();
    }

    fn skwir_remove(&mut self, cx: &mut Context<Self>) {
        let card = &mut self.updates.skwir;
        if card.job.is_some() {
            return;
        }
        let job: JobHandle = Arc::default();
        lock(&job).step = t("Removing skwir…").to_string();
        card.job = Some(job.clone());
        card.message = None;
        let worker = job.clone();
        std::thread::spawn(move || {
            let result = skwir::remove(&skwir::Layout::current()).map(|()| su::ApplyReport { method: su::Method::Full, version: String::new(), downloaded: 0, full_size: 0, fallback: None, dry_run: false, companions: Vec::new(), incomplete: None });
            lock(&worker).result = Some(result);
        });
        watch_job(job, cx, |view, result, cx| {
            let card = &mut view.updates.skwir;
            card.job = None;
            card.update = None;
            card.message = Some(match result {
                Ok(_) => (true, t("skwir was removed").to_string()),
                Err(e) => (false, e),
            });
            let enabled = mandara_ui::state::config(cx).read(cx).get().apps.skwir;
            view.skwir_refresh(enabled, cx);
        });
        cx.notify();
    }

    /// The row, once the status is known.
    pub(super) fn skwir_banner(&mut self, enabled: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.updates.skwir.status.as_ref().is_none_or(|(read_for, _)| *read_for != enabled) {
            self.skwir_refresh(enabled, cx);
        }
        let card = &self.updates.skwir;
        let (_, status) = card.status.as_ref()?;
        let installed = status.installed.clone();
        let update = card.update.clone().filter(|_| status.managed());
        let running = card.job.as_ref().map(|j| {
            let j = lock(j);
            (if j.step.is_empty() { t("Working…").to_string() } else { j.step.clone() }, j.done, j.total)
        });
        // Nothing to say about a skwir Mandara never installed and leaves alone.
        if installed.is_none() && running.is_none() && card.message.is_none() && matches!(status.blocked, Some(skwir::Blocked::Off | skwir::Blocked::Unsupported)) {
            return None;
        }
        let state = match (&status.blocked, &installed, &update) {
            (Some(blocked), _, _) => blocked.note(),
            (None, Some(v), Some(u)) if u.available => format!("{v} → {} · {}", u.release.version, su::human_size(u.download_size())),
            (None, Some(v), _) => format!("{v} · {}", t("Up to date")),
            (None, None, Some(u)) => mandara_i18n::fill(&format!("{} · {{version}} · {{size}}", t("Not installed")), &[("version", &u.release.version), ("size", &su::human_size(u.download_size()))]),
            (None, None, None) => t("Not installed").to_string(),
        };
        let mut actions = div().row().flex_wrap().items_center().gap(px(SPACE_8_PX));
        if running.is_none() {
            if let Some(u) = update.as_ref().filter(|u| u.available) {
                let label = if u.installed.is_some() { t("Update") } else { t("Install") };
                actions = actions.child(button("skwir-apply", "download", label, true, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.skwir_apply(cx))));
            }
            if installed.is_some() {
                actions = actions.child(button("skwir-remove", "trash", t("Remove"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.skwir_remove(cx))));
            }
        }
        let progress = running.map(|(step, done, total)| div().row().flex_col().gap(px(SPACE_4_PX)).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(step)).child(progress_bar(done, total, p)));
        let message = card.message.as_ref().map(|(ok, text)| super::form::note(text, !ok, p));
        Some(
            div()
                .p(px(SPACE_16_PX))
                .rounded(px(RADIUS_18_PX))
                .bg(p.surface_container_high.with_alpha(ALPHA_60).hsla())
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .child(
                    div()
                        .row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_10_PX))
                        .child(
                            div()
                                .row()
                                .items_center()
                                .gap(px(SPACE_8_PX))
                                .child(icon("folder", ICON_16_PX, p.primary))
                                .child(div().row().flex_col().gap(px(SPACE_3_PX)).child(div().text_size(px(TEXT_14_PX)).font_weight(FontWeight::SEMIBOLD).child(tf("{app}, Mandara's Files app", &[("app", &skwir::NAME)]))).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).font_features(mandara_ui::fonts::tabular_nums()).child(state))),
                        )
                        .child(actions),
                )
                .children(progress)
                .when_some(message, |el, m| el.child(m))
                .into_any_element(),
        )
    }
}
