//! The now-playing desktop card: album art (decoded at its display size),
//! title / artist, a wavy ("squiggle") progress line, previous / play /
//! next, and optionally a few synced lyric lines with the current line
//! glowing (the media panel's karaoke pane).
//!
//! Cost: it redraws once a second while playing (the progress; on short
//! tracks for each pixel it moves), only on media changes while paused, and runs frames only while its fade or the
//! lyrics scroll animate. The art is decoded once per track at the card's
//! pixel size and released with the surface.

use crate::hub::Domains;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, FontWeight, IntoElement, ParentElement, Pixels, Render, SharedString, Styled, Window, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use mandara_config::desktop_cards::{self as dc, NowPlayingOptions};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_services::{MediaState, PlaybackStatus};
use mandara_theme::MandaraPalette;

use super::SHADOW_PAD_PX;
use crate::fonts::tabular_nums;
use crate::plugins::media::lyrics_view::{self, LyricsPane};
use crate::plugins::media::{ArtTheme, CoverSlot, Transport, art, transport};

/// Card geometry (logical px at scale 1).
const PAD_PX: f32 = 14.0;
const GAP_PX: f32 = 14.0;
const ART_PX: f32 = 92.0;
const TITLE_PX: f32 = 15.0;
const ARTIST_PX: f32 = 12.5;
const TITLE_ROW_PX: f32 = 21.0;
const ARTIST_ROW_PX: f32 = 18.0;
const SQUIGGLE_ROW_PX: f32 = 17.0;
const CONTROLS_ROW_PX: f32 = 36.0;
const PLAY_PX: f32 = 32.0;
const TIME_PX: f32 = 11.0;
const LYRICS_GAP_PX: f32 = 10.0;
/// Squiggle: amplitude, wavelength, stroke, dot step, knob and track.
const WAVE_AMP_PX: f32 = 2.6;
const WAVE_LEN_PX: f32 = 18.0;
const STROKE_PX: f32 = 3.0;
const DOT_STEP_PX: f32 = 1.25;
/// Never a smaller step (a zero scale must not stall the loop).
const MIN_DOT_STEP_PX: f32 = 0.5;
const KNOB_PX: f32 = 9.0;
const TRACK_ALPHA: f32 = 0.22;
/// Art corner radius, before the global roundness.
const ART_RADIUS_PX: f32 = 12.0;
const ART_GLOW: (f32, f32) = (22.0, 2.0);
/// Card fill alpha over the wallpaper and its sheen.
const SHEEN: (f32, f32) = (0.02, -0.01);
const RIM_LIGHT_ALPHA: f32 = 0.14;
const RIM_SHADOW_ALPHA: f32 = 0.28;
/// How often the progress redraws while playing, at the slowest and at the
/// fastest.
const PROGRESS_TICK: Duration = Duration::from_secs(1);
const PROGRESS_TICK_MIN: Duration = Duration::from_millis(50);
/// Fade in / out.
const FADE: SpringConfig = SpringConfig::new(170.0, 26.0, 1.0);
const FADE_GONE: f32 = 0.02;
/// The fade-out's length before the surface goes.
const FADE_OUT: Duration = Duration::from_millis(360);
const ONE_SECOND: f32 = 1.0;

/// Card size `(w, h)` for `opts` at scale `k` (without the shadow pad).
pub fn card_size(opts: &NowPlayingOptions, k: f32) -> (f32, f32) {
    let body = ART_PX.max(TITLE_ROW_PX + ARTIST_ROW_PX + SQUIGGLE_ROW_PX + CONTROLS_ROW_PX);
    let rows = opts.lyric_lines();
    let lyrics = if rows > 0 { LYRICS_GAP_PX + lyrics_view::pane_height(rows) } else { 0.0 };
    (opts.width() * k, (PAD_PX * 2.0 + body + lyrics) * k)
}

/// The wait until the progress shows something new: the next whole second, or
/// before it the next pixel of a line `line` pixels long. Most songs take a
/// second or more for a pixel; on a short one the line would visibly jump.
fn progress_tick(state: &MediaState, now: Instant, line: f32) -> Duration {
    let second = Duration::from_secs_f32((ONE_SECOND - state.position_now(now).as_secs_f32().fract()).max(0.0)).min(PROGRESS_TICK);
    // How fast a line of that length moves depends on the playback speed too.
    let speed = line.max(1.0) * (state.rate as f32).max(f32::EPSILON);
    let pixel = state.length.filter(|length| !length.is_zero()).map_or(PROGRESS_TICK, |length| Duration::try_from_secs_f32(length.as_secs_f32() / speed).unwrap_or(PROGRESS_TICK));
    second.min(pixel).max(PROGRESS_TICK_MIN)
}

