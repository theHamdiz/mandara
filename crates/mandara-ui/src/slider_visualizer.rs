//! Sliders that are their own visualizer (Themes → Components → **Sliders
//! as visualizers**, `style.slider_visualizer`): the track of a marked
//! slider is drawn from the sound that is playing, across its full width.
//! Up to the value it wears the fill's colours, past it the track's, so the
//! value reads at a glance; in silence it is the plain slider again.
//!
//! - **One rule.** A panel or card in which a marked slider shows never
//!   draws a visualizer beside it. The drawing functions of those
//!   visualizers take an [`External`], and only [`external`] hands one to a
//!   panel, so none can be drawn without asking.
//! - **Real sound.** [`output_sound`] listens to the output, so only the
//!   output's volume and the playing track's position may use it. The radio
//!   passes its own level to its own volume. Microphone, brightness, other
//!   apps and settings rows stay plain sliders.
//! - **One capture** serves every slider that shows. Nothing is captured or
//!   redrawn while no app plays, the output is muted, the session is locked
//!   or its screens are off, nor with reduced motion. A player that says it
//!   plays is taken at its word only for a few seconds ([`ON_ITS_WORD`]):
//!   one on a phone or another device never sounds here. After that it takes
//!   an app with an open stream, or sound that was just heard.
//! - **Cheap frames.** While it moves, a slider repaints its own pieces with
//!   the screen ([`Live`], `Window::paint_live`): its panel is not laid out
//!   or painted again, so a pinned sidebar costs little however long the
//!   music plays. Only the fades redraw the view.
//! - **Geometry** ([`Field::pieces`]) is an iterator over plain numbers:
//!   nothing is allocated per frame, and every piece is one rounded quad.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Context, EntityId, Global, Subscription, Task, Window};
use mandara_config::desktop::StyleConfig;
pub use mandara_config::desktop::{SliderVisualizer, SliderVisualizerStyle};
use mandara_services::spectrum::BANDS;
use smallvec::SmallVec;

use crate::plugins::panel_fx::{SpectrumTap, redraw_in};
use crate::plugins::visualizer::spline;

// ── The rule ─────────────────────────────────────────────────────────────

/// A slider that can be a visualizer.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Where the playing track is.
    Progress,
    /// The output's volume, or the radio's own.
    Volume,
}

fn marks(setting: SliderVisualizer, kind: Kind) -> bool {
    match kind {
        Kind::Progress => setting.progress(),
        Kind::Volume => setting.volume(),
    }
}

/// Sliders of `kind` are visualizers.
pub fn marked(kind: Kind) -> bool {
    marks(crate::style::slider_visualizer(), kind)
}

/// Leave to draw a visualizer that is not a slider.
#[derive(Debug, PartialEq, Eq)]
pub struct External(());

/// The three no slider can take away (`tests/external_visualizers.rs` holds
/// each to its one user).
impl External {
    /// The visualizer you placed in the bar, part of no panel.
    pub(crate) const PLACED_IN_BAR: External = External(());
    /// Sound without a player: there is no track, so no slider that could
    /// show it.
    pub(crate) const WITHOUT_SLIDERS: External = External(());
    /// Studio's preview of the visualizer's own settings.
    pub const STUDIO_PREVIEW: External = External(());
}

/// Leave for a panel or card that shows sliders of the kinds `shown` to
/// draw a visualizer beside them: `None` once any of them is a visualizer
/// itself, whether or not it is moving. The panel then gives the space back.
/// Naming none doesn't compile.
pub fn external<const N: usize>(shown: [Kind; N]) -> Option<External> {
    const { assert!(N > 0, "name the sliders the panel shows") };
    allowed(crate::style::slider_visualizer(), &shown)
}

fn allowed(setting: SliderVisualizer, shown: &[Kind]) -> Option<External> {
    (!shown.iter().any(|kind| marks(setting, *kind))).then_some(External(()))
}

// ── The sound ────────────────────────────────────────────────────────────

/// What a slider draws this frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Sound {
    /// Levels `0..=1`, bass first.
    pub levels: [f32; BANDS],
    /// How far the track has turned from the plain slider (`0`) into the
    /// visualizer (`1`).
    pub presence: f32,
    /// How it moves on until the view is drawn again.
    pub live: Option<Live>,
}

impl Sound {
    /// Made-up movement at `t` seconds, for Studio's labelled preview only:
    /// never shown as what is playing.
    pub fn sample(t: f32) -> Self {
        let wave = |i: f32, rate: f32, step: f32| 0.5 + 0.5 * (t * rate + i * step).sin();
        let levels = std::array::from_fn(|i| {
            let i = i as f32;
            let tilt = SAMPLE_TILT.0 - SAMPLE_TILT.1 * i / BANDS as f32;
            tilt * (SAMPLE_FLOOR + (1.0 - SAMPLE_FLOOR) * wave(i, SAMPLE_WAVES[0].0, SAMPLE_WAVES[0].1) * wave(i, SAMPLE_WAVES[1].0, SAMPLE_WAVES[1].1))
        });
        Self { levels, presence: 1.0, live: None }
    }

    /// [`Self::sample`] at this moment, with the settings of `style`, moving
    /// on its own while the window is active. Studio may have a Look of its
    /// own, so they need not be the ones in use around the preview.
    pub fn preview(style: &StyleConfig, view: EntityId) -> Self {
        PREVIEW.with_borrow_mut(|preview| preview.tuning = Tuning::of(style));
        Self::preview_now(Live { source: Source::Preview, view, every: style.slider_visualizer_rate.frame() })
    }

