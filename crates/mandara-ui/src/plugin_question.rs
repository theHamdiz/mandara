//! The shell's own question before a third-party plugin does something that
//! can't be taken back: end the session, install or remove software, run a
//! program, reach files.
//!
//! The window belongs to the shell. It names the plugin, shows exactly what
//! would run and what that does, and nothing in it comes from the plugin's
//! own view. Escape, Enter as it opens, and closing it any other way all
//! mean no; "Allow" takes clicks only after a moment, so a click meant for
//! something else can't land on it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{
    App, AppContext as _, BoxShadow, ClickEvent, Context, FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Window, WindowHandle, div, point,
    prelude::FluentBuilder as _, px,
};
use mandara_core::{FrameClock, LayerSurfaceSpec, SpringConfig, SpringValue, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk, tr};
use mandara_theme::{Color, MandaraPalette};

use crate::bidi::Bidi as _;
use crate::first_frame::{self, FirstFrame};
use crate::icons::icon;

/// Card geometry and type, logical px (the pairing dialog's).
const CARD_W_PX: f32 = 440.0;
const CARD_PAD_PX: f32 = 24.0;
const CARD_RADIUS_PX: f32 = 26.0;
const CARD_GAP_PX: f32 = 16.0;
const HEADER_GAP_PX: f32 = 12.0;
const HEADER_ICON_PX: f32 = 22.0;
const TITLE_PX: f32 = 17.0;
const BODY_PX: f32 = 13.5;
const BODY_LEADING_PX: f32 = 20.0;
const SMALL_PX: f32 = 12.0;
const SMALL_LEADING_PX: f32 = 17.0;
const COMMAND_PAD_PX: f32 = 12.0;
const COMMAND_RADIUS_PX: f32 = 12.0;
const BUTTON_H_PX: f32 = 40.0;
const BUTTON_PAD_PX: f32 = 18.0;
const BUTTON_RADIUS_PX: f32 = 20.0;
const GAP_SMALL_PX: f32 = 8.0;
/// Entrance slide distance, px, and the backdrop dim.
const RISE_PX: f32 = 26.0;
const SCRIM_ALPHA: f32 = 0.52;
const SHADOW_BLUR_PX: f32 = 48.0;
const SHADOW_ALPHA: f32 = 0.38;
const SHADOW_Y_PX: f32 = 18.0;
const OUTLINE_ALPHA: f32 = 0.14;
const DISABLED_ALPHA: f32 = 0.55;
const HOVER_ALPHA: f32 = 0.85;
/// Close when the appear spring is this close to zero.
const GONE: f32 = 0.01;
const APPEAR: SpringConfig = SpringConfig::new(300.0, 23.0, 1.0);
const DISAPPEAR_STIFFNESS: f32 = 420.0;
/// How long the card is up before "Allow" works.
const ARM: Duration = Duration::from_millis(600);
/// Questions waiting behind the open one (one for each plugin at most).
const MAX_WAITING: usize = 8;

/// What the person is asked.
pub struct Question {
    /// The plugin's id, and the request the question is about.
    pub plugin: String,
    pub request: u64,
    /// The plugin's name and the command, both already plain text
    /// ([`mandara_plugins::shell_control::plain`]).
    pub name: String,
    pub command: String,
    /// What the shell says the command does (a `tk` key).
    pub summary: &'static str,
}

type Asked = (Question, async_channel::Sender<bool>);

#[derive(Default)]
struct Questions {
    window: Option<WindowHandle<QuestionCard>>,
    waiting: VecDeque<Asked>,
}
impl Global for Questions {}

impl Questions {
    fn shown(&self, cx: &App) -> bool {
        self.window.is_some_and(|h| cx.windows().iter().any(|w| w.window_id() == h.window_id()))
    }
}

/// Asks; the answer comes through the channel, which closes without one
/// when the question can't be shown or is withdrawn (a no).
pub fn ask(question: Question, cx: &mut App) -> async_channel::Receiver<bool> {
    let (tx, rx) = async_channel::bounded(1);
    let questions = cx.default_global::<Questions>();
    if questions.waiting.len() < MAX_WAITING {
        questions.waiting.push_back((question, tx));
        show_next(cx);
    }
    rx
}

/// Whether a question is up or about to be.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Questions>().is_some_and(|q| !q.waiting.is_empty() || q.shown(cx))
}