/// What is playing, copied once for each change of it: the progress redraws
/// far more often.
struct Shown {
    revision: u64,
    state: MediaState,
    title: SharedString,
    artist: SharedString,
}

impl Shown {
    fn latest(last: Option<Self>, cx: &App) -> Self {
        let hub = crate::hub::hub(cx).read(cx);
        let revision = hub.revision(Domains::MEDIA);
        match last.filter(|shown| shown.revision == revision) {
            Some(mut shown) => {
                // A position that moves as expected comes without a change.
                if let Some(media) = &hub.media {
                    (shown.state.position, shown.state.position_at) = (media.position, media.position_at);
                }
                shown
            }
            None => {
                let state = hub.media.clone().unwrap_or_default();
                Self { revision, title: state.title.clone().into(), artist: state.artist.clone().into(), state }
            }
        }
    }
}

pub struct NowPlayingView {
    widget: String,
    media: Option<Shown>,
    cover: Rc<RefCell<CoverSlot>>,
    lyrics: Rc<RefCell<LyricsPane>>,
    fade: SpringValue<f32>,
    clock: FrameClock,
    leaving: bool,
    /// The card rect last given to the compositor as input region.
    input: Option<(f32, f32)>,
    /// The last options seen (kept while fading out after the card was
    /// removed from the config).
    last: (NowPlayingOptions, f32),
}

impl NowPlayingView {
    pub fn new(widget: String, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = crate::hub::hub(cx);
        let mut seen = hub.read(cx).revision(Domains::MEDIA);
        cx.observe(&hub, move |_, hub, cx| {
            let now = hub.read(cx).revision(Domains::MEDIA);
            if now != std::mem::replace(&mut seen, now) {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&crate::state::config(cx), |_, _, cx| cx.notify()).detach();
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        let mut fade = SpringValue::new(0.0, FADE);
        fade.set_target(1.0);
        Self { widget, media: None, cover: Rc::new(RefCell::new(CoverSlot::default())), lyrics: LyricsPane::new(), fade, clock: FrameClock::new(), leaving: false, input: None, last: (NowPlayingOptions::default(), 1.0) }
    }

    /// How much of the card shows, 0 to 1.
    pub(crate) fn shown(&self) -> f32 {
        self.fade.value().clamp(0.0, 1.0)
    }

    /// Fades out, then closes the surface (from a task, never inside a
    /// render: removing a window mid-draw while another closes in the same
    /// cycle spun GPUI's effect loop).
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        self.fade.set_target(0.0);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(FADE_OUT).await;
            let _ = this.update_in(cx, |this, window, _| {
                this.cover.borrow_mut().release(window);
                window.remove_window();
            });
        })
        .detach();
    }

    fn options(&mut self, cx: &App) -> (NowPlayingOptions, f32) {
        let cfg = crate::state::config(cx).read(cx).get();
        if let Some(w) = cfg.desktop.widgets.get(&self.widget) {
            self.last = (dc::as_card(w).map(dc::options).unwrap_or_default(), w.place.scale());
        }
        self.last.clone()
    }
}

/// The squiggle: played part waves (accent gradient), the rest is a faint
/// straight track; a knob marks the head. Painted as overlapping round dots
/// (SDF quads), never a tessellated path.
fn squiggle(progress: f32, wavy: bool, k: f32, rtl: bool, m: ArtTheme, palette: &MandaraPalette) -> impl IntoElement {
    let track = palette.on_surface.with_alpha(TRACK_ALPHA).hsla();
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let (x0, w, mid) = (f32::from(b.origin.x), f32::from(b.size.width), f32::from(b.origin.y) + f32::from(b.size.height) / 2.0);
            let stroke = STROKE_PX * k;
            let head = w * progress.clamp(0.0, 1.0);
            let at = |d: f32| if rtl { x0 + w - d } else { x0 + d };
            // The rest: one straight quad.
            let (rest_from, rest_to) = (at(head), at(w));
            let (l, r) = (rest_from.min(rest_to), rest_from.max(rest_to));
            if r - l > 1.0 {
                window.paint_quad(fill(Bounds { origin: point(px(l), px(mid - stroke / 2.0)), size: size(px(r - l), px(stroke)) }, track).corner_radii(px(stroke / 2.0)));
            }
            // Played: dots along a sine, coloured along the gradient.
            let step = (DOT_STEP_PX * k).max(MIN_DOT_STEP_PX);
            let mut d = 0.0;
            while d <= head {
                let y = if wavy { mid + (d / (WAVE_LEN_PX * k) * std::f32::consts::TAU).sin() * WAVE_AMP_PX * k } else { mid };
                let c = m.a.mix(m.b, if w > 0.0 { d / w } else { 0.0 }).hsla();
                window.paint_quad(fill(Bounds { origin: point(px(at(d) - stroke / 2.0), px(y - stroke / 2.0)), size: size(px(stroke), px(stroke)) }, c).corner_radii(px(stroke / 2.0)));
                d += step;
            }
            let knob = KNOB_PX * k;
            let ky = if wavy { mid + (head / (WAVE_LEN_PX * k) * std::f32::consts::TAU).sin() * WAVE_AMP_PX * k } else { mid };
            window.paint_quad(fill(Bounds { origin: point(px(at(head) - knob / 2.0), px(ky - knob / 2.0)), size: size(px(knob), px(knob)) }, m.b.hsla()).corner_radii(px(knob / 2.0)));
        },
    )
    .w_full()
    .h(px(SQUIGGLE_ROW_PX * k))
}

