//! The network password dialog: a modal overlay (like the Bluetooth pairing
//! dialog) answering [`mandara_services::nm_agent`] requests: the password
//! of a Wi-Fi network joined from the network panel, an 802.1X, VPN or
//! mobile-broadband secret, or a new password after the last one failed.
//! One request shows at a time; NetworkManager cancelling a request closes
//! its dialog.
//!
//! `mandara msg network secrets-demo <kind>` previews the dialog with a
//! fake network (answers go nowhere).

use std::collections::VecDeque;
use std::time::Instant;

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use std::ops::Range;

use gpui::{
    App, AppContext as _, Bounds, BoxShadow, ClickEvent, Context, ElementInputHandler, EntityInputHandler, FocusHandle, FontWeight, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render, StatefulInteractiveElement, Styled, TextInputConfiguration, UTF16Selection, Window,
    WindowHandle, canvas, div, point, prelude::FluentBuilder as _, px,
};
use mandara_core::{FrameClock, LayerSurfaceSpec, SpringConfig, SpringValue, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginRegistry};
use mandara_services::nm_agent::{self, AgentStatus, FieldKind, SecretAgent, SecretEvent, SecretField, SecretKind, SecretReply, SecretRequest};
use mandara_theme::Color;
use serde_json::json;
use zeroize::{Zeroize as _, Zeroizing};

use crate::bidi::Bidi as _;
use crate::first_frame::{self, FirstFrame};
use crate::icons::icon;

/// Card geometry and type, logical px.
const CARD_W_PX: f32 = 420.0;
const CARD_PAD_PX: f32 = 24.0;
const CARD_RADIUS_PX: f32 = 26.0;
const CARD_GAP_PX: f32 = 16.0;
const DISC_PX: f32 = 52.0;
const DISC_ICON_PX: f32 = 24.0;
const TITLE_PX: f32 = 17.0;
const BODY_PX: f32 = 13.5;
const BODY_LEADING_PX: f32 = 20.0;
const SMALL_PX: f32 = 12.0;
/// Input pills, their label and the reveal button.
const PILL_H_PX: f32 = 46.0;
const PILL_RADIUS_PX: f32 = 23.0;
const PILL_ICON_PX: f32 = 15.0;
const REVEAL_ICON_PX: f32 = 16.0;
const FIELD_GAP_PX: f32 = 6.0;
const FIELDS_GAP_PX: f32 = 12.0;
/// The caret after the typed text.
const CARET_W_PX: f32 = 2.0;
const CARET_H_PX: f32 = 18.0;
const BUTTON_H_PX: f32 = 40.0;
const BUTTON_PAD_PX: f32 = 18.0;
const BUTTON_RADIUS_PX: f32 = 20.0;
const GAP_SMALL_PX: f32 = 8.0;
const GAP_PX: f32 = 10.0;
const HEADER_GAP_PX: f32 = 14.0;
/// Entrance slide distance, px, and the backdrop dim.
const RISE_PX: f32 = 26.0;
const SCRIM_ALPHA: f32 = 0.52;
const CARD_ALPHA: f32 = 0.94;
const SHADOW_BLUR_PX: f32 = 48.0;
const SHADOW_ALPHA: f32 = 0.38;
const SHADOW_Y_PX: f32 = 18.0;
const GLOW_ALPHA: f32 = 0.35;
const GLOW_BLUR_PX: f32 = 16.0;
const GLOW_Y_PX: f32 = 4.0;
const TINT_ALPHA: f32 = 0.14;
const TINT_BORDER_ALPHA: f32 = 0.28;
const OUTLINE_ALPHA: f32 = 0.14;
const FOCUS_BORDER_ALPHA: f32 = 0.6;
const DISABLED_ALPHA: f32 = 0.55;
const HINT_ALPHA: f32 = 0.7;
/// Gradient angle of the primary button.
const GRADIENT_DEG: f32 = 135.0;
/// Close when the appear spring is this close to zero.
const GONE: f32 = 0.01;
/// The longest secret the dialog takes, characters: far beyond any real
/// password (WPA stops at 63), short enough to bound the buffer. Longer
/// input is refused with a message, never cut.
const MAX_SECRET_CHARS: usize = 1024;
/// Bytes reserved per field up front (4 per character, UTF-8's widest), so
/// typing never reallocates and strands secret bytes in freed memory.
const INPUT_CAPACITY: usize = MAX_SECRET_CHARS * 4;
const APPEAR: SpringConfig = SpringConfig::new(300.0, 23.0, 1.0);
const DISAPPEAR_STIFFNESS: f32 = 420.0;
/// What a hidden character shows.
const MASK: char = '•';