/// The request went (cancelled, its grant revoked, its plugin unloaded):
/// its question goes too.
pub fn withdraw(plugin: &str, request: u64, cx: &mut App) {
    if !cx.has_global::<Questions>() {
        return;
    }
    let about = |q: &Question| q.plugin == plugin && q.request == request;
    cx.global_mut::<Questions>().waiting.retain(|(q, _)| !about(q));
    if let Some(window) = cx.global::<Questions>().window {
        let _ = window.update(cx, |card, _, cx| {
            if about(&card.question) {
                card.answer(false, cx);
            }
        });
    }
}

fn show_next(cx: &mut App) {
    while !cx.global::<Questions>().shown(cx) {
        // One that can't be shown is a no: the next takes its place.
        let Some((question, answer)) = cx.global_mut::<Questions>().waiting.pop_front() else { return };
        // A plugin may have shown one with words of its own.
        crate::osd::clear(cx);
        // The focused monitor: its display and size together.
        let (display, (w, h)) = crate::outputs::overlay_target(cx);
        let mut spec = LayerSurfaceSpec::overlay(SurfaceRole::Lock, gpui::size(px(w), px(h)), display).with_keyboard(KeyboardInteractivity::Exclusive);
        spec.layer = Layer::Overlay;
        spec.anchor = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
        let handle = cx
            .open_window(spec.window_options(), move |window, cx| cx.new(|cx| QuestionCard::new(question, answer, (w, h), window, cx)))
            .map_err(|e| tracing::error!("plugin question: {e:#}"))
            .ok();
        cx.global_mut::<Questions>().window = handle;
    }
}

struct QuestionCard {
    question: Question,
    answer: async_channel::Sender<bool>,
    /// Which button Enter presses: no, until the person moves to yes.
    on_allow: bool,
    /// When the card was first drawn.
    since: Option<Instant>,
    focus: FocusHandle,
    appear: SpringValue<f32>,
    clock: FrameClock,
    closing: bool,
    first: FirstFrame,
}

impl QuestionCard {
    fn new(question: Question, answer: async_channel::Sender<bool>, expected: (f32, f32), window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        // However the window goes (answered, never drawn, its monitor
        // unplugged), the next question follows.
        cx.on_release(|_, cx| cx.defer(show_next)).detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        first_frame::guard("plugin question", window, cx, |this| this.first.drawn(), |this, cx| this.answer(false, cx));
        let mut appear = SpringValue::new(0.0, APPEAR);
        appear.set_target(1.0);
        Self { question, answer, on_allow: false, since: None, focus, appear, clock: FrameClock::new(), closing: false, first: FirstFrame::new(expected) }
    }

    fn armed(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() >= ARM)
    }

    /// The first answer counts; a yes before the card is armed is nothing.
    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if self.closing || (yes && !self.armed()) {
            return;
        }
        let _ = self.answer.try_send(yes);
        self.closing = true;
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "escape" => self.answer(false, cx),
            "tab" | "left" | "right" => {
                self.on_allow = !self.on_allow;
                cx.notify();
            }
            // A key held down from before never answers.
            "enter" | "space" if !e.is_held => self.answer(self.on_allow, cx),
            _ => {}
        }
    }

    fn button(&self, id: &'static str, label: &'static str, yes: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.on_allow == yes;
        let ready = !yes || self.armed();
        div()
            .id(id)
            .h(px(BUTTON_H_PX))
            .px(px(BUTTON_PAD_PX))
            .rounded(px(crate::style::radius(BUTTON_RADIUS_PX)))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(BODY_PX))
            .font_weight(FontWeight::MEDIUM)
            .border_2()
            .border_color(if chosen { p.primary.hsla() } else { p.primary.with_alpha(0.0).hsla() })
            .bg(p.surface_container_high.hsla())
            .opacity(if ready { 1.0 } else { DISABLED_ALPHA })
            .when(ready, |b| b.cursor_pointer().hover(|s| s.opacity(HOVER_ALPHA)))
            .child(tr(label))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(yes, cx)))
    }
}

