//! The snipping tool: a full-screen overlay showing a frozen frame of the
//! output (captured natively via wlr-screencopy) where you drag a region,
//! pick a window, or take the whole screen, then copy, save or copy the
//! text in it (OCR). Each action shows its progress and a ✓ on its button.
//!
//! Esc (or right-click) closes the tool by default; `[plugins.settings.screenshot]`
//! `escape = "toolbar"` or the pause button leaves snipping without closing the tool:
//! the frozen frame goes away and a compact toolbar stays, so a panel can be
//! opened first and captured with "Capture now" or "Capture in N s"
//! (`session` runs the stages, `flow` holds their rules, `dock` draws the
//! compact surfaces).

pub(crate) mod by_compositor;
mod dock;
mod flow;
mod grab;
mod ink;
mod picks;
mod session;

pub(crate) use session::{Job, begin};

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, ClickEvent, Context, CursorStyle, DispatchPhase, FocusHandle, FontWeight, HitboxBehavior, ImageSource, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels, Render, RenderImage, StatefulInteractiveElement, Styled, StyledImage as _, TouchDragEvent,
    TouchPhase, Window, canvas, div, img, point, prelude::FluentBuilder as _, px,
};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_services::screencopy::Capture;
use mandara_config::workflow::{ScreenshotEscape, ScreenshotSettings, ToolbarPosition};
use mandara_services::screenshot::{Annotation, AnnotationKind, Hide, deliver_with, describe};

use mandara_i18n::{t, tf, tk, tr};

use self::flow::Input;
use self::ink::{Mark, Tool};
use crate::bidi::Bidi as _;
use crate::dismiss::KeepInside as _;
use crate::fonts::{fonts, tabular_nums};
use crate::icons::icon;
use crate::kit::{metrics, text, tokens};

/// The selection overlay fades out before recording starts, so it is not captured.
const RECORD_START_DELAY: std::time::Duration = std::time::Duration::from_millis(400);
/// The ✓ stays this long before the overlay fades out (part of the confirmation animation).
const DONE_HOLD: std::time::Duration = std::time::Duration::from_millis(650);
/// Repaint period of the download percentage.
const PROGRESS_TICK: std::time::Duration = std::time::Duration::from_millis(200);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SnipMode {
    Region,
    Window,
    Screen,
}

/// The modes whose toolbar didn't fit in one row, each with the room it was
/// measured in (in toolbar units): another mode's buttons, or more room, are
/// measured again.
#[derive(Default)]
struct Stacked([Option<f32>; 3]);

impl Stacked {
    fn at(&self, mode: SnipMode, room: f32) -> bool {
        self.0[mode as usize].is_some_and(|tried| room <= tried)
    }

    fn add(&mut self, mode: SnipMode, room: f32) {
        self.0[mode as usize] = Some(room);
    }
}

/// Highest scrim over the frozen screen.
const DIM_MAX: f32 = 0.8;
/// Selection outline width bounds, logical px.
const BORDER_RANGE: (f32, f32) = (1.0, 6.0);
/// Corner radius of the selection outline (before the radius scale).
const SELECTION_RADIUS_PX: f32 = 6.0;
/// Region-mode handle diameter (the grip reaches further: `grab`).
const HANDLE_PX: f32 = 10.0;
/// Edges shorter than this show no middle handle (it would crowd the corners).
const EDGE_HANDLE_MIN_PX: f32 = HANDLE_PX * 4.0;
/// Size badge: height, side padding, gap to the selection, and how much
/// room above the selection it needs before it moves below.
const BADGE_H_PX: f32 = 24.0;
const BADGE_PAD_X_PX: f32 = tokens::SM + metrics::NUDGE;
const BADGE_GAP_PX: f32 = tokens::SM;
const BADGE_ROOM_PX: f32 = BADGE_H_PX + tokens::MD;

/// Capture toolbar geometry at `toolbar_scale` 1 (Studio → Screenshot →
/// Toolbar size scales all of it; corners also follow the radius scale).
mod bar {
    use crate::kit::{metrics, tokens};
    /// Toolbar height, side padding, corner radius and gap between groups.
    pub const H: f32 = 50.0;
    pub const PAD: f32 = tokens::SM;
    /// Its height in two rows, on a screen too narrow for one.
    pub const STACKED_H: f32 = BUTTON * 2.0 + PAD * 3.0;
    pub const RADIUS: f32 = 18.0;
    pub const GAP: f32 = tokens::XS;
    /// Distance from the screen edge.
    pub const MARGIN: f32 = tokens::XXL;
    /// Buttons: height (and icon-button size), corner radius, icon size.
    pub const BUTTON: f32 = 34.0;
    pub const BUTTON_RADIUS: f32 = tokens::MD;
    pub const ICON: f32 = tokens::LG;
    /// Side padding of mode, action and record buttons; icon–label gaps.
    pub const MODE_PAD: f32 = tokens::MD;
    pub const ACTION_PAD: f32 = tokens::MD + metrics::NUDGE;
    pub const GO_PAD: f32 = tokens::LG;
    pub const MODE_GAP: f32 = 6.0;
    pub const ACTION_GAP: f32 = 7.0;
    pub const GO_GAP: f32 = tokens::SM;
    /// Group separators: hairline length and side margin.
    pub const SEPARATOR_H: f32 = 22.0;
    pub const SEPARATOR_MX: f32 = 6.0;
    /// Gap inside the annotation-tools and action groups.
    pub const TOOLS_GAP: f32 = metrics::NUDGE;
    pub const GROUP_GAP: f32 = 6.0;
    /// The strip with a tool's colours and sizes: its height and radius, the
    /// size and radius of a choice, a swatch's and the size dots' diameters.
    pub const STRIP_H: f32 = 42.0;
    pub const STRIP_RADIUS: f32 = tokens::LG;
    pub const CHOICE: f32 = 28.0;
    pub const CHOICE_RADIUS: f32 = 9.0;
    pub const INK: f32 = 18.0;
    pub const DOTS: [f32; 3] = [5.0, 9.0, 14.0];
    /// Spacer before the record / close buttons.
    pub const TAIL: f32 = 6.0;
    /// Recording dot diameter.
    pub const REC_DOT: f32 = 9.0;
    /// Drop shadow offset / blur.
    pub const SHADOW_Y: f32 = tokens::XS;
    pub const SHADOW_BLUR: f32 = 14.0;
    /// Hint strip: height, side padding, gap to the toolbar, widest.
    pub const HINT_H: f32 = 26.0;
    pub const HINT_PAD: f32 = tokens::MD;
    pub const HINT_GAP: f32 = 8.0;
    pub const HINT_W: f32 = 720.0;
}

/// The last captured region (output, rect), for "remember region".
static LAST_REGION: std::sync::Mutex<Option<(String, Rect)>> = std::sync::Mutex::new(None);

/// What a snip opens with selected.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Preselect {
    None,
    /// The focused window (editing after a window capture).
    FocusedWindow,
    /// The whole output (editing after a screen capture).
    Full,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn from_points(a: (f32, f32), b: (f32, f32)) -> Self {
        Rect { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs() }
    }

    fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
}

/// What to do with the chosen area.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Action {
    /// Enter / click: copy and/or save per the plugin settings.
    Capture,
    Copy,
    Save,
    /// Recognize the text in the area (OCR) and copy it.
    Text,
}