/// Shell-wide state.
#[derive(Default)]
pub struct SecretsUi {
    /// Keeps the agent's reply channel alive for the shell's lifetime.
    _agent: Option<SecretAgent>,
    window: Option<WindowHandle<SecretsDialog>>,
    queue: VecDeque<(SecretRequest, SecretAgent)>,
    pub status: Option<AgentStatus>,
}
impl Global for SecretsUi {}

/// Starts the agent (when `network.secret_agent`) and wires it to the dialog.
pub fn init(cx: &mut App) {
    let enabled = crate::state::config(cx).read(cx).get().network.secret_agent;
    let agent = nm_agent::spawn_secret_agent(enabled);
    cx.set_global(SecretsUi { _agent: Some(agent.clone()), ..Default::default() });
    pump(agent, cx);
}

fn pump(agent: SecretAgent, cx: &mut App) {
    let events = agent.events.clone();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            let agent = agent.clone();
            cx.update(|cx| handle_event(event, agent, cx));
        }
    })
    .detach();
}

fn handle_event(event: SecretEvent, agent: SecretAgent, cx: &mut App) {
    if !cx.has_global::<SecretsUi>() {
        cx.set_global(SecretsUi::default());
    }
    match event {
        SecretEvent::Status(s) => cx.global_mut::<SecretsUi>().status = Some(s),
        SecretEvent::Request(req) => {
            cx.global_mut::<SecretsUi>().queue.push_back((req, agent));
            show_next(cx);
        }
        SecretEvent::Cancelled(id) => {
            cx.global_mut::<SecretsUi>().queue.retain(|(r, a)| r.id != id || !a.same(&agent));
            if let Some(handle) = cx.global::<SecretsUi>().window {
                let _ = handle.update(cx, |d, _, cx| {
                    if d.request.id == id && d.agent.same(&agent) {
                        // NetworkManager already gave up: nothing to answer.
                        d.answered = true;
                        d.close(cx);
                    }
                });
            }
        }
    }
}

fn is_open(handle: &Option<WindowHandle<SecretsDialog>>, cx: &App) -> bool {
    handle.as_ref().is_some_and(|h| cx.windows().iter().any(|w| w.window_id() == h.window_id()))
}

fn show_next(cx: &mut App) {
    if is_open(&cx.global::<SecretsUi>().window, cx) {
        return;
    }
    let Some((request, agent)) = cx.global_mut::<SecretsUi>().queue.pop_front() else { return };
    let (display, (w, h)) = crate::outputs::overlay_target(cx);
    let mut spec = LayerSurfaceSpec::overlay(SurfaceRole::Lock, gpui::size(px(w), px(h)), display).with_keyboard(KeyboardInteractivity::Exclusive);
    spec.layer = Layer::Overlay;
    spec.anchor = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
    let (id, answer) = (request.id, agent.clone());
    let handle = cx.open_window(spec.window_options(), move |window, cx| cx.new(|cx| SecretsDialog::new(request, agent, (w, h), window, cx)));
    match handle {
        Ok(handle) => cx.global_mut::<SecretsUi>().window = Some(handle),
        Err(e) => {
            // No dialog exists to cancel on drop: tell NetworkManager now and
            // move on to the next request.
            tracing::error!("network password dialog: {e:#}");
            answer.reply(SecretReply::Cancel(id));
            cx.global_mut::<SecretsUi>().window = None;
            cx.defer(show_next);
        }
    }
}

/// A field's label.
fn label(field: &SecretField) -> String {
    match field.kind {
        FieldKind::WifiPassword | FieldKind::Password => t("Password").into(),
        FieldKind::WepKey => t("WEP key").into(),
        FieldKind::KeyPassword => t("Private key password").into(),
        FieldKind::CertPassword => t("Certificate password").into(),
        FieldKind::Pin => t("PIN").into(),
        FieldKind::Other => field.key.clone(),
    }
}

