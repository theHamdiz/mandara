//! The session card: lock, sleep and power off from a sidebar tab or a
//! hover panel. Actions that end the session ask for a second click.

use std::time::Duration;

use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use mandara_core::ToGpui as _;
use mandara_services::SessionAction;

use crate::icons::icon;

const ICON_PX: f32 = 16.0;
/// How long an action waits for its confirming click.
const ARMED_FOR: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct SessionCard {
    armed: Option<SessionAction>,
}

fn glyph(action: SessionAction) -> &'static str {
    match action {
        SessionAction::Lock => "lock",
        SessionAction::Logout => "logout",
        SessionAction::Suspend => "moon",
        SessionAction::Hibernate => "hibernate",
        SessionAction::Reboot => "restart",
        SessionAction::Shutdown => "power",
    }
}

impl Render for SessionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = mandara_core::frame_palette(window, cx);
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(8.0))
            .rounded(px(16.0))
            .bg(palette.surface_container.hsla());
        for action in SessionAction::ALL {
            let armed = self.armed == Some(action);
            let label = if armed {
                mandara_i18n::t("Click again to confirm")
            } else {
                action.label()
            };
            let ink = if armed {
                palette.urgent_coral
            } else {
                palette.on_surface
            };
            list = list.child(
                div()
                    .id(action.id())
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.surface_container_high.hsla()))
                    .text_color(ink.hsla())
                    .child(icon(glyph(action), ICON_PX, ink))
                    .child(label)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        // A double click is one decision, not a confirmation.
                        if event.click_count() > 1 {
                            return;
                        }
                        if action.is_destructive() && this.armed != Some(action) {
                            this.armed = Some(action);
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(ARMED_FOR).await;
                                let _ = this.update(cx, |this, cx| {
                                    this.armed = None;
                                    cx.notify();
                                });
                            })
                            .detach();
                        } else {
                            this.armed = None;
                            if let Err(error) = super::session::run(action, cx) {
                                tracing::warn!("session card: {error}");
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        list
    }
}
