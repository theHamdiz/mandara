//! Studio → About → the updates card's rows for the apps Mandara brings
//! along on a home-folder install: skwir, its Files app (#398), and
//! Playhead, its Music app. Each says what Mandara's copy is and offers
//! Install, Update and Remove; checks run with the card's own (the same
//! interval as the shell's and plugins'). Logic in
//! `mandara_services::self_update::bundled`.

use mandara_ui::bidi::Bidi as _;
use std::sync::Arc;

use gpui::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::self_update::bundled::{Blocked, Bundled, Status, Update};
use mandara_services::self_update::{self as su};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;

use super::StudioView;
use super::compositor_page::button;
use super::updates_card::{JobHandle, describe, lock, progress_bar, reporter, watch_job};
use crate::tokens::*;

/// A row's state.
#[derive(Default)]
pub(super) struct BundledCard {
    /// What Mandara's copy is, and for which switch in `[apps]` it was read.
    status: Option<(bool, Status)>,
    /// A status read is running.
    reading: bool,
    pub(super) update: Option<Update>,
    job: Option<JobHandle>,
    /// The last install, update or removal said this.
    message: Option<(bool, String)>,
    /// Why the last check failed; gone once one succeeds.
    check_error: Option<String>,
}

impl BundledCard {
    /// The check's answer, unless Mandara leaves the app alone.
    pub(super) fn checked(&mut self, result: Result<Option<Update>, String>) {
        match result {
            Ok(update) => (self.update, self.check_error) = (update, None),
            Err(e) => self.check_error = Some(e),
        }
    }

    /// What can be installed with the switch at `enabled`: nothing while
    /// the status is another setting's, or another copy's.
    fn offered(&self, enabled: bool) -> Option<&Update> {
        let (read_for, status) = self.status.as_ref()?;
        self.update.as_ref().filter(|u| *read_for == enabled && status.managed() && u.installed == status.installed)
    }
}

impl StudioView {
    /// Reads the status (and the cached check) again, off the UI thread:
    /// on About's first show, after the switch changes and after an
    /// install, update or removal.
    pub(super) fn bundled_refresh(&mut self, which: Bundled, enabled: bool, cx: &mut Context<Self>) {
        if self.updates.bundled[which as usize].reading {
            return;
        }
        self.updates.bundled[which as usize].reading = true;
        let task = cx.background_executor().spawn(async move {
            let status = which.status(enabled);
            let cached = which.app().cached(&status);
            (status, cached)
        });
        cx.spawn(async move |this, cx| {
            let (status, cached) = task.await;
            let _ = this.update(cx, |view, cx| {
                let card = &mut view.updates.bundled[which as usize];
                card.reading = false;
                card.update = cached.or_else(|| card.update.take().filter(|u| status.managed() && u.installed == status.installed));
                card.status = Some((enabled, status));
                cx.notify();
            });
        })
        .detach();
    }

    fn bundled_apply(&mut self, which: Bundled, cx: &mut Context<Self>) {
        // The switch as it is now, not as it was when the button was drawn.
        let enabled = which.enabled(&mandara_ui::state::config(cx).read(cx).get().apps);
        let card = &mut self.updates.bundled[which as usize];
        let Some(update) = card.offered(enabled).filter(|u| enabled && u.available).cloned() else { return };
        if card.job.is_some() {
            return;
        }
        let job: JobHandle = Arc::default();
        lock(&job).step = t("Preparing…").to_string();
        card.job = Some(job.clone());
        card.message = None;
        let worker = job.clone();
        std::thread::spawn(move || {
            let result = which.apply(&update, &reporter(worker.clone()));
            lock(&worker).result = Some(result);
        });
        watch_job(job, cx, move |view, result, cx| {
            let card = &mut view.updates.bundled[which as usize];
            card.job = None;
            card.update = None;
            card.message = Some(match result {
                Ok(report) => match &report.incomplete {
                    // Installed, but not in the app menu: said, with how to retry.
                    Some(warning) => (false, format!("{}: {} · {warning}", which.app().name, describe(&report))),
                    None => (true, format!("{}: {}", which.app().name, describe(&report))),
                },
                Err(e) => (false, e),
            });
            let enabled = which.enabled(&mandara_ui::state::config(cx).read(cx).get().apps);
            view.bundled_refresh(which, enabled, cx);
        });
        cx.notify();
    }