/// Title, body and header icon of a request.
fn texts(req: &SecretRequest) -> (&'static str, String, &'static str) {
    let name = &req.connection;
    match &req.kind {
        SecretKind::Wifi { ssid } => (t("Wi-Fi password"), tf("Enter the password for {network}.", &[("network", ssid)]), "wifi-4"),
        SecretKind::Enterprise { identity } if !identity.is_empty() => {
            (t("Network sign-in"), tf("Enter the password for {network} as {user}.", &[("network", name), ("user", identity)]), "lock")
        }
        SecretKind::Enterprise { .. } => (t("Network sign-in"), tf("Enter the password for {network}.", &[("network", name)]), "lock"),
        SecretKind::Vpn => (t("VPN password"), tf("{network} needs a password to connect.", &[("network", name)]), "shield"),
        SecretKind::Mobile => (t("Mobile broadband"), tf("{network} needs a password to connect.", &[("network", name)]), "key"),
        SecretKind::Other => (t("Network password"), tf("{network} needs a password to connect.", &[("network", name)]), "key"),
    }
}

pub struct SecretsDialog {
    request: SecretRequest,
    agent: SecretAgent,
    /// One buffer per field, wiped when dropped or cleared.
    inputs: Vec<Zeroizing<String>>,
    focused: usize,
    reveal: bool,
    /// Typed or pasted text didn't fit [`MAX_SECRET_CHARS`].
    too_long: bool,
    /// Text an input method is composing (not yet committed).
    preedit: Zeroizing<String>,
    focus: FocusHandle,
    appear: SpringValue<f32>,
    clock: FrameClock,
    closing: bool,
    answered: bool,
    /// Waits for the size of the output it opened for, a few frames at
    /// most ([`crate::first_frame`]).
    first: FirstFrame,
}

impl SecretsDialog {
    fn new(request: SecretRequest, agent: SecretAgent, expected: (f32, f32), window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        first_frame::guard("network password", window, cx, |this| this.first.drawn(), |this, cx| {
            this.cancel(cx);
            // The guard removes the window before it renders again: advance
            // the queue from here.
            cx.defer(show_next);
        });
        let mut appear = SpringValue::new(0.0, APPEAR);
        appear.set_target(1.0);
        let inputs = request.fields.iter().map(|_| Zeroizing::new(String::with_capacity(INPUT_CAPACITY))).collect();
        Self { request, agent, inputs, focused: 0, reveal: false, too_long: false, preedit: Zeroizing::new(String::new()), focus, appear, clock: FrameClock::new(), closing: false, answered: false, first: FirstFrame::new(expected) }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
    }

    fn field_ok(&self, i: usize) -> bool {
        self.request.fields.get(i).zip(self.inputs.get(i)).is_some_and(|(f, v)| nm_agent::valid(f.kind, v))
    }