    fn preview_now(live: Live) -> Self {
        let now = Instant::now();
        let levels = PREVIEW.with_borrow_mut(|Preview { start, fade, tuning }| {
            fade.follow(Self::sample(now.saturating_duration_since(*start).as_secs_f32()).levels, *tuning, now);
            fade.last = Some(now);
            fade.shown(*tuning)
        });
        Self { levels, presence: 1.0, live: Some(live) }
    }
}

/// Studio's sample and how it is shown.
struct Preview {
    start: Instant,
    fade: Fade,
    tuning: Tuning,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::new(Preview { start: Instant::now(), fade: Fade::default(), tuning: Tuning::PLAIN });
}

/// Where a moving slider reads its next levels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Source {
    Output,
    /// The radio's own level.
    Radio,
    /// Studio's sample.
    Preview,
}

/// What moves a slider between two draws of its view.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Live {
    source: Source,
    view: EntityId,
    /// The time between two of its frames, as near as the screen allows.
    pub every: Duration,
}

impl Live {
    fn new(source: Source, view: EntityId) -> Self {
        Self { source, view, every: crate::style::slider_visualizer_frame() }
    }

    /// The radio's own sound in `view`.
    pub(crate) fn radio(view: EntityId) -> Self {
        Self::new(Source::Radio, view)
    }

    /// It moves in this window now. Studio's sample rests in the background.
    pub fn moves(self, window: &Window) -> bool {
        self.source != Source::Preview || window.is_window_active()
    }

    /// The sound at this moment; `None` once the view has to be drawn again:
    /// it went silent, or nothing may move.
    pub fn now(self, window: &Window, cx: &mut App) -> Option<Sound> {
        if !self.moves(window) || at_rest(cx) {
            return None;
        }
        let sound = match self.source {
            Source::Output => output_now(self.view, cx),
            Source::Radio => crate::plugins::radio::sound_now(self.view, cx),
            Source::Preview => Some(Sound::preview_now(self)),
        };
        sound.filter(|sound| sound.live.is_some())
    }
}

/// The made-up sample: bass louder than treble, its quietest share, and two
/// waves `(radians per second, radians per band)`.
const SAMPLE_TILT: (f32, f32) = (0.95, 0.4);
const SAMPLE_FLOOR: f32 = 0.2;
const SAMPLE_WAVES: [(f32, f32); 2] = [(3.1, 0.55), (4.7, -0.9)];

/// An app holds a stream open but it is silent: look again this often.
const QUIET_POLL: Duration = Duration::from_millis(500);
/// The track turns into the visualizer, and back, over this long.
const FADE_S: f32 = 0.24;
/// Longest step one frame may take (a stalled frame).
const MAX_STEP_S: f32 = 0.05;
/// Nothing drew the sound for this long: the next slider fades in anew.
const STALE: Duration = Duration::from_secs(1);

/// The frames a slider's view needs, besides the ones its sound paints
/// itself.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Wake {
    Never,
    /// The next one: it fades.
    Frame,
    /// A look now and then.
    Later,
}

impl Wake {
    /// Asks for them, for the view that is being drawn.
    pub fn ask(self, window: &mut Window, cx: &mut App) {
        match self {
            Wake::Never => {}
            Wake::Frame => window.request_animation_frame(),
            Wake::Later => redraw_in(QUIET_POLL, window, cx),
        }
    }
}

/// How the levels are shown (`style.slider_visualizer_sensitivity` and
/// `…_smoothing`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Tuning {
    /// Above `1` quiet parts rise further, below it they stay calm.
    pub sensitivity: f32,
    /// The share of a fall that is left after one [`SMOOTHING_STEP_S`].
    pub smoothing: f32,
}

impl Tuning {
    pub const PLAIN: Self = Self { sensitivity: 1.0, smoothing: 0.0 };

    /// The settings of `style`, held to their ranges.
    pub(crate) fn of(style: &StyleConfig) -> Self {
        // No number at all counts as the plain value.
        let within = |value: f32, range: std::ops::RangeInclusive<f32>, plain: f32| if value.is_nan() { plain } else { value.clamp(*range.start(), *range.end()) };
        Self {
            sensitivity: within(style.slider_visualizer_sensitivity, StyleConfig::SLIDER_SENSITIVITY, Self::PLAIN.sensitivity),
            smoothing: within(style.slider_visualizer_smoothing, StyleConfig::SLIDER_SMOOTHING, Self::PLAIN.smoothing),
        }
    }
}

/// Smoothing is told per 60 Hz frame, whatever the rate.
const SMOOTHING_STEP_S: f32 = 1.0 / 60.0;

/// The fade between the plain slider and the visualizer.
#[derive(Clone, Debug)]
pub struct Fade {
    levels: [f32; BANDS],
    presence: f32,
    last: Option<Instant>,
}

impl Default for Fade {
    fn default() -> Self {
        Self { levels: [0.0; BANDS], presence: 0.0, last: None }
    }
}

impl Fade {
    /// Nothing has drawn it for a while.
    fn stale(&self, now: Instant) -> bool {
        self.last.is_none_or(|last| now.saturating_duration_since(last) > STALE)
    }

    /// Moves the levels to `bands` at `now`: up at once, down as smoothly as
    /// you set it.
    fn follow(&mut self, bands: [f32; BANDS], Tuning { smoothing, .. }: Tuning, now: Instant) {
        let kept = match self.last {
            Some(last) if smoothing > 0.0 && !self.stale(now) => smoothing.powf(now.saturating_duration_since(last).as_secs_f32() / SMOOTHING_STEP_S),
            _ => 0.0,
        };
        for (level, band) in self.levels.iter_mut().zip(bands) {
            *level = band + (*level - band).max(0.0) * kept;
        }
    }