    fn bundled_remove(&mut self, which: Bundled, cx: &mut Context<Self>) {
        let card = &mut self.updates.bundled[which as usize];
        if card.job.is_some() {
            return;
        }
        let job: JobHandle = Arc::default();
        lock(&job).step = tf("Removing {app}…", &[("app", &which.app().name)]);
        card.job = Some(job.clone());
        card.message = None;
        let worker = job.clone();
        std::thread::spawn(move || {
            let result = which.remove().map(|()| su::ApplyReport { method: su::Method::Full, version: String::new(), downloaded: 0, full_size: 0, fallback: None, dry_run: false, companions: Vec::new(), incomplete: None });
            lock(&worker).result = Some(result);
        });
        watch_job(job, cx, move |view, result, cx| {
            let card = &mut view.updates.bundled[which as usize];
            card.job = None;
            card.update = None;
            card.message = Some(match result {
                Ok(_) => (true, tf("{app} was removed", &[("app", &which.app().name)])),
                Err(e) => (false, e),
            });
            let enabled = which.enabled(&mandara_ui::state::config(cx).read(cx).get().apps);
            view.bundled_refresh(which, enabled, cx);
        });
        cx.notify();
    }

    /// The row, once the status is known.
    pub(super) fn bundled_banner(&mut self, which: Bundled, enabled: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.updates.bundled[which as usize].status.as_ref().is_none_or(|(read_for, _)| *read_for != enabled) {
            self.bundled_refresh(which, enabled, cx);
        }
        let card = &self.updates.bundled[which as usize];
        let (_, status) = card.status.as_ref()?;
        let installed = status.installed.clone();
        let update = card.offered(enabled).cloned();
        let check_error = card.check_error.as_ref().filter(|_| enabled && status.managed());
        let running = card.job.as_ref().map(|j| {
            let j = lock(j);
            (if j.step.is_empty() { t("Working…").to_string() } else { j.step.clone() }, j.done, j.total)
        });
        // Nothing to say about an app Mandara never installed and leaves alone.
        if installed.is_none() && running.is_none() && card.message.is_none() && matches!(status.blocked, Some(Blocked::Off | Blocked::Unsupported)) {
            return None;
        }
        let state = match (&status.blocked, &installed, &update) {
            (Some(blocked), _, _) => blocked.note(which.app()),
            (None, Some(v), Some(u)) if u.available => format!("{v} → {} · {}", u.release.version, su::human_size(u.download_size())),
            (None, Some(v), _) => format!("{v} · {}", t("Up to date")),
            (None, None, Some(u)) => mandara_i18n::fill(&format!("{} · {{version}} · {{size}}", t("Not installed")), &[("version", &u.release.version), ("size", &su::human_size(u.download_size()))]),
            (None, None, None) => t("Not installed").to_string(),
        };
        let (symbol, title, apply_id, remove_id) = match which {
            Bundled::Skwir => ("folder", t("{app}, Mandara's Files app"), "skwir-apply", "skwir-remove"),
            Bundled::Playhead => ("music", t("{app}, Mandara's Music app"), "playhead-apply", "playhead-remove"),
        };
        let mut actions = div().row().flex_wrap().items_center().gap(px(SPACE_8_PX));
        if running.is_none() {
            if let Some(u) = update.as_ref().filter(|u| u.available) {
                let label = if u.installed.is_some() { t("Update") } else { t("Install") };
                actions = actions.child(button(apply_id, "download", label, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bundled_apply(which, cx))));
            }
            if installed.is_some() {
                actions = actions.child(button(remove_id, "trash", t("Remove"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bundled_remove(which, cx))));
            }
        }
        let progress = running.map(|(step, done, total)| div().row().flex_col().gap(px(SPACE_4_PX)).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(step)).child(progress_bar(done, total, p)));
        let notes: Vec<_> = card.message.iter().map(|(ok, text)| (text, !ok)).chain(check_error.map(|e| (e, true))).map(|(text, failed)| super::form::note(text, failed, p)).collect();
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
                                .child(icon(symbol, ICON_16_PX, p.primary))
                                .child(div().row().flex_col().gap(px(SPACE_3_PX)).child(div().text_size(px(TEXT_14_PX)).font_weight(FontWeight::SEMIBOLD).child(mandara_i18n::fill(title, &[("app", &which.app().name)]))).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).font_features(mandara_ui::fonts::tabular_nums()).child(state))),
                        )
                        .child(actions),
                )
                .children(progress)
                .children(notes)
                .into_any_element(),
        )
    }
}