    fn ready(&self) -> bool {
        (0..self.inputs.len()).all(|i| self.field_ok(i))
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.answered {
            return;
        }
        if let Some(bad) = (0..self.inputs.len()).find(|i| !self.field_ok(*i)) {
            self.focused = bad;
            return cx.notify();
        }
        let values = self.request.fields.iter().zip(self.inputs.iter_mut()).map(|(f, v)| (f.key.clone(), std::mem::take(v))).collect();
        self.answered = true;
        self.agent.reply(SecretReply::Values(self.request.id, values));
        self.close(cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.answered {
            self.answered = true;
            self.agent.reply(SecretReply::Cancel(self.request.id));
        }
        self.close(cx);
    }

    /// Appends committed text to the focused field, all or nothing: text
    /// that would pass [`MAX_SECRET_CHARS`] is refused (and said so).
    fn type_text(&mut self, text: &str) {
        let Some(input) = self.inputs.get_mut(self.focused) else { return };
        let add = text.chars().filter(|c| !c.is_control()).count();
        if input.chars().count() + add > MAX_SECRET_CHARS {
            self.too_long = true;
            return;
        }
        self.too_long = false;
        input.extend(text.chars().filter(|c| !c.is_control()));
    }

    fn input_len_utf16(&self) -> usize {
        self.inputs.get(self.focused).map_or(0, |i| i.encode_utf16().count())
    }

    /// Shortcuts only: typed text arrives through the input handler
    /// ([`EntityInputHandler`]), input methods included.
    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let n = self.inputs.len().max(1);
        match k.key.as_str() {
            "escape" => self.cancel(cx),
            "enter" => self.submit(cx),
            "tab" => self.focused = if k.modifiers.shift { (self.focused + n - 1) % n } else { (self.focused + 1) % n },
            "backspace" => {
                self.too_long = false;
                if let Some(input) = self.inputs.get_mut(self.focused) {
                    if k.modifiers.control {
                        input.zeroize();
                    } else {
                        input.pop();
                    }
                }
            }
            "u" if k.modifiers.control => {
                self.too_long = false;
                if let Some(input) = self.inputs.get_mut(self.focused) {
                    input.zeroize();
                }
            }
            "v" if k.modifiers.control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let text = Zeroizing::new(text);
                    self.type_text(text.trim_end_matches(['\n', '\r']));
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// Typed and input-method text. The secret never goes back to the input
/// method: it gets the caret position only.
impl EntityInputHandler for SecretsDialog {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.input_len_utf16();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let start = self.input_len_utf16();
        (!self.preedit.is_empty()).then(|| start..start + self.preedit.encode_utf16().count())
    }

    /// The input method gave up composing (focus moved, a click): what it
    /// showed becomes part of the password, as it would in any text field.
    /// Deleting a composition comes as an empty `replace_and_mark`.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let composed = Zeroizing::new(std::mem::take(&mut *self.preedit));
        self.type_text(&composed);
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.zeroize();
        self.type_text(text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, new_text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.zeroize();
        self.preedit.push_str(new_text);
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, element_bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn text_input_configuration(&mut self, _: &mut Window, _: &mut Context<Self>) -> TextInputConfiguration {
        // No autocorrect, capitals or suggestions in a password.
        TextInputConfiguration::default()
    }
}

impl Drop for SecretsDialog {
    fn drop(&mut self) {
        // Closed without an answer (e.g. the shell exits): cancel.
        if !self.answered {
            self.agent.reply(SecretReply::Cancel(self.request.id));
        }
    }
}

fn shadow(color: gpui::Hsla, blur: f32, y: f32) -> BoxShadow {
    BoxShadow { color, offset: point(px(0.0), px(y)), blur_radius: px(blur), spread_radius: px(0.0), inset: false }
}

impl Render for SecretsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let settled = self.first.ready((f32::from(vp.width), f32::from(vp.height)));
        if !settled && !self.closing {
            window.request_animation_frame();
            return div().id("nm-secret-root").size_full().track_focus(&self.focus).into_any_element();
        }
        let p = mandara_core::frame_palette(window, cx);
        let f = crate::fonts::fonts(cx);
        self.appear.set_config(if self.closing { SpringConfig::critical(DISAPPEAR_STIFFNESS) } else { APPEAR });
        self.appear.set_target(if self.closing { 0.0 } else { 1.0 });
        let moving = self.appear.step(self.clock.tick(Instant::now()));
        if self.closing && self.appear.value() <= GONE {
            window.remove_window();
            cx.defer(show_next);
        } else if moving {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        let shown = self.appear.value().clamp(0.0, 1.0);
        let (title, body, glyph) = texts(&self.request);
        let header = div()
            .row()
            .items_center()
            .gap(px(HEADER_GAP_PX))
            .child(
                div()
                    .size(px(DISC_PX))
                    .flex_none()
                    .rounded_full()
                    .bg(p.primary.with_alpha(TINT_ALPHA).hsla())
                    .border_1()
                    .border_color(p.primary.with_alpha(TINT_BORDER_ALPHA).hsla())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, DISC_ICON_PX, p.primary)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(TITLE_PX)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_size(px(SMALL_PX)).text_color(p.on_surface_variant.hsla()).truncate().child(self.request.connection.clone())),
            );
        let note = if self.request.retry {
            Some((t("That didn't work — try again").to_string(), p.urgent_coral))
        } else {
            self.request.message.clone().map(|m| (m, p.on_surface_variant))
        };
        let fields = div().flex().flex_col().gap(px(FIELDS_GAP_PX)).children(self.request.fields.iter().enumerate().map(|(i, field)| {
            let input = &self.inputs[i];
            let focused = i == self.focused;
            let preedit = if focused { self.preedit.as_str() } else { "" };
            let text = if self.reveal { format!("{}{preedit}", input.as_str()) } else { MASK.to_string().repeat(input.chars().count() + preedit.chars().count()) };
            let bad = !input.is_empty() && !self.field_ok(i);
            let pill = div()
                .id(("nm-secret-field", i))
                .h(px(PILL_H_PX))
                .px(px(BUTTON_PAD_PX))
                .rounded(px(crate::style::radius(PILL_RADIUS_PX)))
                .bg(p.surface_container_high.hsla())
                .border_1()
                .border_color(if focused { p.primary.with_alpha(FOCUS_BORDER_ALPHA).hsla() } else { p.outline.with_alpha(OUTLINE_ALPHA).hsla() })
                .shadow(mandara_core::glass_rim(p.specular_rim_light, p.specular_rim_shadow))
                .row()
                .items_center()
                .gap(px(GAP_PX))
                .font_family(f.mono.clone())
                .cursor_text()
                .child(icon(if field.kind == FieldKind::Pin { "keyboard" } else { "key" }, PILL_ICON_PX, p.on_surface_variant))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .typed_row(if self.reveal { &text } else { "" })
                        .items_center()
                        .overflow_hidden()
                        .child(if input.is_empty() && !focused {
                            div().text_color(p.on_surface_variant.with_alpha(HINT_ALPHA).hsla()).child(label(field)).into_any_element()
                        } else {
                            div().truncate().child(text).into_any_element()
                        })
                        .when(focused, |el| el.child(div().flex_none().w(px(CARET_W_PX)).h(px(CARET_H_PX)).bg(p.primary.hsla()))),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.focused = i;
                    cx.notify();
                }));
            let caption = if focused && self.too_long {
                Some((tf("That's too long: at most {n} characters", &[("n", &MAX_SECRET_CHARS)]), p.urgent_coral))
            } else if bad && field.kind == FieldKind::WifiPassword {
                Some((t("8 to 63 characters, or 64 hex digits").to_string(), p.urgent_coral))
            } else if self.request.fields.len() > 1 {
                Some((label(field), p.on_surface_variant))
            } else {
                None
            };
            div()
                .flex()
                .flex_col()
                .gap(px(FIELD_GAP_PX))
                .child(pill)
                .children(caption.map(|(c, color)| div().px(px(BUTTON_PAD_PX)).text_size(px(SMALL_PX)).text_color(color.hsla()).child(c)))
        }));
        let ready = self.ready();
        let reveal = div()
            .id("nm-secret-reveal")
            .h(px(BUTTON_H_PX))
            .px(px(BUTTON_PAD_PX))
            .rounded(px(crate::style::radius(BUTTON_RADIUS_PX)))
            .row()
            .items_center()
            .gap(px(GAP_SMALL_PX))
            .text_size(px(BODY_PX))
            .text_color(p.on_surface_variant.hsla())
            .hover(|s| s.opacity(HINT_ALPHA))
            .cursor_pointer()
            .child(icon(if self.reveal { "eye-off" } else { "eye" }, REVEAL_ICON_PX, p.on_surface_variant))
            .child(if self.reveal { t("Hide") } else { t("Show") })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.reveal = !this.reveal;
                cx.notify();
            }));
        let primary = div()
            .id("nm-secret-connect")
            .h(px(BUTTON_H_PX))
            .px(px(BUTTON_PAD_PX))
            .rounded(px(crate::style::radius(BUTTON_RADIUS_PX)))
            .flex()
            .items_center()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(BODY_PX))
            .text_color(p.on_primary.hsla())
            .bg(mandara_core::oklab_gradient(GRADIENT_DEG, p.accent_gradient_start, p.accent_gradient_end))
            .shadow(vec![shadow(p.primary_glow.with_alpha(GLOW_ALPHA).hsla(), GLOW_BLUR_PX, GLOW_Y_PX)])
            .opacity(if ready { 1.0 } else { DISABLED_ALPHA })
            .cursor_pointer()
            .child(t("Connect"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx)));
        let secondary = div()
            .id("nm-secret-cancel")
            .h(px(BUTTON_H_PX))
            .px(px(BUTTON_PAD_PX))
            .rounded(px(crate::style::radius(BUTTON_RADIUS_PX)))
            .flex()
            .items_center()
            .text_size(px(BODY_PX))
            .bg(p.surface_container_high.hsla())
            .hover(|s| s.opacity(HINT_ALPHA))
            .cursor_pointer()
            .child(t("Cancel"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx)));
        let mut card_shadows = mandara_core::glass_rim(p.specular_rim_light, p.specular_rim_shadow);
        card_shadows.push(shadow(Color::hex("#000000").with_alpha(SHADOW_ALPHA).hsla(), SHADOW_BLUR_PX, SHADOW_Y_PX));
        let card = div()
            .id("nm-secret-card")
            .occlude()
            .w(px(CARD_W_PX))
            .mt(px((1.0 - shown) * RISE_PX))
            .opacity(shown)
            .p(px(CARD_PAD_PX))
            .rounded(px(crate::style::radius(CARD_RADIUS_PX)))
            .bg(p.surface_container.with_alpha(CARD_ALPHA).hsla())
            .border_1()
            .border_color(p.outline.with_alpha(OUTLINE_ALPHA).hsla())
            .shadow(card_shadows)
            .flex()
            .flex_col()
            .gap(px(CARD_GAP_PX))
            .child(header)
            .child(div().text_size(px(BODY_PX)).line_height(px(BODY_LEADING_PX)).child(crate::bidi::paragraph(body)))
            .children(note.map(|(text, color)| div().text_size(px(SMALL_PX)).text_color(color.hsla()).child(crate::bidi::paragraph(text))))
            .child(fields)
            .child(div().row().items_center().gap(px(GAP_SMALL_PX)).child(reveal).child(div().flex_1()).child(secondary).child(primary));
        let (entity, focus) = (cx.entity(), self.focus.clone());
        let input_handler = canvas(|_, _, _| (), move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)).absolute().size_full();
        div()
            .id("nm-secret-root")
            .size_full()
            .child(input_handler)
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