    /// The levels as drawn. The loudest stays at the top.
    fn shown(&self, Tuning { sensitivity, .. }: Tuning) -> [f32; BANDS] {
        if sensitivity == 1.0 { self.levels } else { self.levels.map(|level| level.powf(1.0 / sensitivity)) }
    }

    /// Steps to `now` with this frame's `bands` (`None`: silent, paused or
    /// muted; the last levels fade out). `None` once the slider is plain.
    /// Once it has turned into the visualizer it moves on as `live`.
    pub fn step(&mut self, bands: Option<[f32; BANDS]>, live: Live, now: Instant) -> Option<Sound> {
        let tuning = crate::style::slider_tuning();
        if self.stale(now) {
            self.presence = 0.0;
        }
        let idle = self.last.map(|last| now.saturating_duration_since(last));
        if let Some(bands) = bands {
            self.follow(bands, tuning, now);
        }
        self.last = Some(now);
        let by = idle.map_or(0.0, |idle| idle.as_secs_f32().min(MAX_STEP_S)) / FADE_S;
        self.presence = if bands.is_some() { self.presence + by } else { self.presence - by }.clamp(0.0, 1.0);
        let live = (bands.is_some() && self.presence == 1.0).then_some(live);
        (self.presence > 0.0).then(|| Sound { levels: self.shown(tuning), presence: self.presence, live })
    }

    /// What the view has to wake for: every frame of a fade, now and then
    /// while a stream is open but silent, never while nothing `plays`, nor
    /// while the sound (`heard`) moves the slider by itself.
    pub fn wake(&self, heard: bool, plays: bool) -> Wake {
        match (heard, self.presence) {
            (true, 1.0) => Wake::Never,
            (true, _) => Wake::Frame,
            (false, p) if p > 0.0 => Wake::Frame,
            (false, _) if plays => Wake::Later,
            (false, _) => Wake::Never,
        }
    }
}

/// Each view's own fade.
#[derive(Default)]
pub struct Fades(SmallVec<[(EntityId, Fade); VIEWS]>);

impl Fades {
    pub fn of(&mut self, view: EntityId, now: Instant) -> &mut Fade {
        let i = self.0.iter().position(|(v, _)| *v == view).unwrap_or_else(|| {
            self.0.retain(|(_, fade)| !fade.stale(now));
            if self.0.len() == VIEWS {
                self.0.remove(0);
            }
            self.0.push((view, Fade::default()));
            self.0.len() - 1
        });
        &mut self.0[i].1
    }
}

/// What decides whether the output is worth listening to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Output {
    /// A player has just begun, or an app has an open stream.
    plays: bool,
    muted: bool,
}

impl Output {
    fn of(cx: &App) -> Self {
        let hub = crate::hub::hub(cx);
        let hub = hub.read(cx);
        let heard = LISTENER.with(|l| l.borrow().heard);
        Self::with(&hub.audio, crate::wallpaper::music_playing(cx) && on_its_word(hub.media_since, heard, Instant::now()))
    }

    /// The sound server can list a stream that has just started as silent
    /// for seconds, so a `player` that has just begun is reason enough to
    /// listen. What is drawn still comes from the sound alone.
    fn with(audio: &mandara_services::AudioState, player: bool) -> Self {
        Self { plays: audio.playback_active || player, muted: audio.output.muted || audio.all_muted }
    }

    fn heard(self) -> bool {
        self.plays && !self.muted
    }
}

/// How long a player that says it plays is listened to before anything is
/// heard. Sound that was heard keeps it for as long again, so a sound
/// server that is slow to list a stream never cuts one short.
const ON_ITS_WORD: Duration = Duration::from_secs(5);

/// Whether a player that began `since`, with sound last `heard` then, is
/// still worth listening to when no app has an open stream.
fn on_its_word(since: Option<Instant>, heard: Option<Instant>, now: Instant) -> bool {
    since.max(heard).is_some_and(|last| now.saturating_duration_since(last) < ON_ITS_WORD)
}

/// Views kept apart before the oldest makes room (every panel and card with
/// a marked slider, on two screens).
const VIEWS: usize = 8;

/// The one capture, and each view's own fade: a paused track's slider rests
/// while the volume beside it still moves.
#[derive(Default)]
struct Listener {
    tap: Rc<RefCell<SpectrumTap>>,
    fades: Fades,
    /// When sound was last heard.
    heard: Option<Instant>,
    /// Views drawn plain while the session was held ([`rests`]).
    resting: SmallVec<[EntityId; VIEWS]>,
}

thread_local! {
    static LISTENER: RefCell<Listener> = RefCell::default();
}

/// No slider moves now: the session is locked, its screens are off, or
/// motion is reduced.
fn at_rest(cx: &App) -> bool {
    crate::backdrop::session_held(cx) || mandara_core::spring::motion_profile().reduce
}

