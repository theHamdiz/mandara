//! Painted desktop widgets on the GPUI wallpaper path.
//!
//! The software wallpaper canvas (`crate::backdrop`) owns widgets by default.
//! When that canvas is off or unavailable (`MANDARA_WALLPAPER_RENDERER=gpui`,
//! or a fallback after it fails), [`crate::wallpaper::WallpaperView`] is the
//! desktop — and must still show Studio → Desktop → Widgets items. Cards stay
//! on their own surfaces either way; this module paints the wallpaper-plane
//! kinds with the same software painters Studio's preview uses.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, IntoElement, ObjectFit, RenderImage, Styled as _, StyledImage as _, Window, img, px};
use mandara_config::ShellConfig;
use mandara_config::desktop_widgets::{Depth, WidgetKind};
use mandara_theme::Color;

use crate::backdrop::paint::FontNames;
use crate::backdrop::widgets::{self, PreviewLayer, content_key, sysmon};
use crate::lock::paint::TextPainter;

/// Seconds per minute: clocks refresh with the minute.
const SECS_PER_MINUTE: i64 = 60;
/// Milliseconds in one second (running Pomodoro / seconds-clock wake).
const MS_PER_SECOND: i64 = 1000;
/// Milliseconds in one minute (clock / date wake remainder).
const MS_PER_MINUTE: i64 = SECS_PER_MINUTE * MS_PER_SECOND;
/// How often a system-monitor sample is taken on this path when the widget
/// does not ask for a shorter interval.
const MONITOR_SAMPLE: Duration = Duration::from_secs(2);
/// Floor under a monitor widget's own `interval_s`: sampling faster than this
/// on the GPUI path would burn CPU without a readable change on screen.
const MONITOR_SAMPLE_FLOOR: Duration = Duration::from_millis(250);
/// Soft upper bound on how long we wait between frame wakes when something
/// animated is on the GPUI wallpaper (visualizer / pet / bubbles).
const ANIM_FRAME: Duration = Duration::from_millis(33);

/// One widget's picture on the GPUI wallpaper.
struct Layer {
    key: u64,
    image: Arc<RenderImage>,
    geom: PreviewLayer,
}

/// Cached wallpaper-plane widgets for one GPUI wallpaper output.
#[derive(Default)]
pub(super) struct Host {
    layers: HashMap<String, Layer>,
    painter: Option<TextPainter>,
    sampler: Option<sysmon::Sampler>,
    sampled_at: Option<Instant>,
    sample_every: Duration,
}

