//! Login & Lock Screens → Login: "The login screen runs an older copy of
//! Mandara", with an "Update login screen" button, shown while Mandara Login
//! is the login screen and its root-owned copy, greetd command or console
//! drop-in is older than this Mandara (an update that couldn't ask for the
//! password, or one from before updates refreshed it).
//!
//! Detection and the refresh are [`mandara_greeter::refresh`], the same
//! code every update path runs; both happen off the UI thread. The page is
//! rebuilt on every visit, so the last answer is kept outside it ([`LAST`])
//! and shows at once; the re-check behind it reads no binary unless one
//! changed ([`mandara_greeter::same_copy`]).

use std::path::PathBuf;
use std::sync::Mutex;

use gpui::{AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_ui::bidi::Bidi as _;
use mandara_greeter::refresh::{self, Outcome};
use mandara_i18n::{t, tf};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;

use super::GreeterPage;
use crate::tokens::*;

/// The last answer, kept across page rebuilds (`None`: not checked yet).
static LAST: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

fn remember(outdated: Option<PathBuf>) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(outdated);
}

/// The row's state.
#[derive(Default)]
pub(super) struct LoginCopy {
    /// The binary the login screen would be refreshed from, while it runs
    /// an older copy (`None`: current, not Mandara Login, a development
    /// build, or not checked yet).
    outdated: Option<PathBuf>,
    /// The refresh is running (the password prompt may be up).
    busy: bool,
}

impl LoginCopy {
    /// The state a rebuilt page starts with: the last answer.
    pub(super) fn remembered() -> LoginCopy {
        LoginCopy { outdated: LAST.lock().unwrap_or_else(|e| e.into_inner()).clone().flatten(), busy: false }
    }

    /// A refresh is running (keeps the page alive).
    pub(super) fn busy(&self) -> bool {
        self.busy
    }
}

/// Checks the login screen's copy on a background thread.
pub(super) fn spawn_check(cx: &mut Context<GreeterPage>) {
    let task = cx.background_executor().spawn(async move { refresh::installed_exe().filter(|exe| refresh::outdated(exe)) });
    cx.spawn(async move |this, cx| {
        let outdated = task.await;
        remember(outdated.clone());
        let _ = this.update(cx, |this, cx| {
            this.login_copy.outdated = outdated;
            cx.notify();
        });
    })
    .detach();
}

impl GreeterPage {
    /// "Update login screen": the same refresh as after an update (one
    /// password prompt), then checks again.
    fn update_login_copy(&mut self, cx: &mut Context<Self>) {
        let Some(exe) = self.login_copy.outdated.clone() else { return };
        if self.login_copy.busy {
            return;
        }
        self.login_copy.busy = true;
        self.message = Some((true, super::super::admin_run::waiting_message()));
        let version = mandara_services::self_update::running_version();
        let task = cx.background_executor().spawn(async move { refresh::refresh(&exe, version, true) });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.login_copy.busy = false;
                this.message = Some(match outcome {
                    Outcome::Failed(why) => (false, tf("The login screen wasn't updated: {reason}", &[("reason", &why)])),
                    // Another login screen was chosen meanwhile: the row
                    // goes with the next check.
                    Outcome::Skipped => (false, t("The login screen wasn't updated").to_string()),
                    _ => (true, t("The login screen is up to date").to_string()),
                });
                spawn_check(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The row, while the login screen runs an older copy.
    pub(super) fn login_copy_row(&self, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.login_copy.outdated.as_ref()?;
        let busy = self.login_copy.busy;
        let button = Self::button(p, "login-copy-update", if busy { t("Updating the login screen…").to_string() } else { t("Update login screen").to_string() }, "refresh", true)
            .when(busy, |el| el.opacity(ALPHA_60).cursor_default())
            .when(!busy, |el| el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_login_copy(cx))));
        Some(
            div()
                .id("login-copy")
                .min_h(px(DIM_52_PX))
                .px(px(SPACE_14_PX))
                .py(px(SPACE_10_PX))
                .rounded(px(RADIUS_18_PX))
                .bg(p.surface_container.hsla())
                .row()
                .items_center()
                .gap(px(SPACE_12_PX))
                .child(div().size(px(DIM_32_PX)).flex_none().rounded(px(RADIUS_10_PX)).bg(p.warning_amber.with_alpha(ALPHA_16).hsla()).row().items_center().justify_center().child(icon("lock", ICON_15_PX, p.warning_amber)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .row()
                        .flex_col()
                        .gap(px(SPACE_3_PX))
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(p.on_surface.hsla()).child(mandara_ui::bidi::paragraph(t("The login screen runs an older copy of Mandara"))))
                        .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Update it so signing in and out stays smooth. Your password is asked once.")))),
                )
                .child(button)
                .into_any_element(),
        )
    }
}