/// [`at_rest`], for the view that is being drawn. The view that draws asks for no frame then, so the
/// end of a lock or of dark screens wakes it: a live stream brings nothing
/// else that would.
pub fn rests(window: &Window, cx: &mut App) -> bool {
    if !crate::backdrop::session_held(cx) {
        return mandara_core::spring::motion_profile().reduce;
    }
    let view = window.current_view();
    LISTENER.with(|l| {
        let resting = &mut l.borrow_mut().resting;
        if !resting.contains(&view) {
            resting.push(view);
        }
    });
    if !cx.has_global::<RestWatch>() {
        let idle = crate::powerctl::idle::manager(cx).map(|idle| cx.observe(&idle, |_, cx| wake(cx)));
        let locks = crate::lock::subscribe();
        let locks = cx.spawn(async move |cx| {
            while locks.recv().await.is_ok() {
                cx.update(wake);
            }
        });
        cx.set_global(RestWatch { _idle: idle, _locks: locks });
    }
    true
}

/// Follows the lock and the screens from the first slider that rested, so
/// the shell waits for nothing before one is a visualizer.
struct RestWatch {
    _idle: Option<Subscription>,
    _locks: Task<()>,
}

impl Global for RestWatch {}

/// Redraws the views that rested, once nothing holds the session any more.
fn wake(cx: &mut App) {
    if crate::backdrop::session_held(cx) {
        return;
    }
    for view in LISTENER.with(|l| std::mem::take(&mut l.borrow_mut().resting)) {
        cx.notify(view);
    }
}

/// The output is muted, on its own or with *Mute all*.
pub fn output_muted(cx: &App) -> bool {
    Output::of(cx).muted
}

/// Wakes a view that follows nothing else of the sound server when its
/// marked slider of `kind` can be heard again, or no more: while the output
/// is muted it asks for no frames, and a live stream brings none.
pub fn follow_output<T: 'static>(kind: Kind, cx: &mut Context<T>) -> Option<Subscription> {
    let hub = crate::hub::try_hub(cx)?;
    let heard = |hub: &gpui::Entity<crate::hub::Hub>, cx: &App| {
        let audio = &hub.read(cx).audio;
        (audio.playback_active, Output::with(audio, false).muted)
    };
    let mut was = heard(&hub, cx);
    Some(cx.observe(&hub, move |_, hub, cx| {
        let before = std::mem::replace(&mut was, heard(&hub, cx));
        if before != was && marked(kind) {
            cx.notify();
        }
    }))
}

/// The output's sound for the slider of `kind` in this view, and the redraw
/// it needs. `own` is whether the sound is this slider's to show (its track
/// is playing). `None` draws the plain slider: the kind isn't marked, the
/// view isn't `visible`, nothing is heard, or motion is reduced. Capture
/// stops at once when nothing can be heard, and shortly after the last
/// slider stops asking.
pub fn output_sound(kind: Kind, visible: bool, own: bool, window: &mut Window, cx: &mut App) -> Option<Sound> {
    if !visible || !marked(kind) {
        return None;
    }
    let tap = LISTENER.with(|l| l.borrow().tap.clone());
    // Nobody watches, or nothing may move: plain at once, no fade.
    if rests(window, cx) {
        SpectrumTap::bands(&tap, false, cx);
        LISTENER.with(|l| l.borrow_mut().fades = Fades::default());
        return None;
    }
    let heard = Output::of(cx).heard();
    // A slider with nothing of its own to show never stops the capture the
    // others share.
    let bands = if own || !heard { SpectrumTap::bands(&tap, heard, cx) } else { None };
    let (sound, wake) = listen(bands, own && heard, window.current_view());
    wake.ask(window, cx);
    sound
}

/// Steps the slider of `view` to this moment with what is heard.
fn listen(bands: Option<[f32; BANDS]>, plays: bool, view: EntityId) -> (Option<Sound>, Wake) {
    let now = Instant::now();
    LISTENER.with(|l| {
        let mut l = l.borrow_mut();
        if bands.is_some() {
            l.heard = Some(now);
        }
        let fade = l.fades.of(view, now);
        (fade.step(bands, Live::new(Source::Output, view), now), fade.wake(bands.is_some(), plays))
    })
}

/// The output's sound for a slider of `view` that moves between two draws.
fn output_now(view: EntityId, cx: &mut App) -> Option<Sound> {
    if !Output::of(cx).heard() {
        return None;
    }
    let tap = LISTENER.with(|l| l.borrow().tap.clone());
    let bands = SpectrumTap::bands(&tap, true, cx)?;
    listen(Some(bands), true, view).0
}

// ── Geometry ─────────────────────────────────────────────────────────────

/// Bars: the width each asks for with its gap, how few a short slider
/// draws, the gap's share, the curve from level to height, and the height
/// of a quiet bar on the thick slider.
const BAR_PITCH_PX: f32 = 10.0;
const BARS_MIN: usize = 10;
const BAR_GAP_SHARE: f32 = 0.4;
const BAR_GAMMA: f32 = 0.85;
/// Wave: the most columns drawn, and its curve. Each is one device pixel
/// wide ([`Field::column`]), so the outline has no steps to see.
const COLUMNS_MAX: usize = 1024;
const WAVE_GAMMA: f32 = 0.8;
/// Pieces narrower than this are left out.
const HAIR_PX: f32 = 0.75;
/// A bar the handle's clearing cuts below this share of its width is left
/// out: beside the handle it would read as a second one.
const SLIVER_SHARE: f32 = 0.6;
/// The gap the Segmented design keeps between two steps.
const STEP_GAP_PX: f32 = 4.0;