impl Action {
    fn labels(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Action::Capture => (t("Capture"), t("Capturing…"), t("Done")),
            Action::Copy => (t("Copy"), t("Copying…"), t("Copied")),
            Action::Save => (t("Save"), t("Saving…"), t("Saved")),
            Action::Text => (t("Copy text"), t("Reading…"), t("Text copied")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Working,
    Done,
    Failed(String),
}

/// The frozen screen with and without the pointer.
#[derive(Clone)]
struct Pointer {
    /// The frozen picture has the pointer.
    drawn: bool,
    /// What differs in the other picture (`None`: nothing, the pointer was
    /// on another screen).
    other: Option<crate::capture_pixels::Patch>,
}

impl Pointer {
    /// The patch that makes the frozen picture have the pointer or not.
    fn patch(&self, shown: bool) -> Option<&crate::capture_pixels::Patch> {
        self.other.as_ref().filter(|_| shown != self.drawn)
    }
}

pub struct SnipView {
    capture: Arc<Capture>,
    frozen: Arc<RenderImage>,
    /// The toolbar's pointer button (`None`: no second picture to change to).
    with_pointer: Option<Pointer>,
    /// Window rects in this output's logical coordinates.
    windows: Vec<(String, Rect)>,
    picks: picks::Picks,
    mode: SnipMode,
    /// The region drag in progress: a new selection, a handle or a move.
    drag: Option<grab::Drag>,
    /// The drag or shape in progress follows a finger (GPUI's touch drag),
    /// not the mouse button.
    touch: bool,
    selection: Option<Rect>,
    /// The focused window this overlay opened on (`screenshot window` with
    /// editing after). Only that untouched selection carries over into
    /// Window mode as a pick; a remembered or drawn region never does.
    preselected: Option<Rect>,
    pointer: (f32, f32),
    pens: ink::Pens,
    /// What is drawn, in overlay (logical) coordinates; what was undone, the
    /// last one first; and the mark being drawn.
    marks: Rc<Vec<Rc<Mark>>>,
    undone: Vec<Rc<Mark>>,
    draft: Option<Rc<Mark>>,
    /// The averaged screen for hidden areas, one per size used, and the cell
    /// of the one being made.
    covers: Rc<Vec<ink::Cover>>,
    covering: Option<u32>,
    /// Record a video of the chosen area instead of taking a screenshot.
    record: bool,
    save: bool,
    copy: bool,
    /// The screenshot plugin's settings at opening.
    shot: ScreenshotSettings,
    /// The running / finished action, for button feedback.
    busy: Option<(Action, Phase)>,
    /// Model download progress (per mille) while OCR models are fetched.
    fetching: Arc<std::sync::atomic::AtomicU32>,
    /// The modes whose toolbar is too wide for one row, and takes two.
    stacked: Stacked,
    focus: FocusHandle,
    fade: SpringValue<f32>,
    clock: FrameClock,
    closing: bool,
}

/// Tells the user how a capture went (saved path / copied, or the error).
pub fn report(result: Result<String, String>, cx: &mut App) {
    let (summary, body) = match &result {
        Ok(text) => (t("Screenshot taken").to_string(), text.clone()),
        Err(err) => (t("Screenshot failed").to_string(), err.clone()),
    };
    match &result {
        Ok(t) => tracing::info!("{t}"),
        Err(e) => tracing::error!("screenshot: {e}"),
    }
    let shot = ScreenshotSettings::from_plugins(&crate::state::config(cx).read(cx).get().plugins);
    if result.is_ok() && shot.sound {
        crate::alerts::play_sound(mandara_services::sounds::SoundEvent::Screenshot, cx);
    }
    // Successes notify only when asked to; failures always do.
    if result.is_ok() && !shot.notify {
        return;
    }
    crate::plugins::notifications::send(cx, mandara_services::NotificationCommand::Post { app: t("Screenshot").into(), icon: "camera".into(), summary, body });
}

impl SnipView {
    fn new(capture: Capture, frozen: Arc<RenderImage>, with_pointer: Option<Pointer>, mode: SnipMode, record: bool, preselect: Preselect, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (ox, oy) = (capture.logical.0 as f32, capture.logical.1 as f32);
        let hub = crate::hub::hub(cx).read(cx);
        let canvas = hub.compositor.as_ref().is_some_and(|c| c.kind() == mandara_compositor::CompositorKind::DriftWM);
        let mut windows: Vec<(String, Rect)> = hub
            .clients
            .iter()
            .filter(|c| pickable(c, hub, canvas))
            .filter_map(|c| {
                let (x, y, w, h) = c.geometry?;
                Some((c.app_id.clone(), Rect { x: x as f32 - ox, y: y as f32 - oy, w: w as f32, h: h as f32 }))
            })
            .collect();
        // Focused window first so overlapping picks favour it.
        if let Some(f) = hub.focused.as_ref().and_then(|f| f.geometry) {
            let r = Rect { x: f.0 as f32 - ox, y: f.1 as f32 - oy, w: f.2 as f32, h: f.3 as f32 };
            windows.retain(|(_, w)| *w != r);
            windows.insert(0, (hub.focused.as_ref().map(|c| c.app_id.clone()).unwrap_or_default(), r));
        }
        let cfg = crate::state::config(cx).read(cx).snapshot();
        let shot = ScreenshotSettings::from_plugins(&cfg.plugins);
        let full = Rect { x: 0.0, y: 0.0, w: capture.logical.2 as f32, h: capture.logical.3 as f32 };
        let selection = match preselect {
            Preselect::FocusedWindow => windows.first().map(|(_, r)| *r).filter(|_| hub.focused.is_some()),
            Preselect::Full => Some(full),
            Preselect::None if mode == SnipMode::Region && shot.remember_region && !record => {
                LAST_REGION.lock().ok().and_then(|l| l.clone()).filter(|(o, _)| *o == capture.output).map(|(_, r)| r)
            }
            Preselect::None => None,
        };
        let preselected = selection.filter(|_| matches!(preselect, Preselect::FocusedWindow));
        cx.observe(&crate::state::config(cx), |this: &mut Self, config, cx| {
            this.shot = ScreenshotSettings::from_plugins(&config.read(cx).get().plugins);
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            frozen,
            with_pointer,
            capture: Arc::new(capture),
            windows,
            mode,
            drag: None,
            touch: false,
            selection,
            preselected,
            picks: picks::Picks::default(),
            pointer: (0.0, 0.0),
            pens: ink::Pens::last(),
            marks: Rc::default(),
            undone: Vec::new(),
            draft: None,
            covers: Rc::default(),
            covering: None,
            record,
            save: shot.save,
            copy: shot.copy,
            shot,
            busy: None,
            fetching: Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
            stacked: Stacked::default(),
            focus,
            fade: SpringValue::new(0.0, SpringConfig::new(300.0, 30.0, 1.0)),
            clock: FrameClock::new(),
            closing: false,
        }
    }

    fn window_at(&self, p: (f32, f32)) -> Option<Rect> {
        self.windows.iter().find(|(_, r)| r.contains(p)).map(|(_, r)| *r)
    }

    fn set_mode(&mut self, mode: SnipMode, cx: &mut Context<Self>) {
        let nothing_to_record = mode == SnipMode::Window && !self.window_mode();
        if self.mode == mode || self.closing || nothing_to_record || (mode == SnipMode::Window && session::hand_over(mode, cx)) {
            return;
        }
        self.picks = if mode == SnipMode::Window && !self.record {
            picks::Picks::on_switch(self.selection, self.preselected, &self.windows)
        } else {
            picks::Picks::default()
        };
        self.selection = None;
        self.mode = mode;
        cx.notify();
    }

    /// Whether Window mode has anything to offer: a recording follows a
    /// window's place on screen, which Niri doesn't tell for tiled windows.
    fn window_mode(&self) -> bool {
        !self.record || !self.windows.is_empty()
    }

    fn full(&self) -> Rect {
        Rect { x: 0.0, y: 0.0, w: self.capture.logical.2 as f32, h: self.capture.logical.3 as f32 }
    }

    /// The rect a click / Enter would capture right now.
    fn candidate(&self) -> Option<Rect> {
        match self.mode {
            SnipMode::Region => self.selection.filter(|r| r.w >= 2.0 && r.h >= 2.0),
            SnipMode::Window if self.record => self.selection.or_else(|| self.window_at(self.pointer)),
            SnipMode::Window => self.picks.candidate(|| self.window_at(self.pointer)),
            SnipMode::Screen => Some(self.full()),
        }
    }

    /// A left press (or a finger landing, `touch`) at `p`. In region mode
    /// a drawing tool starts a shape inside the selection; otherwise a
    /// handle resizes the selection, a press inside moves it, and only a
    /// press elsewhere starts a new one.
    fn press(&mut self, p: (f32, f32), touch: bool, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.pointer = p;
        self.touch = touch;
        match self.mode {
            // Drawing tool + a selection: start a shape inside it.
            SnipMode::Region if self.pens.tool != Tool::Select && self.selection.is_some_and(grab::usable) => {
                let r = self.selection.unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
                let p = (p.0.clamp(r.x, r.x + r.w), p.1.clamp(r.y, r.y + r.h));
                self.draft = self.pens.start(p, ink::next_step(&self.marks)).map(|shape| Rc::new(Mark::new(shape)));
            }
            SnipMode::Region => {
                let reach = if touch { grab::GRIP_TOUCH_PX } else { grab::GRIP_MOUSE_PX };
                self.drag = Some(grab::Drag::begin(self.selection, p, reach));
            }
            // Recording still needs a single rectangular target.
            SnipMode::Window if !self.record => {
                if let Some(r) = self.window_at(p) {
                    self.picks.toggle(r);
                }
            }
            SnipMode::Window => {
                if let Some(r) = self.window_at(p) {
                    if self.selection == Some(r) {
                        self.confirm(cx);
                    } else {
                        self.selection = Some(r);
                    }
                }
            }
            SnipMode::Screen => self.confirm(cx),
        }
        cx.notify();
    }

    /// The pointer (or finger) moved to `p` while pressed.
    fn drag_to(&mut self, p: (f32, f32), cx: &mut Context<Self>) {
        self.pointer = p;
        let full = self.full();
        if let (Some(draft), Some(r)) = (self.draft.as_mut(), self.selection) {
            Rc::make_mut(draft).drag((p.0.clamp(r.x, r.x + r.w), p.1.clamp(r.y, r.y + r.h)));
        } else if let Some(r) = self.drag.as_mut().and_then(|d| d.update(p, full)) {
            self.selection = Some(r);
        }
        cx.notify();
    }

    /// The left button came up (or the finger lifted): keeps a drawn
    /// shape, or finishes a selection drag. Only a newly drawn selection
    /// captures at once with "capture on release"; resizing or moving one
    /// never does.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let drag = self.drag.take();
        self.touch = false;
        if self.draft.is_some() {
            self.keep_draft();
        } else if let Some(drag) = drag {
            let done = drag.release(self.selection);
            self.selection = done.selection;
            if done.fresh {
                // A new region starts a clean canvas.
                Rc::make_mut(&mut self.marks).clear();
                self.undone.clear();
                if self.mode == SnipMode::Region && self.shot.capture_on_release && self.candidate().is_some() {
                    self.confirm(cx);
                }
            }
        }
        cx.notify();
    }

    /// The shape being drawn becomes one of the marks, if it was meant.
    fn keep_draft(&mut self) {
        if let Some(d) = self.draft.take().filter(|d| d.meant()) {
            Rc::make_mut(&mut self.marks).push(d);
            self.undone.clear();
        }
    }

    /// The marks on show: none while a new selection is drawn over the old
    /// one, whose shapes go when it is let go and come back if it turns out
    /// a click.
    fn shown_marks(&self) -> &[Rc<Mark>] {
        if self.drag.as_ref().is_some_and(grab::Drag::drawing_new) { &[] } else { &self.marks }
    }

    /// The system took the finger: drop the shape and put the selection
    /// back as it was before the press.
    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.touch = false;
        self.draft = None;
        if let Some(drag) = self.drag.take() {
            self.selection = drag.cancel();
        }
        cx.notify();
    }

    /// The pointer shape for where it rests (or what it drags).
    fn cursor(&self) -> CursorStyle {
        if self.mode != SnipMode::Region || self.pens.tool != Tool::Select {
            return CursorStyle::Crosshair;
        }
        let grip = match &self.drag {
            Some(d) => d.grip(self.pointer),
            None => self.candidate().and_then(|r| grab::hit(r, self.pointer, grab::GRIP_MOUSE_PX)),
        };
        cursor_for(grip, self.drag.is_some())
    }

    /// Whether this capture can be drawn on.
    fn draws(&self) -> bool {
        self.mode == SnipMode::Region && !self.record
    }

    fn pick_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.draws() {
            self.pens.pick(tool);
            self.pens_changed(cx);
        }
    }

