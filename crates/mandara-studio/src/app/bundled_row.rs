//! The apps Mandara brings along on a home-folder install: skwir, its
//! Files app (#398), Playhead, its Music app, and con, a terminal you can
//! add, as rows of Studio →
//! About → the updates card and as Studio → Applications → Mandara apps.
//! Each says what Mandara's copy is and offers Install, Update and Remove;
//! the Applications tab also opens it, and offers a version only after
//! **Check for updates** was pressed. Opening either asks GitHub nothing.
//! Logic in `mandara_services::self_update::bundled`.

use mandara_ui::bidi::Bidi as _;
use std::sync::Arc;

use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::self_update::bundled::{Blocked, Bundled, Status, Update};
use mandara_services::self_update::{self as su};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::partner_icon;
use mandara_ui::launcher_art::{CON, PARTNER_APPS, PLAYHEAD, SKWIR};

use super::StudioView;
use super::compositor_page::{button, card};
use super::updates_card::{JobHandle, describe, lock, progress_bar, reporter, watch_job};
use crate::tokens::*;

/// Where a row is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// The updates card: with what the background check found.
    About,
    /// Applications → Mandara apps: a version only once you asked for one.
    Applications { asked: bool },
}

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

    /// Whether Mandara may set the app up here and hasn't yet.
    fn installable(&self, enabled: bool) -> bool {
        enabled && self.status.as_ref().is_some_and(|(read_for, status)| *read_for == enabled && status.managed() && status.installed.is_none())
    }
}

/// The icons of the apps an English text (a setting's, a release note's)
/// names.
pub(super) fn app_icons(text: &str) -> Vec<AnyElement> {
    PARTNER_APPS.iter().filter(|app| app.named_in(text)).map(|app| partner_icon(app, ICON_17_PX)).collect()
}

/// [`app_icons`] in a row; `None` when the text names no app.
pub(super) fn named_app_icons(text: &str) -> Option<Div> {
    let icons = app_icons(text);
    (!icons.is_empty()).then(|| div().row().flex_none().gap(px(SPACE_4_PX)).children(icons))
}

/// A text of several lines, after the icons of the apps its `english`
/// wording names.
pub(super) fn text_with_apps(english: &str, text: impl IntoElement) -> Div {
    div().w_full().row().items_start().gap(px(SPACE_8_PX)).children(named_app_icons(english)).child(div().flex_1().min_w(px(0.0)).child(text))
}