/// Where a slider's sound is drawn: logical px from its reading start and
/// top.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Field {
    /// The slider's whole width.
    pub width: f32,
    /// The first piece starts here (past a thick slider's icon).
    pub start: f32,
    /// The pieces' middle.
    pub centre: f32,
    /// The plain track's height, with fully rounded ends.
    pub track_h: f32,
    /// A silent and a full piece's height.
    pub heights: (f32, f32),
    /// The fill ends here.
    pub fill_end: f32,
    /// Kept clear on each side of the fill's end, for a handle.
    pub clear: f32,
    /// The Segmented design's steps (`0`: one track).
    pub steps: usize,
    /// A wave's column: one device pixel of the window it is drawn in.
    pub column: f32,
    /// The Wavy design's wave under the pieces: amplitude and phase.
    pub ride: Option<(f32, f32)>,
}

/// One rounded quad of a [`Field`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Bit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    /// How much of it lies in the fill, `0..=1`: a piece under the fill's
    /// end blends both colours, so the value moves smoothly.
    pub filled: f32,
    /// Where its middle sits along the fill's colours, `0..=1`.
    pub at: f32,
}

/// The height of a shape `h` tall with fully rounded ends, `d` from its end.
fn round_h(h: f32, d: f32) -> f32 {
    let r = h / 2.0;
    let d = d.clamp(0.0, r);
    2.0 * (r * r - (r - d) * (r - d)).max(0.0).sqrt()
}

impl Bit {
    /// Its left edge in a slider `width` wide, mirrored right to left.
    pub fn left(&self, width: f32, rtl: bool) -> f32 {
        if rtl { width - self.x - self.w } else { self.x }
    }
}

impl Field {
    /// How many pieces the field is cut into.
    pub fn count(&self, style: SliderVisualizerStyle) -> usize {
        let room = (self.width - self.start).max(0.0);
        let (piece, most) = match style {
            SliderVisualizerStyle::Bars => (BAR_PITCH_PX, BANDS),
            SliderVisualizerStyle::Wave => (self.column, COLUMNS_MAX),
        };
        if self.steps == 0 {
            return ((room / piece).round() as usize).clamp(BARS_MIN, most);
        }
        // Whole steps of equal pieces.
        self.steps * ((room / piece / self.steps as f32).round() as usize).clamp(1, (most / self.steps).max(1))
    }

    /// The plain track's height at `x`, following its round ends.
    fn plain_h(&self, x: f32) -> f32 {
        round_h(self.track_h, x.min(self.width - x))
    }

    /// The pieces that draw `sound`, from the reading start to the end.
    /// As its presence falls they close their gaps and settle into the
    /// plain track's outline.
    pub fn pieces(self, style: SliderVisualizerStyle, sound: Sound) -> impl Iterator<Item = Bit> {
        let n = self.count(style);
        let room = (self.width - self.start).max(0.0);
        let p = sound.presence.clamp(0.0, 1.0);
        let bars = style == SliderVisualizerStyle::Bars;
        let per_step = n.checked_div(self.steps).unwrap_or(0).max(1);
        // Gaps lie between pieces only, so the outer edges line up with the
        // plain track's.
        let gap = if bars { room / n as f32 * BAR_GAP_SHARE * p } else { 0.0 };
        let pitch = (room + gap) / n as f32;
        let least = if bars { HAIR_PX.max((pitch - gap) * SLIVER_SHARE * p) } else { HAIR_PX.min(self.column / 2.0) };
        let (gamma, last) = (if bars { BAR_GAMMA } else { WAVE_GAMMA }, (BANDS - 1) as f32);
        // The clearing opens with the presence too: the plain track keeps
        // its own.
        let (lo, hi) = (self.fill_end - self.clear, self.fill_end + self.clear);
        (0..n).flat_map(move |i| {
            let (mut a, mut b) = (self.start + pitch * i as f32, self.start + pitch * (i + 1) as f32 - gap);
            if self.steps > 0 {
                let edge = ((STEP_GAP_PX - gap) / 2.0).max(0.0);
                if i > 0 && i % per_step == 0 {
                    a += edge;
                }
                if i + 1 < n && (i + 1) % per_step == 0 {
                    b -= edge;
                }
            }
            let mid = (a + b) / 2.0;
            let level = spline(&sound.levels, i as f32 / (n - 1).max(1) as f32 * last).powf(gamma);
            let live = self.heights.0 + (self.heights.1 - self.heights.0) * level;
            // A wave ends round, as the track does.
            let live = if bars { live } else { round_h(live, (mid - self.start).min(self.width - mid)) };
            let plain = self.plain_h(mid);
            let h = plain + (live - plain) * p;
            let ride = self.ride.map_or(0.0, |(amp, phase)| amp * p * (std::f32::consts::TAU / crate::slider::WAVE_LENGTH_PX * (mid - self.start) - phase).sin());
            let make = move |x0: f32, x1: f32| {
                let w = x1 - x0;
                (w >= least).then(|| Bit {
                    x: x0,
                    y: self.centre + ride - h / 2.0,
                    w,
                    h,
                    r: if bars { w.min(h) / 2.0 * p } else { 0.0 },
                    filled: ((self.fill_end - x0) / w).clamp(0.0, 1.0),
                    at: ((x0 + x1) / 2.0 / self.fill_end.max(1.0)).clamp(0.0, 1.0),
                })
            };
            if self.clear > 0.0 {
                [make(a, b.min(lo)), make(a.max(hi), b)]
            } else {
                [make(a, b), None]
            }
        })
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slider::{SliderDesign, progress_field, sound_cap, sound_field};
    use gpui::AppContext as _;

    const EPS: f32 = 1e-3;
    const WIDTHS: [f32; 4] = [120.0, 260.0, 352.0, 640.0];
    const VALUES: [f32; 5] = [0.0, 0.05, 0.5, 0.97, 1.0];

    fn loud() -> Sound {
        Sound { levels: [1.0; BANDS], presence: 1.0, live: None }
    }

    fn live() -> Live {
        Live { source: Source::Output, view: EntityId::from(1), every: FRAME }
    }

    const FRAME: Duration = Duration::from_millis(16);

    struct Resting;

    impl gpui::Render for Resting {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            rests(window, cx);
            gpui::div()
        }
    }

