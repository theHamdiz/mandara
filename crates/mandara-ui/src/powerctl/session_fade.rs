//! Signing out, restarting and shutting down fade every output to the
//! login screen's colour first, so the desktop never cuts to a console.
//!
//! The session's worker thread asks for the cover ([`Cover::fade`]): it
//! reads the colour ([`mandara_services::vt::fill`]), the UI opens one
//! overlay per output that fades in over [`FADE`] and takes no input, and
//! the worker waits for it before the console is blanked in the same
//! colour and the compositor or logind is asked to end the session.
//!
//! The overlay exists only for that action. It goes again when the action
//! fails or the worker ends without finishing, after [`PROMPT_GRACE`] while
//! the action still waits (a password prompt must stay visible; it comes
//! back once the action is under way), and after [`GONE_BY`] at the latest.

use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, AsyncApp, Context, Global, IntoElement, Render, Styled, Window, WindowHandle, div, px, size};
use mandara_core::{LayerSurfaceSpec, SurfaceRole, ToGpui};
use mandara_services::vt::Rgb;

/// How long the screen takes to reach the colour.
pub const FADE: Duration = Duration::from_millis(180);
/// A frame or two for the last fade frame to reach the screen.
const SETTLE: Duration = Duration::from_millis(40);
/// Fade back out when the action fails.
const FADE_OUT: Duration = Duration::from_millis(200);
/// An action still running after this waits on something the person must
/// see (a password prompt): the screen comes back meanwhile.
const PROMPT_GRACE: Duration = Duration::from_millis(1500);
/// The session should be gone by now; if it isn't, the desktop comes back.
const GONE_BY: Duration = Duration::from_secs(30);
/// Output size assumed when nothing reports one.
const FALLBACK_OUTPUT: (f32, f32) = (1920.0, 1080.0);

enum Msg {
    Show(Rgb),
    Finished(bool),
}

/// The worker's side of one session action's cover.
pub struct Cover {
    tx: async_channel::Sender<Msg>,
}

impl Cover {
    /// Fades every output to the console's colour and returns once it is
    /// there. Reads the colour from disk: call it on the worker thread.
    pub fn fade(&self) {
        let fill = mandara_services::vt::fill();
        if self.tx.send_blocking(Msg::Show(fill)).is_ok() {
            std::thread::sleep(FADE + SETTLE);
        }
    }

    /// The action returned: on success the cover stays until the session
    /// ends; on failure the desktop comes back.
    pub fn finished(self, ok: bool) {
        let _ = self.tx.send_blocking(Msg::Finished(ok));
    }
}

#[derive(Default)]
struct Fade {
    windows: Vec<WindowHandle<FadeView>>,
    generation: u64,
}
impl Global for Fade {}

/// Prepares the cover for one session action; nothing shows until the
/// worker calls [`Cover::fade`].
pub fn cover(cx: &mut App) -> Cover {
    let (tx, rx) = async_channel::bounded(2);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok(Msg::Show(fill)) = rx.recv().await else { return };
        let mut shown = cx.update(|cx| show(fill, cx));
        let watchdog = cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(PROMPT_GRACE).await;
            cx.update(|cx| hide(shown, cx));
        });
        let finished = rx.recv().await;
        drop(watchdog);
        if let Ok(Msg::Finished(true)) = finished {
            // Under way: covered again if a prompt took the screen back.
            if !cx.update(|cx| showing(shown, cx)) {
                shown = cx.update(|cx| show(fill, cx));
            }
            cx.background_executor().timer(GONE_BY).await;
        }
        cx.update(|cx| hide(shown, cx));
    })
    .detach();
    Cover { tx }
}

/// Opens the overlay on every output; returns its generation.
fn show(fill: Rgb, cx: &mut App) -> u64 {
    hide_all(cx);
    let displays = cx.displays();
    let mut paired: Vec<(Option<gpui::DisplayId>, Option<mandara_core::OutputGeometry>)> = crate::outputs::paired(cx).into_iter().map(|(id, g)| (Some(id), g)).collect();
    if paired.is_empty() {
        paired.push((None, None));
    }
    let mut windows = Vec::with_capacity(paired.len());
    let started = Instant::now();
    for (display, geo) in paired {
        let (w, h) = geo
            .map(|g| (g.width as f32, g.height as f32))
            .or_else(|| displays.iter().find(|d| Some(d.id()) == display).map(|d| (f32::from(d.bounds().size.width), f32::from(d.bounds().size.height))))
            .unwrap_or(FALLBACK_OUTPUT);
        let spec = LayerSurfaceSpec::overlay(SurfaceRole::Osd, size(px(w), px(h)), display);
        match cx.open_window(spec.window_options(), move |_, cx| cx.new(|_| FadeView { fill, started, leaving: None, input_cleared: false })) {
            Ok(handle) => windows.push(handle),
            Err(e) => tracing::warn!("session fade: {e:#}"),
        }
    }
    let generation = cx.try_global::<Fade>().map_or(0, |f| f.generation).wrapping_add(1);
    cx.set_global(Fade { windows, generation });
    generation
}