fn status_json(cx: &App) -> serde_json::Value {
    match cx.try_global::<SecretsUi>().and_then(|u| u.status.clone()) {
        Some(AgentStatus::Registered) => json!({ "agent": "registered" }),
        Some(AgentStatus::Disabled) => json!({ "agent": "disabled" }),
        Some(AgentStatus::Unavailable(e)) => json!({ "agent": "unavailable", "detail": e }),
        None => json!({ "agent": "starting" }),
    }
}

const DEMO_KINDS: &[&str] = &["wifi", "retry", "enterprise", "vpn"];

fn demo_request(kind: &str) -> SecretRequest {
    let field = |key: &str, kind| SecretField { key: key.into(), kind };
    let (connection, kind, fields, retry) = match kind {
        "enterprise" => ("Campus", SecretKind::Enterprise { identity: "student@example.org".into() }, vec![field("password", FieldKind::Password)], false),
        "vpn" => ("Office", SecretKind::Vpn, vec![field("password", FieldKind::Password), field("cert-pass", FieldKind::CertPassword)], false),
        "retry" => ("Home-5G", SecretKind::Wifi { ssid: "Home-5G".into() }, vec![field("psk", FieldKind::WifiPassword)], true),
        _ => ("Home-5G", SecretKind::Wifi { ssid: "Home-5G".into() }, vec![field("psk", FieldKind::WifiPassword)], false),
    };
    SecretRequest { id: 1, connection: connection.into(), kind, fields, retry, message: None }
}