    thread_local! {
        /// The resting view's window, and how often the view was woken.
        static CARD: RefCell<Option<gpui::AnyWindowHandle>> = const { RefCell::new(None) };
        static WOKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn draw(cx: &mut App) {
        let window = CARD.with(|c| c.borrow().expect("a window"));
        window
            .update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .expect("a frame");
        WOKEN.set(0);
    }

    /// A slider that rested asks for no frame, so the end of the rest wakes
    /// its view, once, whichever of the lock and the screens ends it.
    #[test]
    fn the_end_of_the_rest_wakes_the_view() {
        use crate::{lock, powerctl::idle};
        crate::test_app::run(&[
            |cx| {
                idle::pretend_screens_off(true, cx);
                let view = cx.new(|_| Resting);
                cx.observe(&view, |_, _| WOKEN.set(WOKEN.get() + 1)).detach();
                let window = cx.open_window(Default::default(), move |_, _| view).expect("a window");
                CARD.set(Some(window.into()));
                draw(cx);
            },
            |cx| {
                assert_eq!(WOKEN.get(), 0, "nothing while it rests");
                idle::pretend_screens_off(true, cx);
            },
            |cx| {
                assert_eq!(WOKEN.get(), 0, "still dark");
                idle::pretend_screens_off(false, cx);
            },
            |cx| {
                assert_eq!(WOKEN.get(), 1, "the screens are on");
                idle::pretend_screens_off(false, cx);
            },
            |cx| {
                assert_eq!(WOKEN.get(), 1, "awake: nothing more");
                draw(cx);
                assert!(LISTENER.with(|l| l.borrow().resting.is_empty()));
                lock::testing::pretend(true);
                draw(cx);
            },
            |_| {
                assert_eq!(WOKEN.get(), 0, "nothing while it is locked");
                lock::testing::pretend(false);
            },
            |_| assert_eq!(WOKEN.get(), 1, "unlocked"),
        ]);
    }

    /// Off changes nothing; a marked kind takes the visualizer away from
    /// every surface that shows it, and only from those.
    #[test]
    fn one_rule_decides_for_every_combination() {
        use Kind::{Progress, Volume};
        use SliderVisualizer as V;
        let surfaces: [&[Kind]; 4] = [&[], &[Progress], &[Volume], &[Progress, Volume]];
        for (setting, expected) in [
            (V::Off, [true, true, true, true]),
            (V::Progress, [true, false, true, false]),
            (V::Volume, [true, true, false, false]),
            (V::Both, [true, false, false, false]),
        ] {
            for (shown, allow) in surfaces.into_iter().zip(expected) {
                assert_eq!(allowed(setting, shown).is_some(), allow, "{setting:?} with {shown:?}");
            }
            assert_eq!((marks(setting, Progress), marks(setting, Volume)), (setting.progress(), setting.volume()));
        }
    }

    #[test]
    fn a_player_that_just_started_is_listened_to_at_once() {
        let late = mandara_services::AudioState { available: true, ..Default::default() };
        assert!(Output::with(&late, true).heard(), "the sound server hasn't listed its stream yet");
        assert!(!Output::with(&late, false).heard(), "nothing plays");
        let muted = mandara_services::AudioState { all_muted: true, ..late };
        assert!(!Output::with(&muted, true).heard());
    }

    /// A phone, a cast or a muted app says it plays and never sounds here:
    /// it is listened to for a few seconds, not for as long as it plays.
    #[test]
    fn a_player_nobody_hears_is_not_listened_to_for_long() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert!(on_its_word(Some(t0), None, at(0)) && on_its_word(Some(t0), None, at(4)));
        assert!(!on_its_word(Some(t0), None, at(5)), "silent since it began");
        assert!(!on_its_word(None, None, at(0)), "nothing began");
        assert!(on_its_word(Some(t0), Some(at(20)), at(24)), "it sounded a moment ago");
        assert!(!on_its_word(Some(t0), Some(at(20)), at(25)), "and has been silent since");
        assert!(on_its_word(Some(at(60)), Some(at(20)), at(62)), "the next track is given its own time");
        // An app's open stream is enough for any length of time.
        let streams = mandara_services::AudioState { available: true, playback_active: true, ..Default::default() };
        assert!(Output::with(&streams, false).heard());
    }

    /// The fade ends, and with it every frame: nothing is asked for while
    /// nothing plays, and only a slow look while an open stream is silent.
    /// Between the fades the sound moves the slider, not its view.
    #[test]
    fn a_slider_wakes_its_view_only_to_fade() {
        let t0 = Instant::now();
        let mut fade = Fade::default();
        assert_eq!(fade.step(None, live(), t0), None, "silent from the start");
        assert_eq!(fade.wake(false, false), Wake::Never);
        assert_eq!(fade.wake(false, true), Wake::Later);
        let mut now = t0;
        for _ in 0..40 {
            now += FRAME;
            let sound = fade.step(Some([0.5; BANDS]), live(), now).unwrap();
            let done = sound.presence == 1.0;
            assert_eq!(sound.live, done.then_some(live()));
            assert_eq!(fade.wake(true, true), if done { Wake::Never } else { Wake::Frame });
        }
        assert_eq!(fade.wake(true, true), Wake::Never, "it has turned into the visualizer");
        // Paused: the last levels fade out within a bounded run of frames.
        let mut frames = 0;
        while let Some(sound) = fade.step(None, live(), now) {
            assert_eq!((sound.levels, sound.live), ([0.5; BANDS], None), "no made-up levels");
            assert_eq!(fade.wake(false, false), Wake::Frame);
            now += FRAME;
            frames += 1;
            assert!(frames < 30, "the fade ends");
        }
        assert_eq!(fade.wake(false, false), Wake::Never, "then nothing is redrawn");
    }

