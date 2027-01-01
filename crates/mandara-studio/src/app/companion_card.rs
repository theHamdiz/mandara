//! A companion's card (the wallpaper generator's and Boot look's): what is
//! installed beside Mandara, and Install / Update / Remove where Mandara
//! manages its own files, with the same states, wording and steps as the AI
//! agent's card. Probed on the background executor when it is created and
//! after every change; the page that shows it drops it when left.

use super::compositor_page::{badge, button, card, heading};
use crate::tokens::*;
use gpui::{ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px};
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_services::self_update::{
    Progress,
    companions::{self, Companion, Ownership, State, Status},
};
use mandara_ui::components::notice::{Level, notice};
use mandara_ui::bidi::Bidi as _;

pub(super) struct CompanionCard {
    companion: &'static Companion,
    detail: SharedString,
    /// `None` until the first probe answers.
    status: Option<Status>,
    /// The step an install or removal is on (it is running while `Some`).
    step: Option<String>,
    task: Option<gpui::Task<()>>,
    error: Option<String>,
}

impl CompanionCard {
    /// A card for `companion`, probing it at once. `detail`: what it does.
    pub(super) fn new(companion: &'static Companion, detail: SharedString, cx: &mut Context<Self>) -> Self {
        let mut card = CompanionCard { companion, detail, status: None, step: None, task: None, error: None };
        card.probe(cx);
        card
    }

    /// Whether the companion can serve this shell as it is (installed, same
    /// version, nothing running): the page then shows the card quietly.
    pub(super) fn settled(&self) -> bool {
        self.step.is_none() && self.error.is_none() && self.status.as_ref().is_some_and(|s| matches!(s.state, State::Ready { current: true, .. }))
    }

    /// Whether the companion can run, once a check or a change finished:
    /// `None` while it is still checking, installing or removing; then
    /// `Ok` when it is installed, or why it can't run.
    pub(super) fn availability(&self) -> Option<Result<(), String>> {
        if self.step.is_some() {
            return None;
        }
        Some(availability(self.companion, self.status.as_ref()?))
    }

    /// Asks the companion what it is, away from the UI thread.
    pub(super) fn probe(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let companion = self.companion;
        self.task = Some(cx.spawn(async move |this, cx| {
            let status = cx.background_executor().spawn(async move { companions::status(companion) }).await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(status);
                this.task = None;
                cx.notify();
            });
        }));
    }

    /// Installs (or updates) the companion for this exact Mandara version,
    /// or removes it, on the background executor; then probes it again.
    fn change(&mut self, install: bool, cx: &mut Context<Self>) {
        if self.step.is_some() {
            return;
        }
        let companion = self.companion;
        self.error = None;
        self.step = Some(if install { t("Preparing…") } else { t("Removing…") }.to_string());
        self.task = Some(cx.spawn(async move |this, cx| {
            let (tx, rx) = async_channel::bounded::<String>(4);
            let work = cx.background_executor().spawn(async move {
                let result = if install {
                    companions::install(companion, &|p| {
                        if let Progress::Step(step) = p {
                            let _ = tx.try_send(step);
                        }
                    })
                    .map(drop)
                } else {
                    companions::remove(companion).map(drop)
                };
                drop(tx);
                (result, companions::status(companion))
            });
            while let Ok(step) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.step = Some(step);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
            let (result, status) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(status);
                this.step = None;
                this.task = None;
                this.error = result.err();
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Whether `companion` in `status` can run, or why not (the same words
/// a request to it would fail with).
fn availability(companion: &Companion, status: &Status) -> Result<(), String> {
    match status.state {
        State::Ready { .. } => Ok(()),
        State::Missing => Err(mandara_services::companion_run::missing_message(companion)),
        State::Incompatible { .. } | State::Broken { .. } => Err(status.describe()),
    }
}

impl Render for CompanionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = mandara_ui::glass::surface_palette(window, cx);
        let id = self.companion.id;
        let mut badges = div().row().flex_wrap().gap(px(SPACE_8_PX));
        let mut actions = div().row().flex_wrap().gap(px(SPACE_8_PX));
        let mut note = None;
        match (&self.step, &self.status) {
            (Some(step), _) => badges = badges.child(badge(step.clone(), p.primary)),
            (None, None) => badges = badges.child(badge(t("Checking…"), p.on_surface_variant)),
            (None, Some(status)) => {
                let tone = match status.state {
                    State::Ready { current: true, .. } => p.success_emerald,
                    State::Ready { .. } | State::Incompatible { .. } => p.warning_amber,
                    State::Missing => p.on_surface_variant,
                    State::Broken { .. } => p.urgent_coral,
                };
                badges = badges.child(badge(status.describe(), tone));
                if let Some(size) = status.size {
                    badges = badges.child(badge(mandara_services::self_update::human_size(size), p.on_surface_variant));
                }
                if status.ownership == Ownership::SelfManaged {
                    let (label, glyph) = match status.state {
                        State::Missing => (t("Install"), "download"),
                        State::Ready { current: true, .. } => (t("Reinstall"), "refresh"),
                        _ => (t("Update"), "refresh"),
                    };
                    let filled = matches!(status.state, State::Missing | State::Incompatible { .. });
                    actions = actions.child(action(format!("{id}-companion-install"), glyph, label, filled, true, &p, cx));
                    if status.state != State::Missing {
                        actions = actions.child(action(format!("{id}-companion-remove"), "trash", t("Remove"), false, false, &p, cx));
                    }
                } else {
                    note = status.note.clone();
                }
            }
        }
        card(&p)
            .child(heading(t("Companion program"), self.detail.clone(), &p))
            .child(badges)
            .children(note.map(|n| div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(n)))
            .child(actions)
            .children(self.error.clone().map(|e| notice(Level::Error, e).draw(&p)))
    }
}

/// An Install / Update (`install`) or Remove button, keyboard reachable.
fn action(id: String, glyph: &'static str, label: impl Into<SharedString>, filled: bool, install: bool, p: &mandara_theme::MandaraPalette, cx: &mut Context<CompanionCard>) -> gpui::AnyElement {
    let focus = p.primary_container.hsla();
    button(id, glyph, label, filled, p)
        .tab_index(0)
        .focus_visible(move |style| style.bg(focus))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.change(install, cx)))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.keystroke.modifiers.modified() {
                this.change(install, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_services::self_update::companions::BOOT_LOOK;

    /// Only an installed companion that speaks this shell's protocol is
    /// usable; otherwise the page says why in the words a request would.
    #[test]
    fn availability_says_why_a_companion_cannot_run() {
        let status = |state| Status { id: BOOT_LOOK.id, title: BOOT_LOOK.title, binary: BOOT_LOOK.binary, path: Default::default(), size: None, state, ownership: Ownership::SelfManaged, note: None };
        assert_eq!(availability(&BOOT_LOOK, &status(State::Ready { version: "1".into(), current: false })), Ok(()));
        assert_eq!(availability(&BOOT_LOOK, &status(State::Missing)), Err(mandara_services::companion_run::missing_message(&BOOT_LOOK)));
        let broken = status(State::Broken { reason: "bad".into() });
        assert_eq!(availability(&BOOT_LOOK, &broken), Err(broken.describe()));
        let old = status(State::Incompatible { version: "1".into(), protocol: 0 });
        assert_eq!(availability(&BOOT_LOOK, &old), Err(old.describe()));
    }
}