/// Whether the cover of `generation` is still up.
fn showing(generation: u64, cx: &App) -> bool {
    cx.try_global::<Fade>().is_some_and(|f| f.generation == generation && !f.windows.is_empty())
}

/// Fades the cover of `generation` out (a newer one stays).
fn hide(generation: u64, cx: &mut App) {
    if cx.try_global::<Fade>().is_some_and(|f| f.generation == generation) {
        hide_all(cx);
    }
}

fn hide_all(cx: &mut App) {
    let Some(windows) = cx.try_global::<Fade>().map(|f| f.windows.clone()) else { return };
    let generation = cx.global::<Fade>().generation;
    cx.set_global(Fade { windows: Vec::new(), generation });
    let now = Instant::now();
    for handle in windows {
        let _ = handle.update(cx, |view, window, cx| {
            if view.leaving.is_none() {
                view.leaving = Some((now, view.alpha(now)));
                window.refresh();
                cx.notify();
            }
        });
    }
}

pub struct FadeView {
    fill: Rgb,
    started: Instant,
    /// Fading out since, from this alpha.
    leaving: Option<(Instant, f32)>,
    input_cleared: bool,
}

impl FadeView {
    fn alpha(&self, now: Instant) -> f32 {
        match self.leaving {
            Some((since, from)) => from * (1.0 - fade_in_at(now.duration_since(since), FADE_OUT)),
            None => fade_in_at(now.duration_since(self.started), FADE),
        }
    }
}

/// Smoothstep over `length`: 0 at the start, 1 once `elapsed` reaches it.
fn fade_in_at(elapsed: Duration, length: Duration) -> f32 {
    let p = (elapsed.as_secs_f32() / length.as_secs_f32().max(f32::EPSILON)).clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

impl Render for FadeView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !self.input_cleared {
            window.set_input_region(Some(&[]));
            self.input_cleared = true;
        }
        let now = Instant::now();
        let alpha = self.alpha(now);
        match self.leaving {
            Some((since, _)) if now.duration_since(since) >= FADE_OUT => window.remove_window(),
            Some(_) => window.request_animation_frame(),
            None if now.duration_since(self.started) < FADE => window.request_animation_frame(),
            None => {}
        }
        let Rgb { r, g, b } = self.fill;
        div().size_full().bg(mandara_theme::Color::from_rgba8(r, g, b, u8::MAX).with_alpha(alpha).hsla())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fade_eases_into_the_full_colour() {
        assert_eq!(fade_in_at(Duration::ZERO, FADE), 0.0);
        assert_eq!(fade_in_at(FADE, FADE), 1.0);
        assert_eq!(fade_in_at(FADE * 3, FADE), 1.0);
        let mut last = 0.0;
        for ms in (0..=FADE.as_millis() as u64).step_by(10) {
            let a = fade_in_at(Duration::from_millis(ms), FADE);
            assert!(a >= last, "never brightens back");
            last = a;
        }
        assert!((150..=200).contains(&FADE.as_millis()), "a short fade");
    }

    /// The worker waits for the fade; a worker that ends without
    /// finishing (a panic) releases the cover.
    #[test]
    fn the_worker_waits_for_the_fade() {
        let (tx, rx) = async_channel::bounded(2);
        let cover = Cover { tx };
        let started = Instant::now();
        cover.fade();
        assert!(started.elapsed() >= FADE, "the session ends only once the screen is covered");
        assert!(matches!(rx.try_recv(), Ok(Msg::Show(_))));
        cover.finished(false);
        assert!(matches!(rx.try_recv(), Ok(Msg::Finished(false))));
        // No UI listening: fading never blocks for more than the fade.
        drop(rx);
        let (tx, rx) = async_channel::bounded(2);
        drop(rx);
        let started = Instant::now();
        Cover { tx }.fade();
        assert!(started.elapsed() < FADE);
    }
}