impl Host {
    /// Drops every cached picture (caller must also `drop_image` them).
    pub(super) fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        self.layers.drain().map(|(_, layer)| layer.image).collect()
    }

    /// Positions every painted widget on this output. Behind-subject widgets
    /// come first (under the depth cut-out), then front ones. Also returns
    /// when to wake again (minute boundary, monitor sample, animation).
    pub(super) fn elements(
        &mut self,
        cfg: &ShellConfig,
        monitor: Option<&str>,
        logical: (f32, f32),
        scale: f32,
        primary: Color,
        bands: &[f32],
        window: &mut Window,
        cx: &mut App,
    ) -> (Vec<AnyElement>, Vec<AnyElement>, Option<Duration>) {
        let editing = crate::desktop_edit::active(cx);
        if cfg.desktop.widgets.hidden && !editing {
            return self.clear(window);
        }
        let outputs: Vec<String> = monitor.map(|m| vec![m.to_string()]).unwrap_or_default();
        let scene = crate::backdrop::widget_scene(cfg, &outputs, cx);
        if scene.items.is_empty() {
            return self.clear(window);
        }
        let names: Vec<&str> = outputs.iter().map(String::as_str).collect();
        let physical = ((logical.0 * scale).round().max(1.0) as u32, (logical.1 * scale).round().max(1.0) as u32);
        let frame = (physical.0 as f32, physical.1 as f32);
        let fonts = FontNames::from(&crate::fonts::fonts(cx));
        let lang = mandara_i18n::language();
        let now = chrono::Local::now();
        let minute = now.timestamp().div_euclid(SECS_PER_MINUTE);
        let second = now.timestamp();
        let anim_frame = now.timestamp_millis().div_euclid(ANIM_FRAME.as_millis() as i64);
        let output_names: Vec<Vec<&str>> = vec![names.clone()];
        match widgets::sampler_wanted(&scene, &output_names) {
            Some((wants, every)) => {
                self.sample_every = every.max(MONITOR_SAMPLE_FLOOR);
                let due = self.sampled_at.is_none_or(|t| t.elapsed() >= self.sample_every);
                if due {
                    let sampler = self.sampler.get_or_insert_with(sysmon::Sampler::new);
                    sampler.sample(wants, Instant::now());
                    self.sampled_at = Some(Instant::now());
                }
            }
            None => {
                self.sampler = None;
                self.sampled_at = None;
                self.sample_every = MONITOR_SAMPLE;
            }
        }
        let sample_gen = self.sampler.as_ref().map(|s| s.generation);
        let spectrum = bands_key(bands);
        let on_output: Vec<_> = scene.items.iter().filter(|w| w.place.shows_on(&names)).cloned().collect();
        let mut retired = Vec::new();
        self.layers.retain(|id, layer| {
            let keep = on_output.iter().any(|w| w.id == *id);
            if !keep {
                retired.push(layer.image.clone());
            }
            keep
        });
        let text = self.painter.get_or_insert_with(TextPainter::new);
        text.set_fallbacks(&fonts.arabic, &fonts.fallbacks);
        for w in &on_output {
            let tick = layer_tick(w, &scene, minute, second, anim_frame, sample_gen, spectrum);
            let k = cache_key((
                (content_key(w), widgets::data_key(w, &scene), tick),
                (primary.to_rgba8(), scene.surface.to_rgba8(), scene.on_surface.to_rgba8(), &fonts, lang, physical),
                (scene.h24, scene.rtl, scene.week_start, scene.units.is_imperial(), &scene.weather, &scene.hijri),
            ));
            if self.layers.get(&w.id).is_some_and(|layer| layer.key == k) {
                continue;
            }
            match widgets::live_layer(w, physical, &fonts, primary, &scene, self.sampler.as_ref(), text, bands) {
                Some((rgba, geom)) => {
                    let image = widgets::render_image(rgba);
                    if let Some(old) = self.layers.insert(w.id.clone(), Layer { key: k, image, geom }) {
                        retired.push(old.image);
                    }
                }
                None => {
                    if let Some(old) = self.layers.remove(&w.id) {
                        retired.push(old.image);
                    }
                }
            }
        }
        text.release_glyphs();
        for image in retired {
            let _ = window.drop_image(image);
        }
        let mut behind = Vec::new();
        let mut front = Vec::new();
        for w in &on_output {
            let Some(layer) = self.layers.get(&w.id) else { continue };
            let (x, y) = layer.geom.at(&w.place, frame);
            let r = &layer.geom.rect;
            let el = img(layer.image.clone())
                .absolute()
                .left(px(x / scale))
                .top(px(y / scale))
                .w(px(r.w as f32 / scale))
                .h(px(r.h as f32 / scale))
                .object_fit(ObjectFit::Fill)
                .into_any_element();
            if w.place.depth == Depth::Behind {
                behind.push(el);
            } else {
                front.push(el);
            }
        }
        let wake = wake_after(&scene, self.sampled_at.is_some(), self.sampled_at, self.sample_every);
        (behind, front, wake)
    }

    fn clear(&mut self, window: &mut Window) -> (Vec<AnyElement>, Vec<AnyElement>, Option<Duration>) {
        for image in self.take_retired() {
            let _ = window.drop_image(image);
        }
        self.sampler = None;
        self.sampled_at = None;
        (Vec::new(), Vec::new(), None)
    }
}

fn cache_key(parts: impl std::hash::Hash) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    Hash::hash(&parts, &mut h);
    h.finish()
}

/// Spectrum frames keep the same length while music plays; hash the levels
/// so a visualizer repaints when the bars move.
fn bands_key(bands: &[f32]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bands.len().hash(&mut h);
    for b in bands {
        b.to_bits().hash(&mut h);
    }
    h.finish()
}