    /// Smoothing holds a fall back by the same amount at any rate, never a
    /// rise; sensitivity lifts what is quiet and leaves the top alone.
    #[test]
    fn your_tuning_shapes_the_levels() {
        let _tuned = crate::style::tuned(Tuning { sensitivity: 2.0, smoothing: 0.8 });
        let t0 = Instant::now();
        let fall = |every: Duration| {
            let mut fade = Fade::default();
            fade.step(Some([1.0; BANDS]), live(), t0);
            let mut t = Duration::ZERO;
            while t < Duration::from_millis(96) {
                t += every;
                fade.step(Some([0.0; BANDS]), live(), t0 + t);
            }
            let left = fade.levels[0];
            fade.step(Some([1.0; BANDS]), live(), t0 + t + every);
            assert_eq!(fade.levels[0], 1.0, "up at once");
            left
        };
        let (slow, fast) = (fall(Duration::from_millis(32)), fall(Duration::from_millis(8)));
        assert!(slow > 0.2 && (slow - fast).abs() < EPS, "{slow} and {fast}");
        let fade = Fade { levels: std::array::from_fn(|i| [0.0, 0.25, 1.0][i % 3]), ..Default::default() };
        assert_eq!(fade.shown(Tuning { sensitivity: 2.0, smoothing: 0.0 })[..3], [0.0, 0.5, 1.0]);
    }

    /// Studio's preview shows the settings on its page, also while Studio
    /// wears a Look of its own, and keeps them as it moves on.
    #[test]
    fn the_preview_follows_the_settings_it_is_given() {
        use mandara_config::desktop::SliderVisualizerRate;
        let style = StyleConfig { slider_visualizer_rate: SliderVisualizerRate::Thirty, slider_visualizer_sensitivity: 9.0, slider_visualizer_smoothing: 0.4, ..Default::default() };
        let live = Sound::preview(&style, EntityId::from(7u64)).live.unwrap();
        assert_eq!(live.every, SliderVisualizerRate::Thirty.frame());
        assert_eq!(Sound::preview_now(live).live, Some(live));
        let tuning = PREVIEW.with_borrow(|preview| preview.tuning);
        assert_eq!(tuning, Tuning { sensitivity: *StyleConfig::SLIDER_SENSITIVITY.end(), smoothing: 0.4 });
        assert_ne!((live.every, tuning), (crate::style::slider_visualizer_frame(), crate::style::slider_tuning()));
    }

    #[test]
    fn a_slider_nobody_drew_for_a_while_fades_in_anew() {
        let t0 = Instant::now();
        let mut fade = Fade { presence: 1.0, last: Some(t0), ..Default::default() };
        let sound = fade.step(Some([1.0; BANDS]), live(), t0 + STALE * 2);
        assert!(sound.unwrap().presence <= MAX_STEP_S / FADE_S + EPS);
    }

    #[test]
    fn the_output_is_heard_only_while_it_plays_unmuted() {
        for plays in [false, true] {
            for muted in [false, true] {
                assert_eq!(Output { plays, muted }.heard(), plays && !muted);
            }
        }
    }

    /// Every view keeps its own fade, and the list stays bounded.
    #[test]
    fn fades_are_per_view_and_bounded() {
        let now = Instant::now();
        let mut fades = Fades::default();
        fades.of(EntityId::from(1), now).step(None, live(), now);
        fades.of(EntityId::from(1), now).presence = 0.5;
        assert_eq!(fades.of(EntityId::from(2), now).presence, 0.0);
        fades.of(EntityId::from(2), now).step(None, live(), now);
        assert_eq!(fades.of(EntityId::from(1), now).presence, 0.5);
        for view in 0..40 {
            fades.of(EntityId::from(view), now).step(None, live(), now);
        }
        assert!(fades.0.len() <= VIEWS && !fades.0.spilled());
        fades.of(EntityId::from(99), now + STALE * 2);
        assert_eq!(fades.0.len(), 1, "views that closed are dropped");
    }

    fn fields(width: f32, v: f32, presence: f32) -> impl Iterator<Item = (String, Field)> {
        let thick = SliderDesign::ALL.into_iter().flat_map(move |design| [true, false].map(|handle| (format!("{design:?} handle {handle}"), sound_field(width, v, design, handle && design.uses_handle(), 0.7, presence))));
        let thin = [true, false].into_iter().flat_map(move |compact| [Some(v), None].map(|v| (format!("progress {v:?} compact {compact}"), progress_field(width, v, compact, true, presence))));
        thick.chain(thin)
    }