fn time(d: Duration) -> SharedString {
    crate::kit::format_duration(d.as_secs()).into()
}

/// The card's glass: opaque tonal fill with a faint sheen, the specular rim
/// and a soft elevation (inside the shadow pad).
pub(crate) fn glass(palette: &MandaraPalette, radius: f32, opacity: f32) -> gpui::Div {
    // (The pane is its surface's: [`super::Root`].)
    if crate::glass::lies_on_glass(palette) {
        return div().rounded(px(radius));
    }
    if crate::m3::on() {
        return div().rounded(px(radius)).bg(palette.surface_container.with_alpha(opacity).hsla());
    }
    let base = crate::shell::frame_color(palette);
    let rim = mandara_core::glass_rim(palette.specular_rim_light.with_alpha(RIM_LIGHT_ALPHA), palette.specular_rim_shadow.with_alpha(RIM_SHADOW_ALPHA));
    let shadows: Vec<_> = super::elevation(palette).into_iter().chain(rim).collect();
    div()
        .rounded(px(radius))
        .bg(mandara_core::oklab_gradient(crate::plugins::panel_fx::ANGLE_DOWN_DEG, base.lighten(SHEEN.0).with_alpha(opacity), base.lighten(SHEEN.1).with_alpha(opacity)))
        .shadow(shadows)
}

/// Sets the surface's input region to the card (the shadow pad and the
/// rounded corners' outside click through).
pub(crate) fn card_input(input: &mut Option<(f32, f32)>, w: f32, h: f32, window: &mut Window) {
    if *input != Some((w, h)) {
        *input = Some((w, h));
        window.set_input_region(Some(&[Bounds { origin: point(px(SHADOW_PAD_PX), px(SHADOW_PAD_PX)), size: size(px(w), px(h)) }]));
    }
}

impl Render for NowPlayingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        let (opts, k) = self.options(cx);
        let (w, h) = card_size(&opts, k);
        card_input(&mut self.input, w, h, window);
        let dt = self.clock.tick(Instant::now());
        let mut animating = self.fade.step(dt) && !(self.leaving && self.fade.value() <= FADE_GONE);
        let shown = Shown::latest(self.media.take(), cx);
        let state = &shown.state;
        let playing = state.status == PlaybackStatus::Playing;
        let m = ArtTheme::of(state, &palette);
        let rtl = crate::bidi::rtl();
        let fonts = crate::fonts::fonts(cx);
        let s = |v: f32| v * k;
        let radius = crate::style::card_radius() * k;
        let art_side = s(ART_PX);
        let cover = CoverSlot::get(&self.cover, state.art_path.as_deref(), art_side, window, cx);
        let now = Instant::now();
        let progress = state.progress(now);
        let rows = opts.lyric_lines();
        let lyrics = (rows > 0).then(|| {
            self.lyrics.borrow_mut().set_rows(rows);
            LyricsPane::sync(&self.lyrics, state, true, window, cx);
            let (el, moves_in) = self.lyrics.borrow_mut().element(state, (m.a, m.b), &palette, &fonts.ui, &fonts.arabic, w - s(PAD_PX) * 2.0, window.scale_factor());
            match moves_in {
                Some(Duration::ZERO) => animating = true,
                Some(wait) => crate::plugins::panel_fx::redraw_in(wait, window, cx),
                None => {}
            }
            el
        });
        let live = state.is_live();
        if playing && !live {
            // (A live stream has no progress, so nothing ticks.)
            crate::plugins::panel_fx::redraw_in(progress_tick(state, now, w - s(PAD_PX * 2.0 + ART_PX + GAP_PX)), window, cx);
        }
        if animating {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        let length = state.length.unwrap_or_default();
        let info = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .child(div().h(px(s(TITLE_ROW_PX))).text_size(px(s(TITLE_PX))).font_weight(FontWeight::SEMIBOLD).truncate().child(shown.title.clone()))
            .child(div().h(px(s(ARTIST_ROW_PX))).text_size(px(s(ARTIST_PX))).text_color(m.a.hsla()).truncate().child(shown.artist.clone()))
            // A live stream has no progress: the row keeps its height.
            .child(if live { div().w_full().h(px(s(SQUIGGLE_ROW_PX))).into_any_element() } else { squiggle(progress, opts.squiggle, k, rtl, m, &palette).into_any_element() })
            .child(
                div()
                    .h(px(s(CONTROLS_ROW_PX)))
                    .flex()
                    .when(rtl, |el| el.flex_row_reverse())
                    .items_center()
                    .justify_between()
                    .text_size(px(s(TIME_PX)))
                    .font_features(tabular_nums())
                    .text_color(palette.on_surface_variant.hsla())
                    .map(|el| if live {
                        // "Live" in place of the times; the transport stays centred.
                        el.child(div().flex_1().flex().when(rtl, |el| el.justify_end()).child(crate::plugins::media::live_label(s(TIME_PX), &palette)))
                            .child(transport(Transport::Card, state, &m, &palette, s(PLAY_PX)))
                            .child(div().flex_1())
                    } else {
                        el.child(time(state.position_now(now)))
                            .child(transport(Transport::Card, state, &m, &palette, s(PLAY_PX)))
                            .child(time(length))
                    }),
            );
        let body = div()
            .flex()
            .when(rtl, |el| el.flex_row_reverse())
            .gap(px(s(GAP_PX)))
            .items_center()
            .child(div().rounded(px(s(ART_RADIUS_PX))).shadow(vec![crate::plugins::panel_fx::glow(m.glow, s(ART_GLOW.0), 0.0, s(ART_GLOW.1))]).child(art(cover, art_side, crate::style::radius(ART_RADIUS_PX) * k, &m)))
            .child(info);
        self.media = Some(shown);
        div()
            .size_full()
            .p(px(SHADOW_PAD_PX))
            .opacity(self.shown())
            .font_family(fonts.ui.clone())
            .text_color(palette.on_surface.hsla())
            .child(
                glass(&palette, radius, 1.0)
                    .w(px(w))
                    .h(px(h))
                    .p(px(s(PAD_PX)))
                    .flex()
                    .flex_col()
                    .gap(px(s(LYRICS_GAP_PX)))
                    .child(body)
                    .children(lyrics),
            )
            .into_any_element()
    }
}

