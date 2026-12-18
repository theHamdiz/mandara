//! Signing out, restarting and shutting down fade every output to the
//! login screen's colour first, so the desktop never cuts to a console.
//!
//! The session's worker thread asks for the cover ([`Cover::fade`]): it
//! reads the colour ([`mandara_services::vt::fill`]), the UI opens one
//! overlay per output that fades in over [`FADE`] and takes no input, and
//! the worker waits until every overlay drew its full colour (at most
//! [`FADE_LIMIT`]) before the console is blanked in the same colour and the
//! compositor or logind is asked to end the session.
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
/// The longest a session action waits for the cover: a busy or stuck UI
/// never holds up signing out.
const FADE_LIMIT: Duration = Duration::from_millis(1000);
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
    /// Cover in this colour, then answer once it is on screen.
    Show(Rgb, std::sync::mpsc::SyncSender<()>),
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
        self.fade_within(mandara_services::vt::fill(), FADE_LIMIT);
    }

    /// [`Self::fade`] in `fill`, waiting at most `limit` for the UI's answer.
    /// Returns whether the UI answered that the cover is up.
    fn fade_within(&self, fill: Rgb, limit: Duration) -> bool {
        let (covered, answer) = std::sync::mpsc::sync_channel(1);
        self.tx.send_blocking(Msg::Show(fill, covered)).is_ok() && answer.recv_timeout(limit).is_ok()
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
        let Ok(Msg::Show(fill, covered)) = rx.recv().await else { return };
        let (mut shown, painted) = cx.update(|cx| show(fill, cx));
        let watchdog = cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(PROMPT_GRACE).await;
            cx.update(|cx| hide(shown, cx));
        });
        // Every overlay drew its full colour (or is gone); one that never
        // draws stops the wait at the limit.
        let deadline = cx.spawn({
            let painted = painted.clone();
            async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(FADE_LIMIT).await;
                painted.close();
            }
        });
        while painted.recv().await.is_ok() {}
        drop(deadline);
        cx.background_executor().timer(SETTLE).await;
        let _ = covered.try_send(());
        let finished = rx.recv().await;
        drop(watchdog);
        if let Ok(Msg::Finished(true)) = finished {
            // Under way: covered again if a prompt took the screen back,
            // unless a newer action's cover replaced this one.
            if cx.update(|cx| reshow(cx.try_global::<Fade>(), shown)) {
                shown = cx.update(|cx| show(fill, cx)).0;
            }
            cx.background_executor().timer(GONE_BY).await;
        }
        cx.update(|cx| hide(shown, cx));
    })
    .detach();
    Cover { tx }
}

/// Opens the overlay on every output; returns its generation and a channel
/// that closes once every overlay drew its full colour (or closed).
fn show(fill: Rgb, cx: &mut App) -> (u64, async_channel::Receiver<()>) {
    let (painted_tx, painted) = async_channel::bounded(1);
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
        let painted = Some(painted_tx.clone());
        match cx.open_window(spec.window_options(), move |_, cx| cx.new(|_| FadeView { fill, started, leaving: None, input_cleared: false, painted })) {
            Ok(handle) => windows.push(handle),
            Err(e) => tracing::warn!("session fade: {e:#}"),
        }
    }
    let generation = cx.try_global::<Fade>().map_or(0, |f| f.generation).wrapping_add(1);
    cx.set_global(Fade { windows, generation });
    (generation, painted)
}

/// Whether the finished action of `generation` covers the screen again: only
/// when its own cover was taken down for a prompt, never over (or after) a
/// newer action's cover.
fn reshow(fade: Option<&Fade>, generation: u64) -> bool {
    fade.is_some_and(|f| f.generation == generation && f.windows.is_empty())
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
    /// Dropped once the full colour is drawn: the session goes on.
    painted: Option<async_channel::Sender<()>>,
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
            None => self.painted = None,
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

    /// The worker goes on when the UI says the cover is up, however long
    /// that takes within the limit, and never waits past it.
    #[test]
    fn the_worker_waits_for_the_ui_to_cover_the_screen() {
        let (tx, rx) = async_channel::bounded(2);
        let cover = Cover { tx };
        let ui = std::thread::spawn(move || {
            let Ok(Msg::Show(_, covered)) = rx.recv_blocking() else { panic!("no Show") };
            // A busy UI: the cover is up only after the usual fade time.
            std::thread::sleep(FADE * 2);
            covered.send(()).unwrap();
            rx
        });
        let started = Instant::now();
        assert!(cover.fade_within(Rgb::BLACK, Duration::from_secs(5)), "the UI answered");
        assert!(started.elapsed() >= FADE * 2, "the session ends only once the screen is covered");
        let rx = ui.join().unwrap();
        cover.finished(false);
        assert!(matches!(rx.try_recv(), Ok(Msg::Finished(false))));

        // A UI that never answers holds the action up to the limit only.
        let (tx, rx) = async_channel::bounded(2);
        let cover = Cover { tx };
        let started = Instant::now();
        assert!(!cover.fade_within(Rgb::BLACK, Duration::from_millis(150)));
        assert!((Duration::from_millis(150)..Duration::from_secs(2)).contains(&started.elapsed()));
        drop(rx);

        // No UI listening (or it dropped the request): no wait at all.
        let (tx, rx) = async_channel::bounded(2);
        drop(rx);
        let started = Instant::now();
        assert!(!Cover { tx }.fade_within(Rgb::BLACK, Duration::from_secs(5)));
        assert!(started.elapsed() < FADE);
    }

    /// A finished action covers the screen again only while its own cover
    /// is the latest one, never over a newer action's.
    #[test]
    fn only_the_latest_cover_comes_back() {
        assert!(reshow(Some(&Fade { windows: Vec::new(), generation: 4 }), 4), "taken down for a prompt: back");
        assert!(!reshow(Some(&Fade { windows: Vec::new(), generation: 5 }), 4), "a newer action's cover");
        assert!(!reshow(None, 4));
    }
}
