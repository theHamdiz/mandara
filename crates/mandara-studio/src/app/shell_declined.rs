//! The running shell couldn't apply some of Studio's changes: it is older
//! than this Studio and doesn't know those values yet
//! (`mandara_ui::state::Delivery::Partial`). Studio saved them; this says
//! so on every page until the shell restarts.

use gpui::{AnyElement, App, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, div, px};
use mandara_i18n::{t, tf};
use mandara_theme::MandaraPalette;

use super::{compositor_page, grouped};
use crate::tokens::*;

/// The notice, when the shell left anything out.
pub(super) fn notice(p: &MandaraPalette, cx: &App) -> Option<AnyElement> {
    let declined = cx.try_global::<mandara_ui::state::ShellDeclined>()?;
    if declined.0.is_empty() {
        return None;
    }
    let settings = declined.0.join(", ");
    let restart = compositor_page::button("shell-declined-restart", "refresh", t("Restart shell"), true, p)
        .on_click(|_, _, cx| {
            if let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() {
                ipc.fire(vec!["restart".into()]);
            }
            mandara_ui::state::clear_shell_declined(cx);
        });
    let rows = vec![
        grouped::notice_row(
            "alert",
            p.warning_amber,
            t("The running shell is older than Studio"),
            tf(
                "It couldn't apply {settings}, so it keeps their current values for now. Studio saved them, and they take effect when the shell restarts.",
                &[("settings", &settings)],
            ),
            p,
        ),
        div()
            .px(px(GROUP_ROW_PAD_X_PX))
            .py(px(GROUP_ROW_PAD_Y_PX))
            .flex()
            .justify_end()
            .child(restart)
            .into_any_element(),
    ];
    Some(grouped::group(rows, false, p).into_any_element())
}