/// The accent colours of the card for `state` (tests).
#[cfg(test)]
fn accents(state: &MediaState, palette: &MandaraPalette) -> (mandara_theme::Color, mandara_theme::Color) {
    let m = ArtTheme::of(state, palette);
    (m.a, m.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_grows_with_lyrics_and_scale() {
        let mut o = NowPlayingOptions { lyric_lines: 0, ..Default::default() };
        let (w0, h0) = card_size(&o, 1.0);
        assert_eq!(w0, o.width());
        o.lyric_lines = 3;
        let (_, h3) = card_size(&o, 1.0);
        assert!(h3 > h0 + lyrics_view::pane_height(3) - 0.5);
        let (w2, h2) = card_size(&o, 2.0);
        assert!((w2 - w0 * 2.0).abs() < 0.01 && (h2 - h3 * 2.0).abs() < 0.01);
    }

    #[test]
    fn the_progress_ticks_by_the_second_or_by_the_pixel() {
        let now = Instant::now();
        let at = |position, length: Option<u64>| {
            let mut state = MediaState::default();
            state.position = Duration::from_millis(position);
            state.length = length.map(Duration::from_secs);
            (state.position_at, state.status) = (now, PlaybackStatus::Playing);
            state
        };
        let ms = |state: &MediaState| (progress_tick(state, now, 200.0).as_secs_f32() * 1000.0).round() as u32;
        // Four minutes: a pixel takes longer than a second.
        assert_eq!(ms(&at(3_250, Some(240))), 750);
        // Twenty seconds: a pixel every tenth, and the time's own second.
        assert_eq!(ms(&at(3_250, Some(20))), 100);
        assert_eq!(ms(&at(3_950, Some(20))), 50);
        assert_eq!(ms(&at(3_990, Some(20))), 50, "two redraws never follow each other at once");
        // Twice the speed, twice the pixels.
        let mut fast = at(3_250, Some(40));
        fast.rate = 2.0;
        assert_eq!(ms(&fast), 100);
        fast.rate = 0.0;
        assert_eq!(ms(&fast), 750);
        // Never a stream of frames, whatever a player reports.
        assert_eq!(ms(&at(0, Some(1))), 50);
        assert_eq!(ms(&at(250, None)), 750);
    }

    #[test]
    fn accents_follow_the_palette_without_art() {
        let p = mandara_theme::engine::default_palette(true);
        let (a, b) = accents(&MediaState::default(), &p);
        assert!(a.alpha() > 0.9 && b.alpha() > 0.9);
    }
}