    /// In both styles, at every value, width and stage of the fade: pieces
    /// run in order without overlapping, stay on the slider, keep clear of
    /// the handle, and are filled exactly up to the value. Mirrored, they
    /// are the same picture from the other side.
    #[test]
    fn pieces_tile_the_track_and_split_at_the_value() {
        for (width, v, presence, style) in WIDTHS.into_iter().flat_map(|w| VALUES.map(|v| (w, v))).flat_map(|(w, v)| [0.01, 0.5, 1.0].map(|p| (w, v, p))).flat_map(|(w, v, p)| SliderVisualizerStyle::ALL.map(|s| (w, v, p, s))) {
            for (name, field) in fields(width, v, presence) {
                let ctx = format!("{name}, {style:?}, {width} px, value {v}, presence {presence}");
                let slot = 2.0 * field.centre;
                // Pieces the clearing, and the gaps between steps, may leave
                // out.
                let dropped = (2.0 * field.clear / (width - field.start) * field.count(style) as f32).ceil() as usize + 4 + 4 * field.steps;
                let mut end = field.start;
                let mut filled = 1.0;
                let mut count = 0;
                for bit in field.pieces(style, Sound { presence, ..loud() }) {
                    count += 1;
                    assert!(bit.x >= end - EPS && bit.x + bit.w <= width + EPS, "{ctx}: {bit:?} after {end}");
                    assert!(bit.y >= -EPS && bit.y + bit.h <= slot + EPS && bit.h > 0.0, "{ctx}: {bit:?} in {slot} px");
                    assert!(bit.r <= bit.w / 2.0 + EPS && bit.r <= bit.h / 2.0 + EPS, "{ctx}: {bit:?}");
                    if field.clear > 0.0 {
                        assert!(bit.x + bit.w <= field.fill_end - field.clear + EPS || bit.x >= field.fill_end + field.clear - EPS, "{ctx}: {bit:?} on the handle");
                    }
                    let covered = ((field.fill_end - bit.x) / bit.w).clamp(0.0, 1.0);
                    assert!((bit.filled - covered).abs() < EPS && bit.filled <= filled, "{ctx}: {bit:?}");
                    assert!((0.0..=1.0).contains(&bit.at), "{ctx}: {bit:?}");
                    assert_eq!(bit.left(width, false), bit.x);
                    assert!((bit.left(width, true) + bit.w - (width - bit.x)).abs() < EPS, "{ctx}: mirrored");
                    (end, filled) = (bit.x + bit.w, bit.filled);
                }
                let n = field.count(style);
                assert!(n <= if style == SliderVisualizerStyle::Bars { BANDS } else { COLUMNS_MAX }, "{ctx}: {n}");
                assert!(count <= n + 1 && count + dropped >= n, "{ctx}: {count} of {n} (one may split at the handle)");
            }
        }
    }

    /// The fade starts and ends on the plain track: its height, its round
    /// ends, no gaps between pieces.
    #[test]
    fn the_fade_meets_the_plain_track() {
        let field = sound_field(352.0, 0.4, SliderDesign::Pill, false, 0.0, 0.0);
        let bits: Vec<Bit> = field.pieces(SliderVisualizerStyle::Bars, Sound { presence: 0.0, ..loud() }).collect();
        assert!(bits.windows(2).all(|p| (p[0].x + p[0].w - p[1].x).abs() < EPS), "gapless");
        assert!(bits.iter().all(|b| b.r == 0.0));
        assert!(bits.iter().filter(|b| b.x + b.w < 330.0).all(|b| (b.h - field.track_h).abs() < EPS));
        assert!(bits.last().unwrap().h < field.track_h, "the round end");
        let cap = sound_cap(&field, 0.0);
        assert!((cap.x + cap.w - field.start).abs() < EPS && cap.end_r == 0.0, "the cap joins the first piece");
    }

    /// Quiet sound draws a calm dotted track, loud sound the full height,
    /// and the Wavy design leaves room for its wave.
    #[test]
    fn heights_follow_the_levels() {
        let field = sound_field(352.0, 0.4, SliderDesign::Classic, true, 0.0, 1.0);
        let quiet = Sound { levels: [0.0; BANDS], ..loud() };
        assert!(field.pieces(SliderVisualizerStyle::Bars, quiet).all(|b| (b.h - field.heights.0).abs() < EPS));
        assert!(field.pieces(SliderVisualizerStyle::Bars, loud()).all(|b| (b.h - field.track_h).abs() < EPS));
        let wavy = sound_field(352.0, 0.4, SliderDesign::Wavy, true, 0.0, 1.0);
        assert!(wavy.heights.1 < field.heights.1 && wavy.ride.is_some());
        // Bass is at the reading start.
        let mut levels = [0.0; BANDS];
        levels[..4].fill(1.0);
        let bits: Vec<Bit> = field.pieces(SliderVisualizerStyle::Bars, Sound { levels, ..loud() }).collect();
        assert!(bits[0].h > bits[bits.len() - 1].h);
    }

    #[test]
    fn segments_keep_their_ten_steps() {
        for width in WIDTHS {
            let field = sound_field(width, 1.0, SliderDesign::Segmented, false, 0.0, 1.0);
            let n = field.count(SliderVisualizerStyle::Bars);
            assert!(n.is_multiple_of(crate::slider::SEGMENTS), "{width} px: {n} bars");
            assert!(field.count(SliderVisualizerStyle::Wave).is_multiple_of(crate::slider::SEGMENTS), "{width} px: whole steps");
        }
    }

    #[test]
    fn the_preview_sample_moves_and_stays_in_range() {
        for i in 0..200 {
            assert!(Sound::sample(i as f32 * 0.1).levels.iter().all(|l| (0.0..=1.0).contains(l)));
        }
        assert_ne!(Sound::sample(0.0), Sound::sample(0.5));
    }
}