/// When this widget's painted pixels must change on the GPUI path (one
/// image holds both the software canvas's static and live planes).
fn layer_tick(w: &mandara_config::desktop_widgets::DesktopWidget, scene: &widgets::WidgetScene, minute: i64, second: i64, anim_frame: i64, sample_gen: Option<u64>, spectrum: u64) -> u64 {
    match &w.kind {
        WidgetKind::Monitor(_) => cache_key(sample_gen),
        WidgetKind::Visualizer(_) => cache_key(spectrum),
        WidgetKind::Pomodoro(_) if scene.data.pomodoro.as_ref().is_some_and(|p| p.running) => cache_key(second),
        WidgetKind::Clock(c) if widgets::ticks_seconds(c) => cache_key(second),
        WidgetKind::Pet(_) | WidgetKind::Bubbles(_) => cache_key(anim_frame),
        WidgetKind::Media(m)
            if m.layout == mandara_config::desktop_widgets::MediaLayout::Vinyl
                && m.spin
                && scene.data.media.as_ref().is_some_and(|info| info.playing) =>
        {
            cache_key(anim_frame)
        }
        _ => cache_key(minute),
    }
}

fn wake_after(scene: &widgets::WidgetScene, monitor: bool, sampled_at: Option<Instant>, every: Duration) -> Option<Duration> {
    let mut soon = None;
    let push = |slot: &mut Option<Duration>, d: Duration| {
        *slot = Some(slot.map_or(d, |cur| cur.min(d)));
    };
    let desktop_seen = !scene.visible.is_empty();
    if desktop_seen && monitor {
        let wait = sampled_at.map_or(Duration::ZERO, |t| every.saturating_sub(t.elapsed()));
        push(&mut soon, wait);
    }
    let now = chrono::Local::now();
    let until_ms = |period: i64| {
        let into = now.timestamp_millis().rem_euclid(period);
        u64::try_from(period - into).unwrap_or(1).max(1)
    };
    // Tick wakes match the software canvas: nothing while this output is hidden.
    if desktop_seen
        && scene.items.iter().any(|w| {
            matches!(
                w.kind,
                WidgetKind::Clock(_)
                    | WidgetKind::WorldClock(_)
                    | WidgetKind::Countdown(_)
                    | WidgetKind::Progress(_)
                    | WidgetKind::Date(_)
                    | WidgetKind::Sky(_)
                    | WidgetKind::Glance(_)
            )
        })
    {
        push(&mut soon, Duration::from_millis(until_ms(MS_PER_MINUTE)));
    }
    if desktop_seen
        && scene.items.iter().any(|w| match &w.kind {
            WidgetKind::Clock(c) => widgets::ticks_seconds(c),
            WidgetKind::Pomodoro(_) => scene.data.pomodoro.as_ref().is_some_and(|p| p.running),
            _ => false,
        })
    {
        push(&mut soon, Duration::from_millis(until_ms(MS_PER_SECOND)));
    }
    // Animation and spectrum only while this output's desktop is visible.
    if desktop_seen
        && ((scene.any_visualizer() && scene.active_audio()) || scene.items.iter().any(|w| matches!(w.kind, WidgetKind::Pet(_) | WidgetKind::Bubbles(_))))
    {
        push(&mut soon, ANIM_FRAME);
    }
    soon
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::desktop_widgets::{ClockFace, ClockWidget, DesktopWidget, MonitorRow, MonitorWidget, Placement};

    #[test]
    fn live_layer_paints_a_day_block_clock_without_a_software_canvas() {
        let fonts = FontNames::default();
        let mut text = TextPainter::new();
        let widget = DesktopWidget {
            id: "clock-1".into(),
            kind: WidgetKind::Clock(ClockWidget::with_face(ClockFace::DayBlock)),
            place: Placement { anchor: mandara_config::desktop_widgets::Anchor::TopRight, x: -0.06, y: 0.1, ..Default::default() },
            ..Default::default()
        };
        let scene = widgets::WidgetScene::preview(vec![widget.clone()]);
        let (rgba, geom) = widgets::live_layer(&widget, (1280, 720), &fonts, Color::oklch(0.6, 0.12, 220.0), &scene, None, &mut text, &[]).expect("day-block paints");
        assert!(rgba.width() > 10 && rgba.height() > 10, "{}×{}", rgba.width(), rgba.height());
        assert!(!geom.rect.is_empty());
        let (x, y) = geom.at(&widget.place, (1280.0, 720.0));
        assert!(x > 0.0 && y >= 0.0, "{x},{y}");
    }

    #[test]
    fn live_layer_paints_a_system_monitor_with_a_sampler() {
        let fonts = FontNames::default();
        let mut text = TextPainter::new();
        let widget = DesktopWidget {
            id: "monitor-1".into(),
            kind: WidgetKind::Monitor(MonitorWidget::default()),
            place: Placement { anchor: mandara_config::desktop_widgets::Anchor::TopLeft, x: 0.04, y: 0.08, ..Default::default() },
            ..Default::default()
        };
        let scene = widgets::WidgetScene { items: vec![widget.clone()], visible: vec!["DP-1".into()], ..Default::default() };
        let mut sampler = sysmon::Sampler::preview();
        let mut wants = sysmon::Wants::default();
        wants.add(&MonitorWidget::default().rows);
        // An empty row list still samples CPU/memory defaults.
        if MonitorWidget::default().rows.is_empty() {
            wants.add(&[MonitorRow::Cpu, MonitorRow::Memory]);
        }
        sampler.sample(wants, Instant::now());
        let (rgba, _) = widgets::live_layer(&widget, (1280, 720), &fonts, Color::oklch(0.6, 0.12, 220.0), &scene, Some(&sampler), &mut text, &[]).expect("monitor paints");
        assert!(rgba.width() > 10 && rgba.height() > 10);
    }

    #[test]
    fn wake_after_asks_for_a_monitor_sample_and_a_minute_tick() {
        let scene = widgets::WidgetScene {
            items: vec![
                DesktopWidget { kind: WidgetKind::Clock(Default::default()), ..Default::default() },
                DesktopWidget { kind: WidgetKind::Monitor(Default::default()), ..Default::default() },
            ],
            visible: vec!["DP-1".into()],
            ..Default::default()
        };
        let wake = wake_after(&scene, true, Some(Instant::now()), MONITOR_SAMPLE).expect("wake");
        assert!(wake <= MONITOR_SAMPLE);
    }

    #[test]
    fn wake_after_asks_for_a_second_tick_while_pomodoro_runs() {
        let scene = widgets::WidgetScene {
            items: vec![DesktopWidget { kind: WidgetKind::Pomodoro(Default::default()), ..Default::default() }],
            data: widgets::WidgetData {
                pomodoro: Some(widgets::PomodoroState {
                    running: true,
                    ends_ms: Some(chrono::Local::now().timestamp_millis() + 60_000),
                    ..widgets::PomodoroState::idle()
                }),
                ..Default::default()
            },
            visible: vec!["DP-1".into()],
            ..Default::default()
        };
        let wake = wake_after(&scene, false, None, MONITOR_SAMPLE).expect("wake");
        assert!(wake <= Duration::from_millis(MS_PER_SECOND as u64), "{wake:?}");
    }

    #[test]
    fn wake_after_stays_quiet_while_the_desktop_is_hidden() {
        let scene = widgets::WidgetScene {
            items: vec![
                DesktopWidget { kind: WidgetKind::Clock(Default::default()), ..Default::default() },
                DesktopWidget { kind: WidgetKind::Pomodoro(Default::default()), ..Default::default() },
            ],
            data: widgets::WidgetData {
                pomodoro: Some(widgets::PomodoroState {
                    running: true,
                    ends_ms: Some(chrono::Local::now().timestamp_millis() + 60_000),
                    ..widgets::PomodoroState::idle()
                }),
                ..Default::default()
            },
            visible: Vec::new(),
            ..Default::default()
        };
        assert!(wake_after(&scene, true, Some(Instant::now()), MONITOR_SAMPLE).is_none());
    }

    #[test]
    fn bands_key_changes_when_levels_move() {
        assert_ne!(bands_key(&[0.1, 0.2]), bands_key(&[0.3, 0.2]));
        assert_eq!(bands_key(&[0.1, 0.2]), bands_key(&[0.1, 0.2]));
    }
}