    fn pick_size(&mut self, size: usize, cx: &mut Context<Self>) {
        self.pens.size = size;
        self.pens_changed(cx);
    }

    fn pens_changed(&mut self, cx: &mut Context<Self>) {
        self.pens.keep();
        self.cover_ahead(cx);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.undone.extend(Rc::make_mut(&mut self.marks).pop());
        cx.notify();
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        Rc::make_mut(&mut self.marks).extend(self.undone.pop());
        cx.notify();
    }

    /// Averages the screen for the hiding tool as soon as it is in hand, off
    /// the UI thread, so its first drag already shows the result.
    fn cover_ahead(&mut self, cx: &mut Context<Self>) {
        let scale = self.capture.scale();
        let hide = self.pens.start((0.0, 0.0), 1).filter(|a| matches!(a.kind, AnnotationKind::Hide(_)));
        let Some(cell) = hide.map(|a| ink::cell(&a, scale)) else { return };
        if self.covering.is_some() || self.covers.iter().any(|c| c.veil.cell() == cell) {
            return;
        }
        self.covering = Some(cell);
        let (frozen, width) = (self.frozen.clone(), self.capture.width);
        let cover = cx.background_executor().spawn(async move { ink::Cover::new(frozen.as_bytes(0).unwrap_or_default(), width, cell) });
        cx.spawn(async move |this, cx| {
            let cover = cover.await;
            let _ = this.update(cx, |this, cx| {
                this.covering = None;
                Rc::make_mut(&mut this.covers).push(cover);
                // Another size may have been picked in the meantime.
                this.cover_ahead(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The marks on show as they lie in the picture of `r`, whatever the mode:
    /// only what hides something when the text is read.
    fn placed_marks(&self, r: Rect, hiding_only: bool) -> Vec<Annotation> {
        let scale = self.capture.scale();
        let (x, y, ..) = crate::capture_pixels::crop_bounds(&self.capture, (r.x, r.y, r.w, r.h));
        self.shown_marks().iter().filter(|m| !hiding_only || matches!(m.shape.kind, AnnotationKind::Hide(_))).map(|m| m.shape.placed((x, y), scale)).collect()
    }

    fn capture_gaps(&self) -> Vec<Rect> {
        if self.mode == SnipMode::Window { self.picks.gaps.clone() } else { Vec::new() }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        self.act(Action::Capture, cx);
    }

    /// Dispatch the selected region once, keeping recording, OCR and image delivery on their own paths.
    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        tracing::debug!(target: "mandara::snip", mode = ?self.mode, ?action, candidate = ?self.candidate(), closing = self.closing, "act");
        if matches!(self.busy, Some((_, Phase::Working | Phase::Done))) {
            return;
        }
        let Some(r) = self.candidate() else { return };
        // A key can ask for the picture before the button is let go.
        self.keep_draft();
        if self.record {
            if self.closing {
                return;
            }
            let region = (self.mode != SnipMode::Screen).then(|| (r.x.round() as i32, r.y.round() as i32, r.w.round() as i32, r.h.round() as i32));
            // Starts once the overlay has faded so it isn't in the video
            // (after the countdown setting, if any).
            if let Err(err) = crate::recorder::record_area(self.capture.output.clone(), region, cx) {
                crate::recorder::report_failure(err, cx);
            }
            self.close(cx);
            return;
        }
        if action == Action::Text {
            if self.closing {
                return;
            }
            self.read_text(r, cx);
            return;
        }
        let (save, copy) = match action {
            Action::Capture => (self.save, self.copy),
            Action::Copy => (false, true),
            Action::Save => (true, false),
            Action::Text => unreachable!(),
        };
        if self.closing || !(save || copy) {
            return;
        }
        if self.mode == SnipMode::Region
            && let Ok(mut last) = LAST_REGION.lock()
        {
            *last = Some((self.capture.output.clone(), r));
        }
        let capture = self.capture.clone();
        let frozen = self.frozen.clone();
        let shot = self.shot.clone();
        let pointer = self.pointer_patch().cloned();
        let scale = capture.scale();
        let marks = self.placed_marks(r, false);
        let veils = self.covers.iter().map(|c| c.veil.clone()).collect();
        // Encode / save / copy off the UI thread; close the overlay at once.
        let shutter = crate::alerts::deferred_sound(mandara_services::sounds::SoundEvent::Screenshot, cx);
        let gaps = self.capture_gaps();
        let task = cx.background_executor().spawn(async move {
            mandara_plugins::guard("screenshot encode", || {
                let bgra = frozen.as_bytes(0).unwrap_or_default();
                let mut image = crate::capture_pixels::crop(&capture, bgra, (r.x, r.y, r.w, r.h));
                let (x, y, ..) = crate::capture_pixels::crop_bounds(&capture, (r.x, r.y, r.w, r.h));
                if let Some(pointer) = &pointer {
                    pointer.lay_over(&mut image, (x, y));
                }
                picks::mask(&mut image, r, scale, &gaps);
                ink::draw(&mut image, &marks, veils, (bgra, capture.width), (x, y));
                let delivered = deliver_with(&image, &shot, save, copy).map(|res| describe(&res));
                if delivered.is_ok() {
                    shutter();
                }
                delivered
            })
            .unwrap_or_else(|| Err(t("internal error while encoding (logged)").into()))
        });
        self.busy = Some((action, Phase::Working));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let ok = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                this.busy = Some((action, if ok { Phase::Done } else { Phase::Failed(result.clone().err().unwrap_or_default()) }));
                cx.notify();
            });
            // Copy shows its ✓ on the button; saves also get a notification
            // with the path. Failures always notify.
            if !ok || save {
                cx.update(|cx| report(result, cx));
            } else {
                cx.update(|cx| {
                    if ScreenshotSettings::from_plugins(&crate::state::config(cx).read(cx).get().plugins).sound {
                        crate::alerts::play_sound(mandara_services::sounds::SoundEvent::Screenshot, cx);
                    }
                });
            }
            if ok {
                // Let the ✓ register before fading out.
                cx.background_executor().timer(DONE_HOLD).await;
                let _ = this.update(cx, |this, cx| this.close(cx));
            }
        })
        .detach();
    }

    /// OCR of the selection into the clipboard: what is drawn on it isn't
    /// read, and neither is what is hidden.
    /// Missing models are downloaded first, with progress on the button.
    fn read_text(&mut self, r: Rect, cx: &mut Context<Self>) {
        let gaps = self.capture_gaps();
        let hidden = self.placed_marks(r, true);
        let veils = self.covers.iter().map(|c| c.veil.clone()).collect();
        let capture = self.capture.clone();
        let frozen = self.frozen.clone();
        let script = mandara_services::ocr::Script::parse(&crate::state::config(cx).read(cx).snapshot().plugins.setting(crate::plugins::screenshot::ID, "ocr_language", String::from("auto")));
        let fetching = self.fetching.clone();
        // The pointer never hides a letter.
        let pointer = self.with_pointer.as_ref().and_then(|p| p.patch(false)).cloned();
        let task = cx.background_executor().spawn(async move {
            mandara_plugins::guard("screenshot text", || -> Result<String, String> {
                use std::sync::atomic::Ordering;
                for model in mandara_services::ocr::missing_models(script) {
                    let f = fetching.clone();
                    model.download(&move |done, total| f.store((done * 1000 / total.max(1)) as u32, Ordering::Relaxed))?;
                }
                fetching.store(u32::MAX, Ordering::Relaxed);
                let bgra = frozen.as_bytes(0).unwrap_or_default();
                let mut image = crate::capture_pixels::crop(&capture, bgra, (r.x, r.y, r.w, r.h));
                let (x, y, ..) = crate::capture_pixels::crop_bounds(&capture, (r.x, r.y, r.w, r.h));
                if let Some(pointer) = &pointer {
                    pointer.lay_over(&mut image, (x, y));
                }
                picks::mask(&mut image, r, capture.scale(), &gaps);
                ink::draw(&mut image, &hidden, veils, (bgra, capture.width), (x, y));
                let text = mandara_services::ocr::recognize(&image, script)?;
                mandara_services::clipboard::serve(text.clone().into_bytes(), None)?;
                Ok(text)
            })
            .unwrap_or_else(|| Err(t("internal error while reading text (logged)").into()))
        });
        self.busy = Some((Action::Text, Phase::Working));
        cx.notify();
        // Repaint while downloading so the percentage moves.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_TICK).await;
                let working = this.update(cx, |this, cx| {
                    cx.notify();
                    matches!(this.busy, Some((Action::Text, Phase::Working)))
                });
                if !matches!(working, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let ok = result.is_ok();
            if let Ok(text) = &result {
                tracing::info!("copied {} characters of recognized text", text.chars().count());
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = Some((Action::Text, if ok { Phase::Done } else { Phase::Failed(result.clone().err().unwrap_or_default()) }));
                cx.notify();
            });
            if ok {
                cx.background_executor().timer(DONE_HOLD).await;
                let _ = this.update(cx, |this, cx| this.close(cx));
            }
        })
        .detach();
    }

    fn escape_input(&self) -> Input {
        match self.shot.escape {
            ScreenshotEscape::Close => Input::Escape,
            ScreenshotEscape::Toolbar => Input::Pause,
        }
    }

    /// Esc / right-click / the pause button: close or leave snipping for the
    /// idle toolbar according to `input` (the session fades this overlay out).
    fn pause(&mut self, input: Input, cx: &mut Context<Self>) {
        tracing::debug!(target: "mandara::snip", ?input, "pause");
        if !self.closing {
            self.closing = true;
            cx.notify();
            session::pause(self.mode, input, cx);
        }
    }

    /// "Capture in N s": the overlay goes, the countdown runs, and a fresh
    /// frame comes back in the same mode.
    fn delay(&mut self, cx: &mut Context<Self>) {
        if !self.closing {
            session::set_mode(self.mode, cx);
            session::capture_in(cx);
        }
    }

    /// What to lay over the frozen screen so it has the pointer, or not, as
    /// the setting says.
    fn pointer_patch(&self) -> Option<&crate::capture_pixels::Patch> {
        self.with_pointer.as_ref()?.patch(self.shot.cursor)
    }

    /// Puts the pointer in the picture or takes it out (saved to the
    /// settings).
    fn flip_pointer(&mut self, cx: &mut Context<Self>) {
        if self.with_pointer.is_some() && !self.closing {
            self.shot.cursor = !self.shot.cursor;
            session::set_pointer(self.shot.cursor, cx);
            cx.notify();
        }
    }

    /// Moves the toolbar to the other screen edge (saved to the settings).
    fn flip_toolbar(&mut self, cx: &mut Context<Self>) {
        self.shot.toolbar_position = session::flip_position(cx);
        cx.notify();
    }

    /// Closes the tool (close button, a finished capture).
    fn close(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
        session::send(Input::Close, cx);
    }
}