pub fn register(r: &mut PluginRegistry) {
    r.command("network", CommandSpec::new("network agent", tk("Whether Mandara's password agent is registered with NetworkManager"), |_, cx| Ok(status_json(cx))));
    r.command(
        "network",
        CommandSpec::new("network secrets-demo", tk("Preview the network password dialog with a fake network (nothing connects)"), |a, cx| {
            let kind = a.str(0)?;
            pump(nm_agent::demo_agent(demo_request(kind)), cx);
            Ok(json!({ "demo": kind }))
        })
        .arg(ArgSpec::required("kind", ArgKind::Enum, tk("which prompt")).choices(DEMO_KINDS))
        .example("network secrets-demo wifi"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_texts() {
        assert_eq!(label(&SecretField { key: "psk".into(), kind: FieldKind::WifiPassword }), "Password");
        assert_eq!(label(&SecretField { key: "otp".into(), kind: FieldKind::Other }), "otp", "unknown VPN secrets keep their name");
        let (title, body, glyph) = texts(&demo_request("wifi"));
        assert_eq!((title, glyph), ("Wi-Fi password", "wifi-4"));
        assert!(body.contains("Home-5G"));
        let (_, body, _) = texts(&demo_request("enterprise"));
        assert!(body.contains("student@example.org"));
        assert!(DEMO_KINDS.iter().all(|k| !demo_request(k).fields.is_empty()));
    }
}