impl Render for QuestionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        if !self.first.ready((f32::from(vp.width), f32::from(vp.height))) && !self.closing {
            window.request_animation_frame();
            return div().id("plugin-question-root").size_full().track_focus(&self.focus).into_any_element();
        }
        if self.since.is_none() {
            self.since = Some(Instant::now());
            // Draw "Allow" as ready once it is.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ARM).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let p = mandara_core::frame_palette(window, cx);
        let f = crate::fonts::fonts(cx);
        self.appear.set_config(if self.closing { SpringConfig::critical(DISAPPEAR_STIFFNESS) } else { APPEAR });
        self.appear.set_target(if self.closing { 0.0 } else { 1.0 });
        let moving = self.appear.step(self.clock.tick(Instant::now()));
        if self.closing && self.appear.value() <= GONE {
            window.remove_window();
        } else if moving {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        let shown = self.appear.value().clamp(0.0, 1.0);
        let title = tf("Allow {plugin} to do this?", &[("plugin", &self.question.name)]);
        let header = div()
            .row()
            .items_center()
            .gap(px(HEADER_GAP_PX))
            .child(icon("alert", HEADER_ICON_PX, p.warning_amber))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(TITLE_PX)).font_weight(FontWeight::SEMIBOLD).child(crate::bidi::paragraph(title)))
                    // Its id, which no name can stand in for.
                    .child(div().text_size(px(SMALL_PX)).line_height(px(SMALL_LEADING_PX)).text_color(p.on_surface_variant.hsla()).child(crate::bidi::ltr_isolate(&self.question.plugin))),
            );
        // Left to right in every language: it is a command.
        let command = div()
            .w_full()
            .p(px(COMMAND_PAD_PX))
            .rounded(px(crate::style::radius(COMMAND_RADIUS_PX)))
            .bg(p.surface_container_high.hsla())
            .border_1()
            .border_color(p.outline.with_alpha(OUTLINE_ALPHA).hsla())
            .font_family(f.mono.clone())
            .text_size(px(SMALL_PX))
            .line_height(px(SMALL_LEADING_PX))
            .text_left()
            .child(crate::bidi::ltr_isolate(&self.question.command));
        let mut shadows = mandara_core::glass_rim(p.specular_rim_light, p.specular_rim_shadow);
        shadows.push(BoxShadow { color: Color::hex("#000000").with_alpha(SHADOW_ALPHA).hsla(), offset: point(px(0.0), px(SHADOW_Y_PX)), blur_radius: px(SHADOW_BLUR_PX), spread_radius: px(0.0), inset: false });
        let buttons = div().row().justify_end().gap(px(GAP_SMALL_PX)).child(self.button("plugin-question-deny", tk("Don't allow"), false, &p, cx)).child(self.button("plugin-question-allow", tk("Allow"), true, &p, cx));
        let card = div()
            .id("plugin-question-card")
            .occlude()
            .w(px(CARD_W_PX))
            .mt(px((1.0 - shown) * RISE_PX))
            .opacity(shown)
            .p(px(CARD_PAD_PX))
            .rounded(px(crate::style::radius(CARD_RADIUS_PX)))
            .bg(p.surface_container.hsla())
            .border_1()
            .border_color(p.outline.with_alpha(OUTLINE_ALPHA).hsla())
            .shadow(shadows)
            .flex()
            .flex_col()
            .gap(px(CARD_GAP_PX))
            .child(header)
            .child(div().text_size(px(BODY_PX)).line_height(px(BODY_LEADING_PX)).child(crate::bidi::paragraph(tr(self.question.summary))))
            .child(command)
            .child(
                div()
                    .text_size(px(SMALL_PX))
                    .line_height(px(SMALL_LEADING_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(crate::bidi::paragraph(t("A plugin you installed asked for this. Mandara asks every time, and nothing happens unless you allow it."))),
            )
            .child(buttons);
        div()
            .id("plugin-question-root")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.on_key(e, cx)))
            .font_family(f.ui.clone())
            .text_start()
            .text_color(p.on_surface.hsla())
            .bg(p.surface_dim.with_alpha(SCRIM_ALPHA * shown).hsla())
            .flex()
            .items_center()
            .justify_center()
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(plugin: &str, request: u64) -> Question {
        Question { plugin: plugin.into(), request, name: plugin.into(), command: "session do reboot".into(), summary: "" }
    }

    /// No answer is a no, whichever way the question goes away.
    #[test]
    fn a_question_that_is_withdrawn_or_has_no_room_is_a_no() {
        crate::test_app::run(&[|cx| {
            let (tx, rx) = async_channel::bounded(1);
            cx.default_global::<Questions>().waiting.push_back((question("a", 1), tx));
            withdraw("a", 2, cx);
            assert!(!rx.is_closed(), "another request's question stays");
            withdraw("a", 1, cx);
            assert!(rx.is_closed() && rx.try_recv().is_err());
            for i in 0..MAX_WAITING as u64 {
                let (tx, _) = async_channel::bounded(1);
                cx.global_mut::<Questions>().waiting.push_back((question("b", i), tx));
            }
            assert!(ask(question("c", 1), cx).is_closed());
        }]);
    }
}