fn pos(e: gpui::Point<Pixels>) -> (f32, f32) {
    (f32::from(e.x), f32::from(e.y))
}

/// The cursor for a grip (`held`: being dragged).
fn cursor_for(grip: Option<grab::Grip>, held: bool) -> CursorStyle {
    use grab::Grip;
    match grip {
        None | Some(Grip::Resize { x: None, y: None }) => CursorStyle::Crosshair,
        Some(Grip::Move) if held => CursorStyle::ClosedHand,
        Some(Grip::Move) => CursorStyle::OpenHand,
        // Top-left / bottom-right, or the other diagonal.
        Some(Grip::Resize { x: Some(a), y: Some(b) }) if a == b => CursorStyle::ResizeUpLeftDownRight,
        Some(Grip::Resize { x: Some(_), y: Some(_) }) => CursorStyle::ResizeUpRightDownLeft,
        Some(Grip::Resize { x: Some(_), y: None }) => CursorStyle::ResizeLeftRight,
        Some(Grip::Resize { x: None, y: Some(_) }) => CursorStyle::ResizeUpDown,
    }
}

/// Window-wide drag input for the overlay. Pointer moves and the release
/// reach the drag wherever they happen (over the toolbar, past the screen
/// edge). In region mode a finger claims GPUI's touch drag where it lands
/// on the overlay (not on the toolbar, which occludes it), so it selects,
/// resizes, moves and draws like the mouse instead of scrolling; in window
/// and screen mode fingers tap.
fn drag_listeners(view: gpui::Entity<SnipView>) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let moved = view.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                moved.update(cx, |this, cx| {
                    let p = pos(e.position);
                    let pressed = this.drag.is_some() || this.draft.is_some();
                    if this.touch && pressed {
                        // A finger owns the drag.
                    } else if pressed && e.pressed_button != Some(MouseButton::Left) {
                        // The button came up where the overlay never heard
                        // it (past the screen edge): finish the drag now, or
                        // the selection stays stuck to the pointer.
                        this.pointer = p;
                        this.end_drag(cx);
                    } else if pressed {
                        this.drag_to(p, cx);
                    } else {
                        // Hover: the cursor follows the handle under it.
                        // The rest of the overlay stands still.
                        let shows = |this: &SnipView| (this.cursor(), this.window_at(this.pointer));
                        let before = shows(this);
                        this.pointer = p;
                        if shows(this) != before {
                            cx.notify();
                        }
                    }
                });
            });
            let released = view.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                // Capture phase: a drag ending over the toolbar or the hints
                // still ends, before their buttons see the release.
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    released.update(cx, |this, cx| {
                        if !this.touch {
                            this.end_drag(cx);
                        }
                    });
                }
            });
            window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match e.phase {
                    TouchPhase::Started => {
                        if !hitbox.is_hovered(window) || window.default_prevented() {
                            return;
                        }
                        let claimed = view.update(cx, |this, cx| {
                            let claim = this.mode == SnipMode::Region && !this.closing;
                            if claim {
                                this.press(pos(e.start_position), true, cx);
                            }
                            claim
                        });
                        if claimed {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }
                    TouchPhase::Moved => view.update(cx, |this, cx| {
                        if this.touch {
                            this.drag_to(pos(e.position), cx);
                        }
                    }),
                    TouchPhase::Ended => view.update(cx, |this, cx| {
                        if this.touch {
                            this.end_drag(cx);
                        }
                    }),
                    TouchPhase::Cancelled => view.update(cx, |this, cx| {
                        if this.touch {
                            this.cancel_drag(cx);
                        }
                    }),
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Render for SnipView {
    /// Draw the frozen frame and selection controls until the closing fade removes the overlay.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = mandara_core::frame_palette(window, cx);
        let f = fonts(cx);
        let vp = window.viewport_size();
        let (sw, sh) = (f32::from(vp.width), f32::from(vp.height));
        self.fade.set_target(if self.closing { 0.0 } else { 1.0 });
        let dt = self.clock.tick(Instant::now());
        if self.fade.step(dt) {
            window.request_animation_frame();
        } else {
            self.clock.idle();
            if self.closing {
                window.remove_window();
            }
        }
        let fade = self.fade.value().clamp(0.0, 1.0);
        let dim = gpui::black().opacity(self.shot.dim.clamp(0.0, DIM_MAX) * fade);
        let border = self.shot.border.clamp(BORDER_RANGE.0, BORDER_RANGE.1);
        let candidate = self.candidate();

        // Dim everything outside the candidate rect with four bands.
        let picking = self.mode == SnipMode::Window && !self.record;
        let mut bands = match candidate {
            Some(r) => vec![
                (0.0, 0.0, sw, r.y),
                (0.0, r.y + r.h, sw, sh - r.y - r.h),
                (0.0, r.y, r.x, r.h),
                (r.x + r.w, r.y, sw - r.x - r.w, r.h),
            ],
            None => vec![(0.0, 0.0, sw, sh)],
        };
        if picking {
            bands.extend(self.picks.gaps.iter().map(|r| (r.x, r.y, r.w, r.h)));
        }
        let mut root = div()
            .id("snip")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .cursor(self.cursor())
            .font_family(f.ui.clone())
            .text_size(px(text::body()))
            .text_color(palette.on_surface.hsla())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| match e.keystroke.key.as_str() {
                // Fading out (paused, counting down, done): keys are no longer ours.
                _ if this.closing => {}
                "escape" => this.pause(this.escape_input(), cx),
                "enter" | "space" => this.confirm(cx),
                "c" if e.keystroke.modifiers.control => this.act(Action::Copy, cx),
                "s" if e.keystroke.modifiers.control => this.act(Action::Save, cx),
                "t" if e.keystroke.modifiers.control => this.act(Action::Text, cx),
                "t" => this.delay(cx),
                "m" => this.flip_toolbar(cx),
                "p" => this.flip_pointer(cx),
                "z" if e.keystroke.modifiers.control && e.keystroke.modifiers.shift => this.redo(cx),
                "z" if e.keystroke.modifiers.control => this.undo(cx),
                "y" if e.keystroke.modifiers.control => this.redo(cx),
                "r" => this.set_mode(SnipMode::Region, cx),
                "w" => this.set_mode(SnipMode::Window, cx),
                "s" => this.set_mode(SnipMode::Screen, cx),
                "1" => this.pick_size(0, cx),
                "2" => this.pick_size(1, cx),
                "3" => this.pick_size(2, cx),
                key => {
                    if let Some(tool) = Tool::by_key(key) {
                        this.pick_tool(tool, cx);
                    }
                }
            }))
            // Moves, the release and touch drags: `drag_listeners`.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.press(pos(e.position), false, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.pause(this.escape_input(), cx)))
            .child(img(ImageSource::Render(self.frozen.clone())).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Fill))
            .children(self.pointer_patch().map(|patch| {
                let (image, [x, y, w, h]) = patch.placed(self.capture.scale());
                img(ImageSource::Render(image)).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill)
            }))
            .child(drag_listeners(cx.entity()));
        for (x, y, w, h) in bands {
            if w > 0.0 && h > 0.0 {
                root = root.child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).bg(dim));
            }
        }
        // After clearing the last pick, show only the hover outline, not a capture target.
        let preview = if picking && candidate.is_none() { self.window_at(self.pointer) } else { candidate };
        let outlines = if picking && !self.picks.windows.is_empty() { self.picks.windows.as_slice() } else { preview.as_slice() };
        for &r in outlines {
            let accent = palette.primary;
            // Selection outline (outside the rect so it never eats pixels).
            root = root.child(
                div()
                    .absolute()
                    .left(px(r.x - border))
                    .top(px(r.y - border))
                    .w(px(r.w + border * 2.0))
                    .h(px(r.h + border * 2.0))
                    .rounded(px(crate::style::radius(SELECTION_RADIUS_PX)))
                    .border(px(border))
                    .border_color(accent.with_alpha(0.95 * fade).hsla()),
            );
            // Region-mode handles: corners, and the middle of edges long
            // enough. Hidden while a drawing tool is active, since presses
            // then draw instead of resizing.
            if self.mode == SnipMode::Region && self.pens.tool == Tool::Select {
                let (mx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let (wide, tall) = (r.w >= EDGE_HANDLE_MIN_PX, r.h >= EDGE_HANDLE_MIN_PX);
                let handles = [
                    (r.x, r.y, true),
                    (r.x + r.w, r.y, true),
                    (r.x, r.y + r.h, true),
                    (r.x + r.w, r.y + r.h, true),
                    (mx, r.y, wide),
                    (mx, r.y + r.h, wide),
                    (r.x, my, tall),
                    (r.x + r.w, my, tall),
                ];
                for (hx, hy, _) in handles.into_iter().filter(|h| h.2) {
                    root = root.child(
                        div().absolute().left(px(hx - HANDLE_PX / 2.0)).top(px(hy - HANDLE_PX / 2.0)).size(px(HANDLE_PX)).rounded_full().bg(accent.hsla()).border_2().border_color(gpui::white()),
                    );
                }
            }
        }
        if let Some(r) = candidate.filter(|_| self.shot.show_size) {
            let (_, _, width, height) = crate::capture_pixels::crop_bounds(&self.capture, (r.x, r.y, r.w, r.h));
            let label = format!("{width} × {height}");
            let ly = if r.y > BADGE_ROOM_PX + BADGE_GAP_PX / 2.0 { r.y - BADGE_H_PX - BADGE_GAP_PX } else { r.y + r.h + BADGE_GAP_PX };
            root = root.child(
                div()
                    .absolute()
                    .left(px(r.x))
                    .top(px(ly))
                    .px(px(BADGE_PAD_X_PX))
                    .h(px(BADGE_H_PX))
                    .rounded_full()
                    .bg(palette.surface_container_high.fade(0.92).hsla())
                    .flex()
                    .items_center()
                    .font_features(tabular_nums())
                    .text_size(px(text::body_s()))
                    .child(label),
            );
        }

        // Annotations (and the one being drawn), painted live.
        let draft = self.draft.clone();
        if draft.is_some() || !self.shown_marks().is_empty() {
            let inked = if self.shown_marks().is_empty() { Rc::default() } else { self.marks.clone() };
            let (covers, scale) = (self.covers.clone(), self.capture.scale());
            root = root.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        for mark in inked.iter().chain(&draft) {
                            // Each in a layer of its own: a hidden area covers
                            // what was drawn before it, as in the picture.
                            window.paint_layer(gpui::Bounds { origin: point(px(0.0), px(0.0)), size: window.viewport_size() }, |window| ink::paint(mark, &covers, scale, window));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        }

        // Toolbar: modes and actions.
        let ts = self.shot.toolbar_scale();
        let z = move |v: f32| px(v * ts);
        let corner = move |v: f32| px(crate::style::radius(v) * ts);
        let mode_btn = |id: &'static str, m: SnipMode, cx: &mut Context<Self>| {
            dock::mode_chip(id, m, self.mode == m, &palette, ts).keep_inside().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_mode(m, cx);
            }))
        };
        let can_confirm = candidate.is_some() && (self.record || self.copy || self.save);
        // Action buttons: icon + label, with live progress / ✓ feedback.
        let busy = self.busy.clone();
        let fetching = self.fetching.clone();
        let action_btn = |id: &'static str, ic: &'static str, action: Action, primary: bool, cx: &mut Context<Self>| {
            let (idle, working, done) = action.labels();
            let phase = busy.as_ref().filter(|(a, _)| *a == action).map(|(_, p)| p.clone());
            let enabled = candidate.is_some() && !matches!(busy, Some((_, Phase::Working | Phase::Done)));
            let (bg, fg) = match (&phase, primary) {
                (Some(Phase::Done), _) => (palette.success_emerald, palette.on_primary),
                (Some(Phase::Failed(_)), _) => (palette.urgent_coral, palette.on_primary),
                (_, true) if candidate.is_some() => (palette.primary, palette.on_primary),
                _ => (palette.on_surface.with_alpha(0.07), palette.on_surface),
            };
            let fetch = fetching.load(std::sync::atomic::Ordering::Relaxed);
            let fetch_label: gpui::SharedString = if action == Action::Text && fetch != u32::MAX { tf("Downloading models {percent}%", &[("percent", &(fetch / 10))]).into() } else { working.into() };
            let (glyph, label): (&'static str, gpui::SharedString) = match &phase {
                Some(Phase::Working) => (ic, fetch_label),
                Some(Phase::Done) => ("check", done.into()),
                Some(Phase::Failed(_)) => ("close", t("Failed").into()),
                None => (ic, idle.into()),
            };
            div()
                .id(id)
                .h(z(bar::BUTTON))
                .px(z(bar::ACTION_PAD))
                .rounded(corner(bar::BUTTON_RADIUS))
                .row()
                .items_center()
                .gap(z(bar::ACTION_GAP))
                .font_weight(FontWeight::MEDIUM)
                .bg(bg.hsla())
                .text_color(fg.hsla())
                .when(!enabled, |el| el.opacity(if phase.is_some() { 1.0 } else { 0.45 }))
                .when(matches!(phase, Some(Phase::Working)), |el| el.opacity(0.75))
                .when(enabled, |el| el.cursor_pointer().hover(|s| s.opacity(0.88)).active(|s| s.opacity(0.7)))
                .child(icon(glyph, bar::ICON * ts, fg))
                .child(label)
                .keep_inside()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.act(action, cx)))
        };
        let error = match &self.busy {
            Some((_, Phase::Failed(e))) => Some(e.clone()),
            _ => None,
        };
        // Drawing tools (region mode), undo and redo. Colours and sizes wait
        // in a strip of their own until a tool is in hand.
        let tool_btn = |tool: Tool, cx: &mut Context<Self>| {
            let active = self.pens.tool == tool;
            let name = tr(tool.name());
            div()
                .id(tool.id())
                .size(z(bar::BUTTON))
                .rounded(corner(bar::BUTTON_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::RadioButton)
                .aria_selected(active)
                .aria_label(name.clone())
                .tooltip(dock::tip(format!("{name} · {}", tool.key()), &palette))
                .when(active, |el| el.bg(palette.primary.with_alpha(0.18).hsla()))
                .when(!active, |el| el.hover(|s| s.bg(palette.on_surface.with_alpha(0.08).hsla())))
                .child(icon(tool.glyph(), bar::ICON * ts, if active { palette.primary } else { palette.on_surface }))
                .keep_inside()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_tool(tool, cx)))
        };
        let step_btn = |id: &'static str, glyph: &'static str, hint: String, any: bool, back: bool, cx: &mut Context<Self>| {
            dock::icon_button(id, glyph, hint, &palette, ts)
                .when(!any, |el| el.opacity(0.4))
                .keep_inside()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| if back { this.undo(cx) } else { this.redo(cx) }))
        };
        let annotate_tools = self.draws().then(|| {
            div()
                .row()
                .items_center()
                .gap(z(bar::TOOLS_GAP))
                .child(dock::separator(&palette, ts))
                .children(Tool::ALL.map(|tool| tool_btn(tool, cx)))
                .child(step_btn("tool-undo", "undo", format!("{} · Ctrl+Z", t("Undo")), !self.marks.is_empty(), true, cx))
                .child(step_btn("tool-redo", "redo", format!("{} · Ctrl+Shift+Z", t("Redo")), !self.undone.is_empty(), false, cx))
        });
        let strip = (self.draws() && self.pens.tool != Tool::Select).then(|| {
            let picked = palette.primary.with_alpha(0.18).hsla();
            let hovered = palette.on_surface.with_alpha(0.08).hsla();
            let hides = (self.pens.tool == Tool::Hide).then(|| {
                [(Hide::Blur, "hide-blur", tk("Blur")), (Hide::Pixelate, "hide-pixelate", tk("Pixelate"))]
                    .map(|(how, id, name)| {
                        let active = self.pens.hide == how;
                        div()
                            .id(id)
                            .h(z(bar::CHOICE))
                            .px(z(bar::ACTION_PAD))
                            .rounded(corner(bar::CHOICE_RADIUS))
                            .row()
                            .items_center()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .role(gpui::Role::RadioButton)
                            .aria_selected(active)
                            .text_color(if active { palette.primary.hsla() } else { palette.on_surface.hsla() })
                            .when(active, |el| el.bg(picked))
                            .when(!active, |el| el.hover(|s| s.bg(hovered)))
                            .child(tr(name))
                            .keep_inside()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.pens.hide = how;
                                this.pens_changed(cx);
                            }))
                    })
            });
            let inks = (self.pens.tool != Tool::Hide).then(|| {
                ink::INKS
                    .iter()
                    .enumerate()
                    .map(|(i, ink)| {
                        let active = self.pens.ink() == i;
                        let [r, g, b, _] = ink.rgba.map(|c| f32::from(c) / 255.0);
                        div()
                            .id(("ink", i))
                            .size(z(bar::CHOICE))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .role(gpui::Role::RadioButton)
                            .aria_selected(active)
                            .aria_label(tr(ink.name))
                            .tooltip(dock::tip(tr(ink.name), &palette))
                            .border_2()
                            .border_color(if active { palette.primary.hsla() } else { gpui::transparent_black() })
                            .when(!active, |el| el.hover(|s| s.border_color(palette.on_surface.with_alpha(0.2).hsla())))
                            .child(div().size(z(bar::INK)).rounded_full().bg(gpui::Rgba { r, g, b, a: 1.0 }).border_1().border_color(palette.on_surface.with_alpha(0.18).hsla()))
                            .keep_inside()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.pens.set_ink(i);
                                this.pens_changed(cx);
                            }))
                    })
            });
            let sizes = ink::SIZES.into_iter().zip(bar::DOTS).enumerate().map(|(i, (name, dot))| {
                let active = self.pens.size == i;
                div()
                    .id(("ink-size", i))
                    .size(z(bar::CHOICE))
                    .rounded(corner(bar::CHOICE_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::RadioButton)
                    .aria_selected(active)
                    .aria_label(tr(name))
                    .tooltip(dock::tip(format!("{} · {}", tr(name), i + 1), &palette))
                    .when(active, |el| el.bg(picked))
                    .when(!active, |el| el.hover(|s| s.bg(hovered)))
                    .child(div().size(z(dot)).rounded_full().bg(if active { palette.primary.hsla() } else { palette.on_surface.hsla() }))
                    .keep_inside()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_size(i, cx)))
            });
            dock::frame(&palette, ts, fade)
                .h(z(bar::STRIP_H))
                .rounded(corner(bar::STRIP_RADIUS))
                .occlude()
                .children(hides.into_iter().flatten())
                .children(inks.into_iter().flatten())
                .child(dock::separator(&palette, ts))
                .children(sizes)
        });
        let (mode, room) = (self.mode, sw / ts - bar::PAD * 2.0);
        let stacked = self.stacked.at(mode, room);
        let group = || div().row().items_center().gap(z(bar::GAP));
        let choose = group()
            .child(mode_btn("snip-region", SnipMode::Region, cx))
            .children(self.window_mode().then(|| mode_btn("snip-window", SnipMode::Window, cx)))
            .child(mode_btn("snip-screen", SnipMode::Screen, cx))
            .children(annotate_tools);
        let take = group()
            .when(!self.record, |el| {
                el.children((!stacked).then(|| dock::separator(&palette, ts)))
                    .child(div().row().items_center().gap(z(bar::GROUP_GAP)).child(action_btn("snip-copy", "clipboard", Action::Copy, true, cx)).child(action_btn("snip-save", "disk", Action::Save, false, cx)).child(action_btn("snip-text", "text-scan", Action::Text, false, cx)))
            })
            .children((!stacked).then(|| div().w(z(bar::TAIL))))
            .when(self.record, |el| el.child(
                div()
                    .id("snip-go")
                    .h(z(bar::BUTTON))
                    .px(z(bar::GO_PAD))
                    .rounded(corner(bar::BUTTON_RADIUS))
                    .row()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .gap(z(bar::GO_GAP))
                    .bg(if !can_confirm { palette.surface_container_high.hsla() } else if self.record { palette.urgent_coral.hsla() } else { palette.primary.hsla() })
                    .text_color(if can_confirm { palette.on_primary.hsla() } else { palette.on_surface_variant.hsla() })
                    .when(self.record, |el| el.child(div().size(z(bar::REC_DOT)).rounded_full().bg(gpui::white())))
                    .child(if self.record { t("Record") } else { t("Capture") })
                    .keep_inside()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm(cx))),
            ));
        let leave = group()
            // Leave snipping (timer, pause), move the toolbar, close.
            .children((!stacked).then(|| dock::separator(&palette, ts)))
            .children(self.with_pointer.is_some().then(|| dock::pointer_button("snip-pointer", self.shot.cursor, &palette, ts).keep_inside().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.flip_pointer(cx)))))
            .child(dock::icon_button("snip-delay", "timer", dock::delay_hint(self.shot.countdown_secs()), &palette, ts).keep_inside().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delay(cx))))
            .child(
                dock::icon_button(
                    "snip-pause",
                    "pause",
                    match self.shot.escape {
                        ScreenshotEscape::Close => t("Leave snipping and keep the toolbar"),
                        ScreenshotEscape::Toolbar => t("Leave snipping and keep the toolbar · Esc"),
                    },
                    &palette,
                    ts,
                )
                .keep_inside()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pause(Input::Pause, cx))),
            )
            .child(
                dock::icon_button("snip-move", dock::move_glyph(self.shot.toolbar_position), dock::move_hint(self.shot.toolbar_position), &palette, ts)
                    .keep_inside()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.flip_toolbar(cx))),
            )
            .child(
                dock::icon_button(
                    "snip-close",
                    "close",
                    match self.shot.escape {
                        ScreenshotEscape::Close => t("Close the screenshot tool · Esc"),
                        ScreenshotEscape::Toolbar => t("Close the screenshot tool"),
                    },
                    &palette,
                    ts,
                )
                .keep_inside()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            );
        // The toolbar is solid: a press between its buttons never starts a
        // selection, and a finger on it taps its buttons.
        let this = cx.entity().downgrade();
        let toolbar = dock::frame(&palette, ts, fade).occlude();
        let toolbar = if stacked {
            toolbar.h(z(bar::STACKED_H)).flex_col().justify_center().gap(z(bar::PAD)).child(choose).child(div().w_full().row().items_center().justify_between().child(take).child(leave))
        } else {
            toolbar.relative().child(choose).child(take).child(leave).child(
                canvas(
                    move |bounds, _, cx| {
                        if f32::from(bounds.size.width) > room * ts {
                            cx.defer(move |cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.stacked.add(mode, room);
                                    cx.notify();
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        };
        // Enter does what the plugin settings say (copy only when saving
        // to disk is off).
        let enter = match (self.copy, self.save) {
            (true, true) => t("Enter copy + save"),
            (true, false) => t("Enter copy"),
            (false, _) => t("Enter save"),
        };
        let hint: gpui::SharedString = match (&error, self.mode) {
            (Some(e), _) => e.to_string().into(),
            (_, SnipMode::Region) if self.record => t("Drag to choose the area to record · Enter to start · Esc to cancel").into(),
            (_, SnipMode::Region) if self.pens.tool != Tool::Select && candidate.is_some() => tf("Drag inside the selection to annotate · Ctrl+Z undo · {enter}", &[("enter", &enter)]).into(),
            (_, SnipMode::Region) => tf("Drag to select · A arrow · B box · C circle · Ctrl+C copy · Ctrl+S save · Ctrl+T text · {enter}", &[("enter", &enter)]).into(),
            (_, SnipMode::Window) if !self.record => tf("Click windows to select or deselect · {enter}", &[("enter", &enter)]).into(),
            (_, SnipMode::Window) => tf("Click a window to pick it, again to capture · {enter}", &[("enter", &enter)]).into(),
            (_, SnipMode::Screen) => tf("Click anywhere to capture the whole screen · Ctrl+C copy · {enter}", &[("enter", &enter)]).into(),
        };
        let show_hint = self.shot.show_hints || error.is_some();
        let bottom = self.shot.toolbar_position == ToolbarPosition::Bottom;
        // The hint strip sits on the screen side of the toolbar.
        let toolbar_h = if stacked { bar::STACKED_H } else { bar::H };
        let strip_inset = z(bar::MARGIN + toolbar_h + bar::HINT_GAP);
        let hint_inset = z(bar::MARGIN + toolbar_h + bar::HINT_GAP + if strip.is_some() { bar::STRIP_H + bar::HINT_GAP } else { 0.0 });
        let hint_w = (bar::HINT_W * ts).min(sw);
        let toolbar_row = div().absolute().left_0().right_0().flex().justify_center().child(toolbar);
        let toolbar_row = if bottom { toolbar_row.bottom(z(bar::MARGIN)) } else { toolbar_row.top(z(bar::MARGIN)) };
        let strip_row = strip.map(|strip| {
            let row = div().absolute().left_0().right_0().flex().justify_center().child(strip);
            if bottom { row.bottom(strip_inset) } else { row.top(strip_inset) }
        });
        root.child(toolbar_row).children(strip_row).when(show_hint, |root| root.child(
            div()
                .absolute()
                .when(bottom, |el| el.bottom(hint_inset))
                .when(!bottom, |el| el.top(hint_inset))
                .left(px(sw / 2.0 - hint_w / 2.0))
                .w(px(hint_w))
                .flex()
                .justify_center()
                .opacity(fade * 0.9)
                .child(
                    div()
                        .px(z(bar::HINT_PAD))
                        .h(z(bar::HINT_H))
                        .rounded_full()
                        .bg(if error.is_some() { palette.urgent_coral.with_alpha(0.9).hsla() } else { gpui::black().opacity(0.45) })
                        .text_color(gpui::white())
                        .text_size(z(text::label()))
                        .flex()
                        .items_center()
                        .child(hint),
                ),
        ))
    }
}

/// Captures the screen natively, then opens the snipping overlay on the
/// output under the focused window (or the first output).
pub fn open(mode: SnipMode, cx: &mut App) {
    begin(mode, false, Preselect::None, 0, None, None, cx);
}

/// Opens the editor on a fresh capture with the focused window or the
/// whole screen already selected ("edit after capture").
pub fn open_editor(preselect: Preselect, cx: &mut App) {
    begin(SnipMode::Region, false, preselect, 0, None, None, cx);
}

/// The snipping tool in record mode: pick a region / window / screen to
/// record as video.
pub fn open_for_recording(cx: &mut App) {
    begin(SnipMode::Region, true, Preselect::None, 0, None, None, cx);
}

/// Closes the snipping tool and whatever it shows (a countdown included).
pub fn close(cx: &mut App) {
    session::send(Input::Close, cx);
}

/// Direct capture targets; the all-display target keeps monitor positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureTarget { Window, Screen, All }

/// Captures the focused window (`true`) or its screen (`false`).
pub fn capture_now(window_only: bool, cx: &mut App) -> async_channel::Receiver<Result<String, String>> {
    capture_target(if window_only { CaptureTarget::Window } else { CaptureTarget::Screen }, cx)
}

/// Non-interactive capture for commands and the screenshot panel.
pub(crate) fn capture_target(target: CaptureTarget, cx: &mut App) -> async_channel::Receiver<Result<String, String>> {
    let focus = crate::capture_output::Focus::snapshot(cx);
    // No position to crop the window by: the compositor captures it.
    let by_compositor = (target == CaptureTarget::Window && focus.window_geometry().is_none()).then(|| by_compositor::compositor(cx)).flatten();
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let shot = ScreenshotSettings::from_plugins(&cfg.plugins);
    // Niri copies its capture whatever Auto-copy says: said as copied.
    let (save, copy) = (shot.save, shot.copy || by_compositor.is_some());
    let shutter = crate::alerts::deferred_sound(mandara_services::sounds::SoundEvent::Screenshot, cx);
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let result = mandara_plugins::guard("screenshot", || -> Result<String, String> {
            let image = if let Some(compositor) = &by_compositor {
                // Niri would take nothing and say nothing.
                let id = focus.window_id().ok_or(t("No window is focused"))?;
                by_compositor::capture(&**compositor, Some(id), shot.cursor)?
            } else {
                capture_frame(target, &focus, shot.cursor)?
            };
            let delivered = deliver_with(&image, &shot, save, copy).map(|r| describe(&r));
            if delivered.is_ok() {
                shutter();
            }
            delivered
        })
        .unwrap_or_else(|| Err(t("internal error while capturing (logged)").into()));
        let _ = tx.send_blocking(result);
    });
    rx
}

/// The window, screen or all screens, from a fresh screen capture.
fn capture_frame(target: CaptureTarget, focus: &crate::capture_output::Focus, cursor: bool) -> Result<image::RgbaImage, String> {
    let captures = mandara_services::screencopy::capture_all_with(cursor).map_err(|e| format!("{e:#}"))?;
    captures.first().ok_or(t("no outputs"))?;
    let image = if target == CaptureTarget::All {
        mandara_services::screencopy::composite(&captures).map_err(|e| e.to_string())?
    } else {
        let cap = focus.take(captures).ok_or(t("no outputs"))?;
        if target == CaptureTarget::Window {
            let (x, y, w, h) = focus.window_geometry().ok_or(t("the compositor did not report a focused window geometry"))?;
            cap.crop_logical((x - cap.logical.0) as f32, (y - cap.logical.1) as f32, w as f32, h as f32)
        } else {
            cap.into_image()
        }
    };
    Ok(image)
}

/// A window the pointer can pick: shown on its output's active workspace /
/// tags, or on a special workspace that is shown there. Windows on other
/// workspaces keep their geometry while hidden, so a full-size one there
/// would otherwise cover every window on screen. On a `canvas` (DriftWM) a
/// window's tag is only its nearest bookmark, and its geometry is already
/// on screen, so the geometry alone decides.
fn pickable(c: &mandara_compositor::ClientInfo, hub: &crate::hub::Hub, canvas: bool) -> bool {
    !c.minimized && if c.on_special { c.special_shown } else { canvas || crate::switcher::client_visible(c, hub) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    /// The overlay over a 200×100 screen.
    fn overlay(name: &str, cx: &mut gpui::TestAppContext) -> gpui::Entity<SnipView> {
        let dir = std::env::temp_dir().join(format!("mandara-snip-{name}-{}", std::process::id()));
        let config = mandara_config::ConfigStore::open(dir.join("config.toml")).unwrap();
        let capture = Capture { output: "eDP-1".into(), logical: (0, 0, 200, 100), width: 200, height: 100, rgba: vec![255; 200 * 100 * 4] };
        let frozen = Arc::new(RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]));
        cx.update(|cx| {
            crate::state::init_state(config, cx);
            let hub = cx.new(|_| crate::hub::Hub::default());
            cx.set_global(crate::hub::GlobalHub(hub));
        });
        let window = cx.add_window(|_, _| gpui::Empty);
        window.update(cx, |_, window, cx| cx.new(|cx| SnipView::new(capture, frozen, None, SnipMode::Region, false, Preselect::Full, window, cx))).unwrap()
    }

    fn hidden(from: (f32, f32), to: (f32, f32)) -> Rc<Mark> {
        let mut pens = ink::Pens::last();
        pens.tool = Tool::Hide;
        Rc::new(Mark::new(Annotation { to, ..pens.start(from, 1).unwrap() }))
    }

    #[gpui::test]
    fn what_the_overlay_hides_is_hidden_in_every_mode(cx: &mut gpui::TestAppContext) {
        let view = overlay("modes", cx);
        view.update(cx, |v, cx| {
            Rc::make_mut(&mut v.marks).push(hidden((20.0, 20.0), (60.0, 40.0)));
            for mode in [SnipMode::Region, SnipMode::Screen] {
                v.set_mode(mode, cx);
                let r = v.candidate().expect("a picture to take");
                assert_eq!(v.placed_marks(r, true).len(), v.shown_marks().len(), "{mode:?}");
                assert_eq!(v.shown_marks().len(), 1, "{mode:?}");
            }
        });
    }

    #[gpui::test]
    fn a_mark_still_being_drawn_is_in_the_picture(cx: &mut gpui::TestAppContext) {
        let view = overlay("draft", cx);
        view.update(cx, |v, _| {
            v.undone.push(hidden((1.0, 1.0), (9.0, 9.0)));
            v.draft = Some(hidden((20.0, 20.0), (60.0, 40.0)));
            v.keep_draft();
            assert_eq!((v.shown_marks().len(), v.undone.len(), v.draft.is_some()), (1, 0, false));
            v.draft = Some(hidden((20.0, 20.0), (20.5, 20.0)));
            v.keep_draft();
            assert_eq!(v.shown_marks().len(), 1, "a slip of the hand hides nothing");
        });
    }

    #[test]
    fn a_toolbar_takes_two_rows_only_where_its_mode_does_not_fit() {
        let mut stacked = Stacked::default();
        assert!(!stacked.at(SnipMode::Region, 700.0));
        stacked.add(SnipMode::Region, 700.0);
        assert!(stacked.at(SnipMode::Region, 700.0));
        assert!(!stacked.at(SnipMode::Screen, 700.0), "another mode has fewer buttons");
        assert!(!stacked.at(SnipMode::Region, 900.0), "more room is measured again");
    }

    #[test]
    fn only_windows_on_screen_can_be_picked() {
        use mandara_compositor::{ClientInfo, NavigationModel, WorkspaceStatus};
        let workspace = |id, active| WorkspaceStatus { id, name: id.to_string(), active, occupied: true, urgent: false, layout: String::new() };
        let mut hub = crate::hub::Hub::default();
        hub.navigation.insert("eDP-1".into(), NavigationModel::Workspaces { workspaces: vec![workspace(1, false), workspace(2, true)] });
        let client = |tags: Vec<u32>| ClientInfo { monitor: "eDP-1".into(), tags, ..Default::default() };
        assert!(pickable(&client(vec![2]), &hub, false));
        assert!(!pickable(&client(vec![1]), &hub, false), "a window on a hidden workspace");
        assert!(!pickable(&ClientInfo { minimized: true, ..client(vec![2]) }, &hub, false));
        let special = |shown| ClientInfo { on_special: true, special_shown: shown, ..client(vec![]) };
        assert!(!pickable(&special(false), &hub, false), "a hidden special workspace");
        assert!(pickable(&special(true), &hub, false));
        assert!(pickable(&client(vec![1]), &hub, true), "a DriftWM window near an inactive bookmark");
        assert!(!pickable(&ClientInfo { minimized: true, ..client(vec![1]) }, &hub, true));
    }

    #[test]
    fn rect_from_any_drag_direction() {
        let r = Rect::from_points((50.0, 40.0), (10.0, 100.0));
        assert_eq!(r, Rect { x: 10.0, y: 40.0, w: 40.0, h: 60.0 });
        assert!(r.contains((20.0, 50.0)));
        assert!(!r.contains((5.0, 50.0)));
    }

    #[test]
    fn cursors_match_the_grip() {
        use grab::{Grip, Side::*};
        let corner = |x, y| Some(Grip::Resize { x: Some(x), y: Some(y) });
        assert_eq!(cursor_for(corner(Start, Start), false), CursorStyle::ResizeUpLeftDownRight);
        assert_eq!(cursor_for(corner(End, End), true), CursorStyle::ResizeUpLeftDownRight);
        assert_eq!(cursor_for(corner(End, Start), false), CursorStyle::ResizeUpRightDownLeft);
        assert_eq!(cursor_for(corner(Start, End), false), CursorStyle::ResizeUpRightDownLeft);
        assert_eq!(cursor_for(Some(Grip::Resize { x: Some(End), y: None }), false), CursorStyle::ResizeLeftRight);
        assert_eq!(cursor_for(Some(Grip::Resize { x: None, y: Some(Start) }), false), CursorStyle::ResizeUpDown);
        assert_eq!(cursor_for(Some(Grip::Move), false), CursorStyle::OpenHand);
        assert_eq!(cursor_for(Some(Grip::Move), true), CursorStyle::ClosedHand);
        assert_eq!(cursor_for(None, false), CursorStyle::Crosshair);
    }
}