/// A label, with `icons` after it.
pub(super) fn label_with_apps(icons: Option<Div>, text: impl IntoElement) -> Div {
    let line = div().w_full().row();
    match icons {
        Some(icons) => line.items_center().gap(px(SPACE_8_PX)).child(div().min_w(px(0.0)).child(text)).child(icons),
        None => line.child(div().flex_1().min_w(px(0.0)).child(text)),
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
        let snapshot = mandara_ui::state::config(cx).read(cx).snapshot();
        let (enabled, interval) = (which.enabled(&snapshot.apps), snapshot.updates.interval());
        let card = &mut self.updates.bundled[which as usize];
        let offered = card.offered(enabled).filter(|u| u.available).cloned();
        if card.job.is_some() || !enabled || (offered.is_none() && !card.installable(enabled)) {
            return;
        }
        let job: JobHandle = Arc::default();
        lock(&job).step = t("Preparing…").to_string();
        card.job = Some(job.clone());
        card.message = None;
        let worker = job.clone();
        std::thread::spawn(move || {
            // The newest release, looked up now: there may be one since the
            // last check. The one offered counts when nobody answers.
            let status = which.status(enabled);
            let newest = which.app().check(&status, true, interval).and_then(|found| found.ok_or_else(|| status.blocked.as_ref().map_or_else(String::new, |blocked| blocked.note(which.app()))));
            let update = match (newest, offered) {
                (Err(_), Some(offered)) if status.managed() => Ok(offered),
                (newest, _) => newest,
            };
            let result = update.and_then(|update| which.apply(&update, &reporter(worker.clone())));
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
            super::apps_page::apps_changed(cx);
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
            super::apps_page::apps_changed(cx);
        });
        cx.notify();
    }

    /// Asks for the newest release of each app that is switched on (one
    /// request each; nothing else is checked).
    fn bundled_check(&mut self, cx: &mut Context<Self>) {
        if self.updates.checking || self.updates.apps_checking {
            return;
        }
        (self.updates.apps_checking, self.updates.apps_asked) = (true, true);
        self.updates.bundled.iter_mut().for_each(|card| card.message = None);
        let snapshot = mandara_ui::state::config(cx).read(cx).snapshot();
        let (apps, interval) = (snapshot.apps.clone(), snapshot.updates.interval());
        let task = cx.background_executor().spawn(async move { Bundled::ALL.map(|which| which.app().check(&which.status(which.enabled(&apps)), true, interval)) });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |view, cx| {
                view.updates.apps_checking = false;
                for (card, result) in view.updates.bundled.iter_mut().zip(results) {
                    card.checked(result);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Starts Mandara's copy.
    fn bundled_open(&mut self, which: Bundled, cx: &mut Context<Self>) {
        let started = Self::apps_start(&which.open_argv());
        self.updates.bundled[which as usize].message = started.err().map(|e| (false, e));
        cx.notify();
    }

    /// Applications → Mandara apps.
    pub(super) fn apps_mandara_tab(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let asked = self.updates.apps_asked;
        let checking = self.updates.checking || self.updates.apps_checking;
        let rows: Vec<Div> = Bundled::ALL.into_iter().filter_map(|which| self.bundled_row(which, which.enabled(&cfg.apps), Place::Applications { asked }, p, cx)).collect();
        let checked_at = self.updates.bundled.iter().filter_map(|c| c.update.as_ref()).map(|u| u.checked_at).max().filter(|_| asked && !checking);
        let check = button("apps-mandara-check", "refresh", if checking { t("Checking…") } else { t("Check for updates") }, !asked, p).when(!checking, |el| el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.bundled_check(cx))));
        let head = div()
            .row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(SPACE_12_PX))
            .child(div().flex_1().min_w(px(DIM_240_PX)).child(Self::apps_intro(t("The apps that come along with Mandara, each made by its own project. A newer version shows up here after you press Check for updates."), p)))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_10_PX))
                    .children(checked_at.map(|at| div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).font_features(mandara_ui::fonts::tabular_nums()).child(mandara_ui::plugins::updates::checked_label(at as i64))))
                    .child(check),
            );
        // One group, its rows parted by hairlines.
        let group = card(p).children(rows.into_iter().enumerate().map(|(i, row)| row.when(i > 0, |el| el.pt(px(SPACE_12_PX)).border_t_1().border_color(p.on_surface.with_alpha(ALPHA_8).hsla()))));
        div().row().flex_col().gap(px(SPACE_14_PX)).child(head).child(group).into_any_element()
    }

    /// The app's row on the updates card, once its status is known.
    pub(super) fn bundled_banner(&mut self, which: Bundled, enabled: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.bundled_row(which, enabled, Place::About, p, cx)?;
        Some(row.p(px(SPACE_16_PX)).rounded(px(RADIUS_18_PX)).bg(p.surface_container_high.with_alpha(ALPHA_60).hsla()).into_any_element())
    }

    fn bundled_row(&mut self, which: Bundled, enabled: bool, place: Place, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<Div> {
        if self.updates.bundled[which as usize].status.as_ref().is_none_or(|(read_for, _)| *read_for != enabled) {
            self.bundled_refresh(which, enabled, cx);
        }
        let card = &self.updates.bundled[which as usize];
        let (_, status) = card.status.as_ref()?;
        let installed = status.installed.clone();
        let update = card.offered(enabled).filter(|_| place != Place::Applications { asked: false }).cloned();
        let install = place != Place::About && card.installable(enabled);
        let check_error = card.check_error.as_ref().filter(|_| enabled && status.managed());
        let running = card.job.as_ref().map(|j| {
            let j = lock(j);
            (if j.step.is_empty() { t("Working…").to_string() } else { j.step.clone() }, j.done, j.total)
        });
        // Nothing to say about an app Mandara never installed and leaves
        // alone, or one that is yours to add.
        if place == Place::About && installed.is_none() && running.is_none() && card.message.is_none() && (which.optional() || matches!(status.blocked, Some(Blocked::Off | Blocked::Unsupported))) {
            return None;
        }
        let state = match (&status.blocked, &installed, &update) {
            (Some(blocked), _, _) => blocked.note(which.app()),
            (None, Some(v), Some(u)) if u.available => format!("{v} → {} · {}", u.release.version, su::human_size(u.download_size())),
            (None, Some(v), Some(_)) => format!("{v} · {}", t("Up to date")),
            // Nobody asked yet whether there is a newer one.
            (None, Some(v), None) => v.clone(),
            (None, None, Some(u)) => mandara_i18n::fill(&format!("{} · {{version}} · {{size}}", t("Not installed")), &[("version", &u.release.version), ("size", &su::human_size(u.download_size()))]),
            (None, None, None) => t("Not installed").to_string(),
        };
        let (title, [open_id, on_id, apply_id, remove_id]) = match which {
            Bundled::Skwir => (t("{app}, Mandara's Files app"), ["skwir-open", "skwir-on", "skwir-apply", "skwir-remove"]),
            Bundled::Playhead => (t("{app}, Mandara's Music app"), ["playhead-open", "playhead-on", "playhead-apply", "playhead-remove"]),
            Bundled::Con => (t("{app}, a terminal you can add"), ["con-open", "con-on", "con-apply", "con-remove"]),
        };
        let mut actions = div().row().flex_wrap().items_center().gap(px(SPACE_8_PX));
        if running.is_none() {
            if place != Place::About {
                if installed.is_some() {
                    actions = actions.child(button(open_id, "play", t("Open"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bundled_open(which, cx))));
                }
                if which == Bundled::Con && installed.is_some() && mandara_ui::state::config(cx).read(cx).get().apps.terminal != CON.id {
                    actions = actions.child(button("con-terminal", "terminal", t("Use as my terminal"), false, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        mandara_ui::state::update_config(cx, |c| c.apps.terminal = CON.id.to_string());
                        cx.notify();
                    })));
                }
                if !enabled {
                    actions = actions.child(button(on_id, "check", t("Turn on"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        mandara_ui::state::update_config(cx, move |c| match which {
                            Bundled::Skwir => c.apps.skwir = true,
                            Bundled::Playhead => c.apps.playhead = true,
                            Bundled::Con => c.apps.con = true,
                        })
                    })));
                }
            }
            if install || update.as_ref().is_some_and(|u| u.available) {
                let label = if installed.is_some() { t("Update") } else { t("Install") };
                actions = actions.child(button(apply_id, "download", label, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bundled_apply(which, cx))));
            }
            if installed.is_some() {
                actions = actions.child(button(remove_id, "trash", t("Remove"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bundled_remove(which, cx))));
            }
        }
        let progress = running.map(|(step, done, total)| div().row().flex_col().gap(px(SPACE_4_PX)).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(step)).child(progress_bar(done, total, p)));
        let notes: Vec<_> = card.message.iter().map(|(ok, text)| (text, !ok)).chain(check_error.map(|e| (e, true))).map(|(text, failed)| super::form::note(text, failed, p)).collect();
        let picture = match which {
            Bundled::Skwir => partner_icon(&SKWIR, super::apps_page::APP_ICON_PX),
            Bundled::Con => partner_icon(&CON, super::apps_page::APP_ICON_PX),
            // The icon theme's, if it has one.
            Bundled::Playhead => super::apps_page::app_icon(PLAYHEAD.id, p),
        };
        Some(
            div()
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
                                .min_w_0()
                                .items_center()
                                .gap(px(SPACE_8_PX))
                                .child(picture)
                                .child(div().row().flex_1().min_w_0().flex_col().gap(px(SPACE_3_PX)).child(div().text_size(px(TEXT_14_PX)).font_weight(FontWeight::SEMIBOLD).child(mandara_i18n::fill(title, &[("app", &which.app().name)]))).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).font_features(mandara_ui::fonts::tabular_nums()).child(state))),
                        )
                        .child(actions),
                )
                .children(progress)
                .children(notes),
        )
    }
}
