//! Notification center: bell with unread count in the bar (or a chip with
//! the latest notification, [`bar`]); panel and
//! sidebar card listing notifications grouped by app (app icon, count,
//! per-app clear), glass notification cards with actions and dismiss, a
//! do-not-disturb pill and clear-all. Popups (toasts) are drawn by the
//! shell host from the same state with [`notification_card`].

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, App, AppContext as _, ElementId, Entity, FontStyle, FontWeight, HighlightStyle, Div, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, UnderlineStyle, Window, div, img, prelude::FluentBuilder as _, px, size,
};
use mandara_config::alerts::NotificationDesign;
use mandara_core::{ToGpui, oklab_gradient};
use mandara_i18n::{t, tf, tk, tn};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PanelCx, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::notifications::AutoDnd;
use mandara_services::{Notification, NotificationCommand, NotificationsState, Urgency};
use mandara_theme::MandaraPalette;

use super::panel_fx::{
    self, ANGLE_DIAGONAL_DEG, ANGLE_DOWN_DEG, EXPIRY_MARGIN, header_h, LINK_H_PX, LINK_HOVER_ALPHA, pill_h_px, PanelShape, empty_state, header, pill_button, readable,
    redraw_in,
};
use crate::components::glass::Lit as _;
use crate::hub::Domains;
use super::{domain_view, domain_view_observing, json};
use crate::bidi::Bidi as _;
use crate::components::surfaces::Surface as _;
use crate::fonts::tabular_nums;
use crate::hub::hub;
use crate::icons::icon;
use crate::kit::{card, icon_button, reveal, text, tokens};

mod activation;
mod bar;
mod material;
mod swipe;

pub const ID: &str = "notifications";

const PANEL_W: f32 = 404.0;
const PAD: f32 = 14.0;
const EMPTY_H: f32 = 180.0;
/// Panel height before the first layout pass, and its cap (it scrolls).
const INITIAL_PANEL_H: f32 = 300.0;
const MAX_PANEL_H: f32 = 660.0;
/// Corner radius of the sidebar card's inner banner.
const SIDEBAR_RADIUS_PX: f32 = 14.0;
/// Cards shown per app group.
const MAX_PER_GROUP: usize = 6;
/// Action buttons shown per notification.
const MAX_ACTIONS: usize = 3;
/// Opening progress past which the panel counts as seen / below which it
/// counts as closed again.
const SEEN_PROGRESS: f32 = 0.5;
const CLOSED_PROGRESS: f32 = 0.1;

// Relative timestamps ("now", "5m", "3h", then a date).
const SECS_PER_MIN: i64 = 60;
const SECS_PER_HOUR: i64 = 3600;
const SECS_PER_DAY: i64 = 86_400;

/// Resolved notification / app icons kept (cleared when full).
const ICON_CACHE_CAP: usize = 128;
/// Cards the notification center shows per page ("Show more" adds a page;
/// the count resets when the panel closes).
const PAGE_SIZE: usize = 12;
/// Cards on the sidebar card (no paging there).
const SIDEBAR_LIMIT: usize = 6;
/// Height of the "Show more" row.
const MORE_H: f32 = 28.0;
/// Height of the inline-reply composer.
const REPLY_H: f32 = 84.0;
/// Notification images are decoded as thumbnails at most this many pixels
/// on a side (the 38 px card icon at up to 3× scale) — never full size: an
/// `image-path` hint can point at a whole screenshot.
const THUMB_PX: u32 = 128;
/// Thumbnails kept decoded (LRU; the oldest is dropped, CPU and GPU).
const THUMB_CACHE_CAP: usize = 48;
/// Thumbnails unused for this long are dropped on the next sweep.
const THUMB_IDLE: Duration = Duration::from_secs(300);

// Notification card.
fn card_radius_px() -> f32 {
    crate::m3::or(16.0, 20.0)
}
const CARD_PAD_PX: f32 = 12.0;
const CARD_GAP_PX: f32 = 12.0;
const CARD_ICON_PX: f32 = 38.0;
/// App icon corner radius as a fraction of its side; glyph fallback size.
const ICON_RADIUS_FRAC: f32 = 0.28;
const ICON_GLYPH_FRAC: f32 = 0.5;
/// Fallback icon gradient alphas `(accent, partner)`.
const ICON_FILL: (f32, f32) = (0.2, 0.1);
/// Critical notifications: coral wash `(top, bottom)` alphas.
const CRITICAL_FILL: (f32, f32) = (0.2, 0.1);
const TEXT_GAP_PX: f32 = 3.0;
const TITLE_GAP_PX: f32 = 8.0;
/// Title row keeps clear of the dismiss button.
const DISMISS_CLEARANCE_PX: f32 = 22.0;
const UNREAD_DOT_PX: f32 = 7.0;
fn plain_line_px() -> f32 {
    crate::m3::or(17.0, 18.0)
}
/// The same with Arabic vowel marks, which stand above and below the letters.
fn body_marked_line_px() -> f32 {
    crate::m3::or(21.0, 22.0)
}
const BODY_LINES_COMPACT: usize = 2;
const BODY_LINES_FULL: usize = 5;
/// Toast body lines in compact mode.
const BODY_LINES_TOAST_COMPACT: usize = 1;
/// Toast size multiplier bounds.
pub const TOAST_SCALE: (f32, f32) = (0.75, 1.5);
/// App name line above the summary.
fn app_name_text_px() -> f32 {
    text::label()
}
/// `value` hint progress bar.
const PROGRESS_H_PX: f32 = 4.0;
const PERCENT: f32 = 100.0;
const ANGLE_RIGHT_DEG: f32 = 90.0;
const ACTIONS_TOP_PX: f32 = 4.0;
const ACTION_GAP_PX: f32 = 6.0;
const ACTION_PAD_X_PX: f32 = 12.0;
/// Action button size: half a step above the label size.
fn action_text_px() -> f32 {
    text::label() + 0.5
}
const ACTION_FILL_ALPHA: f32 = 0.14;
const ACTION_HOVER_ALPHA: f32 = 0.22;
const DISMISS_INSET_PX: f32 = 6.0;
/// The header strip (`notifications.design = "strip"`): its height, leading
/// padding, picture and bare glyph, the fill of its count, and the room over
/// the title below it.
const STRIP_H_PX: f32 = 36.0;
const STRIP_PAD_PX: f32 = 10.0;
const STRIP_ICON_PX: f32 = 22.0;
const STRIP_GLYPH_SHARE: f32 = 0.72;
const STRIP_COUNT_ALPHA: f32 = 0.14;
const STRIP_TEXT_TOP_PX: f32 = 9.0;
const DISMISS_PX: f32 = 24.0;

// Card height estimate (sizes the panel before layout).
const EST_PAD_H: f32 = 24.0;
const EST_TITLE_H: f32 = 23.0;
const EST_BODY_GAP_H: f32 = 3.0;
/// Characters per body line at the card width.
const EST_CHARS_PER_LINE: f32 = 44.0;
/// The room one of them takes, and what a card has beside its text.
const EST_CHAR_PX: f32 = 6.8;
const EST_BESIDE_TEXT_PX: f32 = CARD_PAD_PX * 2.0 + CARD_ICON_PX + CARD_GAP_PX;
const EST_ACTIONS_H: f32 = 32.0;
const EST_NOTE_H: f32 = 19.0;
/// The bar and the gaps above it.
const EST_PROGRESS_H: f32 = TEXT_GAP_PX * 2.0 + PROGRESS_H_PX;
const EST_MIN_CARD_H: f32 = 62.0;
/// Gap between cards in a group.
const GROUP_GAP_PX: f32 = 6.0;

/// A sidebar narrower than this has no room for "Do not disturb" in words.
const NARROW_PX: f32 = 360.0;
/// The moon's plate while do-not-disturb is on.
const DND_FILL_ALPHA: f32 = 0.16;
// Group header.
fn group_head_h() -> f32 {
    crate::m3::or(22.0, 28.0)
}
const GROUP_HEAD_GAP_PX: f32 = 8.0;
fn group_head_pad_x_px() -> f32 {
    4.0
}
const GROUP_ICON_PX: f32 = 16.0;
const GROUP_ICON_RADIUS_PX: f32 = 4.0;
const GROUP_GLYPH_PX: f32 = 13.0;
fn group_app_text_px() -> f32 {
    text::label() + 0.5
}
const COUNT_PAD_X_PX: f32 = 6.0;
const COUNT_TEXT_PX: f32 = 10.0;
const COUNT_FILL_ALPHA: f32 = 0.07;
const CLEAR_PAD_X_PX: f32 = 8.0;

// Header controls and the "another daemon" banner.
const CONTROLS_GAP_PX: f32 = 6.0;
fn clear_all_px() -> f32 {
    crate::m3::or(30.0, 36.0)
}
const BANNER_H: f32 = 56.0;
const BANNER_PAD_X_PX: f32 = 12.0;
const BANNER_PAD_Y_PX: f32 = 9.0;
const BANNER_GAP_PX: f32 = 10.0;
const BANNER_FILL_ALPHA: f32 = 0.12;
const BANNER_ICON_PX: f32 = 15.0;

// Bar item (its unread count: `crate::bar::badge`).
const BAR_ICON_PX: f32 = 15.0;

pub fn send(cx: &mut App, command: NotificationCommand) {
    let _ = try_send(cx, command);
}

/// [`send`], and whether the service took it: `false` when it isn't running
/// or too much is waiting there.
#[must_use]
pub fn try_send(cx: &mut App, command: NotificationCommand) -> bool {
    hub(cx).read(cx).notification_service.as_ref().is_some_and(|s| s.try_send(command).is_ok())
}

/// Runs an action of the shell's own notifications (posted with
/// `PostActions`): the shell is their app, so it answers them itself. An
/// Install action is answered only on notification `id` when the shell
/// posted it ([`crate::companion_restore::install`]).
fn shell_action(id: u32, key: &str, cx: &mut App) {
    if key == super::adhan::STOP_ACTION {
        super::adhan::stop(cx);
    } else if !super::jannah::answer_notification(id, key, cx) {
        crate::companion_restore::install(id, key, cx);
    }
}

/// A notification id from a command argument (ids are `u32` on D-Bus).
fn notification_id(n: i64) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| format!("invalid notification id {n}"))
}

fn request(cx: &mut App, command: NotificationCommand) -> Result<Output, String> {
    let s = hub(cx).read(cx).notification_service.clone().ok_or("notification service unavailable")?;
    Ok(Output::Pending(s.request(command)))
}

pub fn ago(ts: i64) -> String {
    let secs = Local::now().timestamp() - ts;
    match secs {
        ..SECS_PER_MIN => t("now").to_string(),
        SECS_PER_MIN..SECS_PER_HOUR => tf("{n}m", &[("n", &(secs / SECS_PER_MIN))]),
        SECS_PER_HOUR..SECS_PER_DAY => tf("{n}h", &[("n", &(secs / SECS_PER_HOUR))]),
        _ => Local.timestamp_opt(ts, 0).single().map(|d| d.format("%d %b").to_string()).unwrap_or_default(),
    }
}

/// Seconds until the [`ago`] label of a notification `age` seconds old
/// next changes (`None` once it shows a date, which never ticks).
fn next_label_change(age: i64) -> Option<i64> {
    match age.max(0) {
        a @ ..SECS_PER_HOUR => Some(SECS_PER_MIN - a % SECS_PER_MIN),
        a @ SECS_PER_HOUR..SECS_PER_DAY => Some(SECS_PER_HOUR - a % SECS_PER_HOUR),
        _ => None,
    }
}

/// How long until the soonest relative timestamp in `items` changes. Views
/// re-render then (only while visible) instead of on a fixed timer that
/// also runs while hidden.
fn relabel_delay(items: &[Notification]) -> Option<Duration> {
    let now = Local::now().timestamp();
    items.iter().filter_map(|n| next_label_change(now - n.timestamp)).min().map(|secs| Duration::from_secs(secs.unsigned_abs()) + EXPIRY_MARGIN)
}

thread_local! {
    /// `(icon, app)` hash → resolved image path. Theme lookups read files
    /// (GTK settings, icon dirs), so they must not run per card per frame.
    static ICONS: RefCell<HashMap<u64, Option<Arc<Path>>>> = RefCell::new(HashMap::new());
}

/// Cached icon resolution for a notification icon spec and its app.
fn resolve_icon(spec: &str, app: &str) -> Option<Arc<Path>> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (spec, app).hash(&mut h);
    let key = h.finish();
    if let Some(hit) = ICONS.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let found = if spec.starts_with('/') {
        Path::new(spec).exists().then(|| Arc::from(Path::new(spec)))
    } else {
        crate::apps::icon_for_name_or_app(spec, [app]).map(|r| Arc::from(r.path.as_path()))
    };
    // A file that is not there yet (a screenshot tool posts `image-path`
    // before writing it) is looked up again next time: a stat is cheap, and
    // a cached miss would hide the icon until the cache wraps.
    if found.is_none() && spec.starts_with('/') {
        return None;
    }
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= ICON_CACHE_CAP {
            c.clear();
        }
        c.insert(key, found.clone());
    });
    found
}

/// Decodes an image file into a small BGRA thumbnail (runs on GPUI's
/// background executor through the asset cache).
struct Thumbnail;

impl gpui::Asset for Thumbnail {
    type Source = Arc<Path>;
    type Output = Result<Arc<gpui::RenderImage>, gpui::ImageCacheError>;

    #[allow(clippy::manual_async_fn, reason = "an `async fn` would borrow the `&mut App` argument; GPUI needs a 'static future")]
    fn load(source: Self::Source, _: &mut App) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            let fail = |e: String| gpui::ImageCacheError::Asset(SharedString::from(e));
            let mut thumb = mandara_media::picture::small(&source, THUMB_PX).map_err(|e| fail(format!("{}: {e}", source.display())))?.into_rgba8();
            // GPUI's renderer expects BGRA.
            for px in thumb.pixels_mut() {
                px.0.swap(0, 2);
            }
            Ok(Arc::new(gpui::RenderImage::new(smallvec::smallvec![image::Frame::new(thumb)])))
        }
    }
}

/// A decoded notification image: a raster file as a [`Thumbnail`], or a
/// vector (or carried) icon rendered at the device-pixel edge it is drawn at
/// ([`crate::icon_raster::SizedIcon`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum ThumbKey {
    Raster(Arc<Path>),
    Vector(Arc<Path>, u32),
}

impl ThumbKey {
    /// The key `path` drawn `size_px` logical px wide on a `scale` output
    /// decodes under. An SVG renders at that size: GPUI's own loader
    /// renders it at twice its canvas (a 512 px app icon became a 4 MiB
    /// bitmap kept for a 38 px card icon).
    fn new(path: &Arc<Path>, size_px: f32, scale: f32) -> Self {
        // An icon Mandara carries is no file: only the sized decoder has it.
        let carried = crate::launcher_art::partner_asset(path).is_some();
        if carried || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz")) {
            Self::Vector(path.clone(), crate::icon_raster::edge_for(size_px, scale))
        } else {
            Self::Raster(path.clone())
        }
    }
}

thread_local! {
    /// Thumbnails in use, least recently used first, with their last use.
    static THUMBS: RefCell<VecDeque<(ThumbKey, Instant)>> = RefCell::new(VecDeque::with_capacity(THUMB_CACHE_CAP));
}

/// Drops a thumbnail from GPUI's asset cache and every window's atlas.
fn evict_thumbnail(key: &ThumbKey, cx: &mut App) {
    match key {
        ThumbKey::Raster(path) => {
            if let Some(Ok(image)) = cx.fetch_asset::<Thumbnail>(path) {
                cx.drop_image(image, None);
            }
            cx.remove_asset::<Thumbnail>(path);
        }
        ThumbKey::Vector(path, edge) => crate::icon_raster::forget_cached_edge(path, *edge, cx),
    }
}

/// Marks `key` used now; evicts idle thumbnails and the oldest beyond the cap.
fn touch_thumbnail(key: &ThumbKey, cx: &mut App) {
    let now = Instant::now();
    let evicted: Vec<ThumbKey> = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        match t.iter().position(|(k, _)| k == key) {
            Some(i) => {
                if let Some(mut entry) = t.remove(i) {
                    entry.1 = now;
                    t.push_back(entry);
                }
            }
            None => t.push_back((key.clone(), now)),
        }
        let mut out = Vec::new();
        while t.len() > THUMB_CACHE_CAP || t.front().is_some_and(|(_, used)| now.duration_since(*used) > THUMB_IDLE) {
            match t.pop_front() {
                Some((k, _)) => out.push(k),
                None => break,
            }
        }
        out
    });
    for k in &evicted {
        evict_thumbnail(k, cx);
    }
}

/// The sidebar closed: with no notification list or popup left on screen,
/// the thumbnails its cards decoded leave the asset cache and the atlas
/// (they would otherwise wait for the next render to age out).
fn release_card(cx: &mut App) {
    if crate::toasts::list_on_screen(cx) || hub(cx).read(cx).notifications.items.iter().any(|n| n.popup) {
        return;
    }
    let all: Vec<ThumbKey> = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        let all = t.drain(..).map(|(key, _)| key).collect();
        t.shrink_to(THUMB_CACHE_CAP);
        all
    });
    for key in &all {
        evict_thumbnail(key, cx);
    }
}

/// An image source that decodes `path` for `size_px` logical px: a raster
/// file as a bounded thumbnail, an SVG rendered at its drawn size.
fn thumbnail_source(path: Arc<Path>, size_px: f32) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(move |window, cx| {
        let key = ThumbKey::new(&path, size_px, window.scale_factor());
        touch_thumbnail(&key, cx);
        match key {
            ThumbKey::Raster(path) => window.use_asset::<Thumbnail>(&path, cx),
            ThumbKey::Vector(path, edge) => window.use_asset::<crate::icon_raster::SizedIcon>(&crate::icon_raster::IconKey { path, edge }, cx),
        }
    }))
}

/// Icon for a notification: a file path / URI, a theme icon name, or the
/// app's icon, falling back to a bell.
pub fn notification_icon(n: &Notification, size_px: f32, palette: &MandaraPalette) -> AnyElement {
    let path = n.icon.strip_prefix("file://").unwrap_or(&n.icon);
    match resolve_icon(path, &n.app_name) {
        // The image carries the radius itself (parents clip rectangles only).
        Some(p) => img(thumbnail_source(p, size_px)).size(px(size_px)).flex_none().rounded(px(crate::style::radius(size_px * ICON_RADIUS_FRAC))).object_fit(ObjectFit::Cover).into_any_element(),
        // Shell-posted notifications name a Mandara icon (e.g. "timer").
        None => {
            let (accent, name) = (readable(palette.primary, palette), glyph_of(path));
            if let Some(badge) = crate::components::badges::badge(crate::style::badge_shape(), name, name, palette.primary, size_px, palette) {
                return badge.into_any_element();
            }
            div()
                .size(px(size_px))
                .flex_none()
                .rounded(px(crate::style::radius(size_px * ICON_RADIUS_FRAC)))
                .bg(oklab_gradient(ANGLE_DIAGONAL_DEG, accent.with_alpha(ICON_FILL.0), panel_fx::partner(accent).with_alpha(ICON_FILL.1)))
                .row()
                .items_center()
                .justify_center()
                .child(icon(name, size_px * ICON_GLYPH_FRAC, accent))
                .into_any_element()
        }
    }
}

/// The line height `body` needs.
fn body_line_px(body: &str) -> f32 {
    if body.chars().any(|c| matches!(c, '\u{064B}'..='\u{0652}' | '\u{0670}')) { body_marked_line_px() } else { plain_line_px() }
}

/// The most lines `n`'s body may take; `None` for one that is never cut.
fn lines(n: &Notification, style: &CardStyle) -> Option<usize> {
    (!n.whole).then_some(style.body_lines)
}

/// Whether a text of the shell's own goes on where its notification opens
/// it: the button that says so is then always there.
fn goes_on(n: &Notification) -> bool {
    n.whole && n.body.ends_with('…')
}

/// The columns `text` takes in a line: none for a mark on a letter, two for
/// a wide letter.
fn columns(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => 0,
            '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FF60}' => 2,
            _ => 1,
        })
        .sum()
}

/// How much taller than a common card `n` may be, `width` logical px wide:
/// the lines of a body that is never cut, and its note.
pub fn extra_height(n: &Notification, width: f32) -> f32 {
    if !n.whole {
        return 0.0;
    }
    let per_line = ((width - EST_BESIDE_TEXT_PX) / EST_CHAR_PX).max(1.0);
    // Lines end at whole words: one more than the letters alone would fill.
    let lines = (columns(&n.body) as f32 / per_line).ceil() + 1.0;
    let note = if n.note.is_empty() { 0.0 } else { EST_NOTE_H };
    (lines - BODY_LINES_COMPACT as f32).max(0.0) * body_line_px(&n.body) + note
}

/// How a card draws: the panel and sidebar list, or a popup toast.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CardStyle {
    /// Body lines before it clamps.
    pub body_lines: usize,
    /// Size multiplier (toasts follow `notifications.scale`).
    pub scale: f32,
    pub show_actions: bool,
    pub show_app_name: bool,
    /// Bold / italic / links from `body-markup`.
    pub markup: bool,
    /// Privacy mode: the body stays hidden (toasts).
    pub hide_body: bool,
    /// Clicking the body invokes the sender's default action or opens its app.
    pub click_action: bool,
    /// `notifications.design`.
    pub design: NotificationDesign,
    /// The card's place in a list whose rows are one block: `(index, count)`.
    pub place: Option<(usize, usize)>,
}

impl CardStyle {
    /// The notification center and sidebar.
    pub fn list(cfg: &mandara_config::alerts::NotificationsConfig) -> Self {
        Self { body_lines: BODY_LINES_COMPACT, scale: 1.0, show_actions: true, show_app_name: crate::style::notification_design() == NotificationDesign::Strip, markup: cfg.markup, hide_body: false, click_action: true, design: crate::style::notification_design(), place: None }
    }

    /// Popup toasts.
    pub fn toast(cfg: &mandara_config::alerts::NotificationsConfig) -> Self {
        Self {
            body_lines: if cfg.compact { BODY_LINES_TOAST_COMPACT } else { BODY_LINES_COMPACT },
            scale: cfg.scale.clamp(TOAST_SCALE.0, TOAST_SCALE.1),
            show_actions: cfg.show_actions,
            show_app_name: cfg.show_app_name,
            markup: cfg.markup,
            hide_body: cfg.privacy,
            click_action: cfg.click_action,
            design: cfg.design,
            place: None,
        }
    }
}

/// Whether `n`'s body is wrapped by the shell's paragraphs, not GPUI's: its
/// own words (a verse, a hadith) end on a whole word, and in Arabic the rows
/// of an English text line up at the right without the space they end with.
fn own_rows(n: &Notification) -> bool {
    (n.own && !n.whole) || (crate::bidi::rtl() && !crate::bidi::text_is_rtl(&n.body))
}

/// The body with its markup spans as GPUI highlights; links are tinted and
/// underlined. Clicking the body opens the app or its advertised default
/// target, where the user can follow the link.
fn body_text(n: &Notification, accent: mandara_theme::Color, markup: bool) -> AnyElement {
    if !markup || n.markup.is_empty() {
        if own_rows(n) {
            return crate::bidi::clamped_paragraph(n.body.clone());
        }
        return crate::bidi::paragraph(n.body.clone());
    }
    let len = n.body.len();
    let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = n
        .markup
        .iter()
        .filter(|s| s.start < s.end && s.end <= len && n.body.is_char_boundary(s.start) && n.body.is_char_boundary(s.end))
        .map(|s| {
            let mut style = HighlightStyle::default();
            if s.bold {
                style.font_weight = Some(FontWeight::BOLD);
            }
            if s.italic {
                style.font_style = Some(FontStyle::Italic);
            }
            if s.underline || s.link.is_some() {
                style.underline = Some(UnderlineStyle { thickness: px(1.0), color: None, wavy: false });
            }
            if s.link.is_some() {
                style.color = Some(accent.hsla());
            }
            (s.start..s.end, style)
        })
        .collect();
    crate::bidi::styled_paragraph(n.body.clone(), highlights)
}

/// One notification card (shared by the panel and the sidebar).
pub fn notification_card(n: &Notification, palette: &MandaraPalette, compact: bool, place: Option<(usize, usize)>) -> AnyElement {
    let cfg = mandara_config::alerts::NotificationsConfig::default();
    let mut style = CardStyle { place, ..CardStyle::list(&cfg) };
    if !compact {
        style.body_lines = BODY_LINES_FULL;
    }
    notification_card_styled(n, palette, &style)
}

/// A notification in `design`, a picture for Studio: nothing in it can be
/// pressed.
pub fn sample(design: NotificationDesign, scale: f32, palette: &MandaraPalette) -> AnyElement {
    let n = Notification {
        id: u32::MAX,
        app_name: t("Calendar").into(),
        icon: "calendar".into(),
        summary: t("Lunch").into(),
        timestamp: Local::now().timestamp(),
        read: true,
        ..Default::default()
    };
    let style = CardStyle { scale, show_app_name: true, click_action: false, design, ..CardStyle::list(&Default::default()) };
    div().relative().w_full().child(notification_card_styled(&n, palette, &style)).child(div().absolute().top_0().left_0().size_full().occlude()).into_any_element()
}

/// One notification card drawn with `style` (toasts use their settings).
pub fn notification_card_styled(n: &Notification, palette: &MandaraPalette, style: &CardStyle) -> AnyElement {
    let id = n.id;
    let s = style.scale;
    let z = |v: f32| px(v * s);
    let critical = n.urgency == Urgency::Critical;
    if crate::m3::on() && style.design == NotificationDesign::Classic {
        return material::card(n, palette, style);
    }
    let accent = readable(palette.primary, palette);
    let mut actions = div().row().flex_wrap().gap(z(ACTION_GAP_PX));
    let reply = n.can_reply();
    for (i, (key, label)) in n.actions.iter().filter(|(k, _)| k != "default" && k != mandara_services::notifications::INLINE_REPLY).take(MAX_ACTIONS).enumerate() {
        let key = key.clone();
        // An action button in the button design picked under Themes →
        // Components (tonal in the accent, as always).
        let action_id = ElementId::NamedChild(Arc::new(ElementId::from(("act", id))), SharedString::from(i.to_string()));
        let ink = crate::components::buttons::Ink { bg: Some(accent.with_alpha(ACTION_FILL_ALPHA)), hover: accent.with_alpha(ACTION_HOVER_ALPHA), outline: None };
        let el = div().id(action_id.clone()).px(z(ACTION_PAD_X_PX)).h(z(pill_h_px()));
        let el = crate::components::buttons::designed(el, action_id, f32::from(z(pill_h_px())), false, ink, Some(palette), |el| {
            el.rounded_full().bg(accent.with_alpha(ACTION_FILL_ALPHA).hsla()).hover(move |s| s.bg(accent.with_alpha(ACTION_HOVER_ALPHA).hsla()))
        });
        actions = actions.child(
            el.row()
                .items_center()
                .cursor_pointer()
                .text_color(accent.hsla())
                .text_size(z(action_text_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.clone())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    shell_action(id, &key, cx);
                    let token = cx.activation_token();
                    send(cx, NotificationCommand::Invoke { id, action: key.clone(), token })
                }),
        );
    }
    if reply {
        // Inline replies are typed in the notification center.
        // An outlined button in the current button design.
        let reply_id = ElementId::from(("reply", id));
        let ink = crate::components::buttons::Ink { bg: None, hover: accent.with_alpha(ACTION_FILL_ALPHA), outline: Some(accent.with_alpha(ACTION_HOVER_ALPHA)) };
        let el = div().id(reply_id.clone()).px(z(ACTION_PAD_X_PX)).h(z(pill_h_px()));
        let el = crate::components::buttons::designed(el, reply_id, f32::from(z(pill_h_px())), false, ink, Some(palette), |el| {
            el.rounded_full().border_1().border_color(accent.with_alpha(ACTION_HOVER_ALPHA).hsla()).hover(move |s| s.bg(accent.with_alpha(ACTION_FILL_ALPHA).hsla()))
        });
        actions = actions.child(
            el.row()
                .items_center()
                .gap(z(TITLE_GAP_PX / 2.0))
                .cursor_pointer()
                .text_color(accent.hsla())
                .text_size(z(action_text_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("Reply"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    begin_reply(id, cx);
                }),
        );
    }
    let has_actions = (style.show_actions || goes_on(n)) && (reply || n.actions.iter().any(|(k, _)| k != "default"));
    let can_open = style.click_action && activation::available(n);
    let target = activation::Source::from(n);
    let base = panel_fx::glass_card(palette).rounded(z(card_radius_px()));
    let base = if critical {
        base.bg(oklab_gradient(ANGLE_DOWN_DEG, palette.urgent_coral.with_alpha(CRITICAL_FILL.0), palette.urgent_coral.with_alpha(CRITICAL_FILL.1)))
    } else {
        base
    };
    // A list design rounds the cards of one app as a block.
    let base = match style.place.filter(|_| crate::style::list_design() != crate::components::ListDesign::Classic) {
        Some((i, count)) => base.with_corners(crate::components::lists::corners(crate::style::list_design(), i, count, crate::style::radius_scale())),
        None => base,
    };
    let show_body = !n.body.is_empty() && !style.hide_body;
    let base = base
        .id(("notification", id))
        .relative()
        .text_start()
        .when(can_open, |el| el.cursor_pointer())
        .on_click(move |_, _, cx| {
            if can_open { activation::open(target.clone(), cx); }
        });
    let title = || div().flex_1().min_w(px(0.0)).truncate().font_weight(FontWeight::SEMIBOLD).text_size(z(text::body())).text_color(palette.on_surface.hsla()).child(crate::bidi::paragraph(n.summary.clone()));
    let count = |fill: mandara_theme::Color, ink: mandara_theme::Color| div().flex_none().px(z(COUNT_PAD_X_PX)).rounded_full().bg(fill.hsla()).text_size(z(COUNT_TEXT_PX)).font_features(tabular_nums()).text_color(ink.hsla()).child(format!("×{}", n.repeats + 1));
    let dismiss = |ink: mandara_theme::Color, side: f32| icon_button(("dismiss", id), "close", side * s, ink, None, move |_, cx| {
        cx.stop_propagation();
        send(cx, NotificationCommand::Dismiss(id))
    });
    // The words under the title, the progress and the buttons.
    let rest = |el: Div| {
        el
                .when(show_body, |el| {
                    el.child(div().text_size(z(text::body_s())).line_height(z(body_line_px(&n.body))).text_color(palette.on_surface_variant.hsla()).when_some(lines(n, style), |el, most| el.clamp_text(most)).child(body_text(n, accent, style.markup)))
                })
                .when(!n.note.is_empty() && !style.hide_body, |el| {
                    el.child(div().text_size(z(text::label())).text_color(palette.on_surface_variant.hsla()).child(crate::bidi::paragraph(n.note.clone())))
                })
                .when_some(n.progress, |el, pct| {
                    let v = f32::from(pct) / PERCENT;
                    // The progress design picked under Themes → Components.
                    let design = crate::style::progress_design();
                    if design != crate::components::ProgressDesign::Classic {
                        return el.child(div().mt(z(TEXT_GAP_PX)).w_full().child(crate::components::progress::bar(v, f32::from(z(PROGRESS_H_PX)), accent, panel_fx::partner(accent), palette.on_surface.with_alpha(COUNT_FILL_ALPHA), design)));
                    }
                    el.child(
                        div()
                            .mt(z(TEXT_GAP_PX))
                            .w_full()
                            .h(z(PROGRESS_H_PX))
                            .rounded_full()
                            .bg(palette.on_surface.with_alpha(COUNT_FILL_ALPHA).hsla())
                            .row()
                            .child(div().h_full().w(gpui::relative(v)).rounded_full().bg(oklab_gradient(ANGLE_RIGHT_DEG, accent, panel_fx::partner(accent)))),
                    )
                })
                .when(has_actions, |el| el.child(div().pt(z(ACTIONS_TOP_PX)).child(actions)))
    };
    if style.design == NotificationDesign::Strip {
        let (plate, ink) = crate::components::badges::container(if critical { palette.urgent_coral } else { palette.primary }, palette.is_dark);
        let app = strip_name(n, style);
        let strip = div()
            .h(z(STRIP_H_PX))
            .flex_none()
            .pad_start(z(STRIP_PAD_PX))
            .pad_end(z(DISMISS_INSET_PX))
            .row()
            .items_center()
            .gap(z(TITLE_GAP_PX))
            .bg(plate.hsla())
            .text_color(ink.hsla())
            .child(strip_icon(n, STRIP_ICON_PX * s, plate, ink))
            .child(div().flex_1().min_w(px(0.0)).truncate().text_size(z(text::body_s())).font_weight(FontWeight::SEMIBOLD).children(app))
            .when(n.repeats > 0, |el| el.child(count(ink.with_alpha(STRIP_COUNT_ALPHA), ink)))
            .when(!n.read, |el| el.child(div().size(z(UNREAD_DOT_PX)).flex_none().rounded_full().bg(ink.hsla())))
            .child(div().flex_none().text_size(z(text::label())).font_features(tabular_nums()).child(ago(n.timestamp)))
            .child(dismiss(ink, DISMISS_PX));
        return crate::style::ClipRounded::clip_rounded(base)
            .flex()
            .flex_col()
            .child(strip)
            .child(rest(div().px(z(CARD_PAD_PX)).pt(z(STRIP_TEXT_TOP_PX)).pb(z(CARD_PAD_PX)).min_w(px(0.0)).flex().flex_col().gap(z(TEXT_GAP_PX)).child(div().row().child(title()))))
            .into_any_element();
    }
    base.p(z(CARD_PAD_PX))
        .row()
        .gap(z(CARD_GAP_PX))
        .child(notification_icon(n, CARD_ICON_PX * s, palette))
        .child(rest(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(z(TEXT_GAP_PX))
                .when(style.show_app_name && !n.app_name.is_empty(), |el| {
                    el.child(div().pad_end(z(DISMISS_CLEARANCE_PX)).truncate().text_size(z(app_name_text_px())).font_weight(FontWeight::MEDIUM).text_color(palette.on_surface_variant.hsla()).child(n.app_name.clone()))
                })
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(z(TITLE_GAP_PX))
                        .pad_end(z(DISMISS_CLEARANCE_PX))
                        .when(!n.read, |el| el.child(div().size(z(UNREAD_DOT_PX)).flex_none().rounded_full().bg(accent.hsla())))
                        .child(title())
                        .when(n.repeats > 0, |el| el.child(count(palette.on_surface.with_alpha(COUNT_FILL_ALPHA), palette.on_surface_variant)))
                        .child(div().text_size(z(text::label())).font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(ago(n.timestamp))),
                ),
        ))
        .child(div().absolute().top(z(DISMISS_INSET_PX)).inset_end(z(DISMISS_INSET_PX)).child(dismiss(palette.on_surface_variant, DISMISS_PX)))
        .into_any_element()
}

/// The app a strip names, where the card's settings show it.
fn strip_name(n: &Notification, style: &CardStyle) -> Option<SharedString> {
    style.show_app_name.then(|| if n.app_name.is_empty() { t("System").into() } else { n.app_name.clone().into() })
}

/// The picture at the head of a strip: the app's own icon, or a badge in the
/// strip's own tones the other way round.
fn strip_icon(n: &Notification, side: f32, plate: mandara_theme::Color, ink: mandara_theme::Color) -> AnyElement {
    use crate::components::badges;
    let path = n.icon.strip_prefix("file://").unwrap_or(&n.icon);
    if let Some(p) = resolve_icon(path, &n.app_name) {
        return img(thumbnail_source(p, side)).size(px(side)).flex_none().rounded(px(crate::style::radius(side * ICON_RADIUS_FRAC))).object_fit(ObjectFit::Cover).into_any_element();
    }
    let name = glyph_of(path);
    match badges::shape(crate::style::badge_shape(), name) {
        Some(shape) => badges::plate(shape, side, ink, icon(name, side * badges::GLYPH_SHARE, plate)).into_any_element(),
        None => icon(name, side * STRIP_GLYPH_SHARE, ink).into_any_element(),
    }
}

/// The Mandara icon a notification of the shell's own names, or a bell.
fn glyph_of(path: &str) -> &'static str {
    crate::icons::ICON_NAMES.iter().find(|n| **n == path).copied().unwrap_or("bell")
}

/// How much taller a card is in `design` than a plain one.
pub fn strip_extra(design: NotificationDesign) -> f32 {
    match design {
        NotificationDesign::Classic => 0.0,
        NotificationDesign::Strip => STRIP_H_PX + STRIP_TEXT_TOP_PX - CARD_PAD_PX,
    }
}

/// Rough rendered height of a card (for sizing the panel to its content).
fn card_height(n: &Notification) -> f32 {
    if crate::m3::on() && crate::style::notification_design() == NotificationDesign::Classic {
        return material::card_height(n);
    }
    let body = if n.body.is_empty() {
        0.0
    } else {
        // At least one line and, but for a text that is never cut, at most
        // the compact clamp.
        let most = if n.whole { f32::INFINITY } else { BODY_LINES_COMPACT as f32 };
        EST_BODY_GAP_H + body_line_px(&n.body) * (columns(&n.body) as f32 / EST_CHARS_PER_LINE).ceil().clamp(1.0, most)
    };
    let actions = if n.actions.iter().any(|(k, _)| k != "default") { EST_ACTIONS_H } else { 0.0 };
    let note = if n.note.is_empty() { 0.0 } else { EST_NOTE_H };
    let progress = if n.progress.is_some() { EST_PROGRESS_H } else { 0.0 };
    let card = (EST_PAD_H + EST_TITLE_H + body + note + progress + actions).max(EST_MIN_CARD_H);
    card + strip_extra(crate::style::notification_design())
}

fn group_header(gi: usize, app: &str, list: &[&Notification], palette: &MandaraPalette) -> impl IntoElement {
    let app_clear = app.to_string();
    let accent = readable(palette.primary, palette);
    let app_icon = list.first().and_then(|n| resolve_icon("", &n.app_name));
    div()
        .h(px(group_head_h()))
        .row()
        .items_center()
        .gap(px(GROUP_HEAD_GAP_PX))
        .px(px(group_head_pad_x_px()))
        .child(match app_icon {
            Some(p) => img(thumbnail_source(p, GROUP_ICON_PX)).size(px(GROUP_ICON_PX)).flex_none().rounded(px(crate::style::radius(GROUP_ICON_RADIUS_PX))).object_fit(ObjectFit::Contain).into_any_element(),
            None => icon("bell", GROUP_GLYPH_PX, palette.on_surface_variant).into_any_element(),
        })
        .child(div().text_size(px(group_app_text_px())).font_weight(FontWeight::SEMIBOLD).text_color(palette.on_surface_variant.hsla()).child(if app.is_empty() {
            SharedString::from(t("System"))
        } else {
            SharedString::from(app.to_string())
        }))
        .child(
            div()
                .px(px(COUNT_PAD_X_PX))
                .rounded_full()
                .bg(palette.on_surface.with_alpha(COUNT_FILL_ALPHA).hsla())
                .text_size(px(COUNT_TEXT_PX))
                .font_features(tabular_nums())
                .text_color(palette.on_surface_variant.hsla())
                .child(list.len().to_string()),
        )
        .child(div().flex_1())
        .child(
            div()
                .id(("clear-app", gi))
                .px(px(CLEAR_PAD_X_PX))
                .h(px(LINK_H_PX))
                .rounded_full()
                .row()
                .items_center()
                .text_size(px(text::label()))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .text_color(accent.hsla())
                .hover(move |s| s.bg(accent.with_alpha(LINK_HOVER_ALPHA).hsla()))
                .lit_button(LINK_H_PX)
                .child(t("Clear"))
                .on_click(move |_, _, cx| send(cx, NotificationCommand::DismissApp(app_clear.clone()))),
        )
}

/// How many notifications there are, in words.
pub(crate) fn count_label(n: usize) -> String {
    tn("1 notification", "{n} notifications", n, &[("n", &n)])
}

/// How many of them are unread, in words.
pub(crate) fn unread_label(n: usize) -> String {
    tn("1 unread notification", "{n} unread notifications", n, &[("n", &n)])
}

/// What the list's header says under its title.
fn subtitle(state: &NotificationsState) -> SharedString {
    let unread = state.unread();
    if state.dnd && let Some(until) = state.dnd_until {
        tf("Do not disturb until {time}", &[("time", &Local.timestamp_opt(until, 0).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default())]).into()
    } else if state.dnd {
        t("Do not disturb is on").into()
    } else if let Some(reason) = state.auto_dnd.first() {
        auto_reason(*reason).into()
    } else if state.items.is_empty() {
        t("You're all caught up").into()
    } else if unread > 0 {
        tn("1 unread", "{n} unread", unread, &[("n", &unread)]).into()
    } else {
        count_label(state.items.len()).into()
    }
}

/// The grouped list used by the panel and the sidebar card, showing at
/// most `limit` cards. Returns the element, its estimated height and
/// whether more cards exist past the limit.
fn center(state: &NotificationsState, palette: &MandaraPalette, p: Option<&PanelCx>, radius: f32, limit: usize, narrow: bool, swipe: Option<&swipe::Frame>) -> (AnyElement, f32, bool) {
    let dnd = state.dnd;
    let quiet = state.quiet();
    let accent = readable(palette.primary, palette);
    let controls = div()
        .row()
        .items_center()
        .gap(px(CONTROLS_GAP_PX))
        .child({
            let color = if dnd { accent } else { palette.on_surface_variant };
            let toggle = move |_: &mut Window, cx: &mut App| send(cx, NotificationCommand::SetDnd(!dnd));
            // The moon alone leaves a narrow sidebar room for the heading.
            if narrow {
                icon_button("notif-dnd", "moon", clear_all_px(), color, dnd.then(|| color.with_alpha(DND_FILL_ALPHA)), toggle).into_any_element()
            } else {
                pill_button("notif-dnd", Some("moon"), t("Do not disturb"), color, palette, toggle).into_any_element()
            }
        })
        .when(!state.items.is_empty(), |el| el.child(icon_button("notif-clear", "trash", clear_all_px(), palette.on_surface_variant, None, |_, cx| send(cx, NotificationCommand::DismissAll))));
    let head = header(if quiet { "moon" } else { "bell" }, accent, t("Notifications"), subtitle(state), palette, Some(controls.into_any_element()));
    let mut h = header_h();
    let mut col = div().flex().flex_col().gap(px(tokens::MD)).child(match p {
        Some(p) => reveal(p, 0, head),
        None => head.into_any_element(),
    });
    if !state.active {
        h += tokens::MD + BANNER_H;
        col = col.child(
            div()
                .px(px(BANNER_PAD_X_PX))
                .py(px(BANNER_PAD_Y_PX))
                .rounded(px(radius))
                .bg(palette.warning_amber.with_alpha(BANNER_FILL_ALPHA).hsla())
                .row()
                .gap(px(BANNER_GAP_PX))
                .child(icon("bell", BANNER_ICON_PX, readable(palette.warning_amber, palette)))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(text::body_s()))
                        .text_color(palette.on_surface_variant.hsla())
                        .child(crate::bidi::paragraph(t("Another notification daemon (e.g. mako) is running. Mandara takes over app notifications as soon as it exits."))),
                ),
        );
    }
    if state.items.is_empty() {
        h += tokens::MD + EMPTY_H;
        let empty = empty_state("bell", t("Nothing new"), t("Notifications from your apps land here"), EMPTY_H, palette);
        return (col.child(empty).into_any_element(), h, false);
    }
    // Group by app, preserving newest-first order of first appearance.
    let mut groups: Vec<(&str, Vec<&Notification>)> = Vec::new();
    for n in &state.items {
        match groups.iter_mut().find(|(app, _)| *app == n.app_name) {
            Some((_, list)) => list.push(n),
            None => groups.push((&n.app_name, vec![n])),
        }
    }
    let mut budget = limit;
    let mut hidden = false;
    for (gi, (app, list)) in groups.into_iter().enumerate() {
        let take = list.len().min(MAX_PER_GROUP).min(budget);
        hidden |= take < list.len().min(MAX_PER_GROUP);
        if take == 0 {
            continue;
        }
        budget -= take;
        let shown = &list[..take];
        h += tokens::MD + group_head_h() + shown.iter().map(|n| card_height(n) + GROUP_GAP_PX).sum::<f32>();
        let mut group = div().flex().flex_col().gap(px(GROUP_GAP_PX)).child(group_header(gi, app, &list, palette));
        // In a list design the cards of an app are its rows.
        let lists = crate::style::list_design();
        let pull = if lists == crate::components::ListDesign::Grouped { crate::components::lists::gap(lists) - GROUP_GAP_PX } else { 0.0 };
        h += pull * (take - 1) as f32;
        for (i, n) in shown.iter().enumerate() {
            let card = notification_card(n, palette, true, Some((i, take)));
            let card = if i > 0 && pull != 0.0 { div().mt(px(pull)).child(card).into_any_element() } else { card };
            group = group.child(match swipe {
                Some(swipe) => swipe.card(n.id, card),
                None => card,
            });
        }
        col = col.child(match p {
            Some(p) => reveal(p, gi + 1, group),
            None => group.into_any_element(),
        });
    }
    (col.into_any_element(), h, hidden)
}

/// The "Show more" row under a paged list.
fn show_more(shown: Rc<Cell<usize>>, palette: &MandaraPalette, window: &Window) -> AnyElement {
    let view = window.current_view();
    let accent = readable(palette.primary, palette);
    div()
        .h(px(MORE_H))
        .row()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("notif-more")
                .px(px(CLEAR_PAD_X_PX))
                .h(px(LINK_H_PX))
                .rounded_full()
                .row()
                .items_center()
                .cursor_pointer()
                .text_size(px(text::label()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent.hsla())
                .hover(move |s| s.bg(accent.with_alpha(LINK_HOVER_ALPHA).hsla()))
                .lit_button(LINK_H_PX)
                .child(t("Show more"))
                .on_click(move |_, _, cx| {
                    shown.set(shown.get() + PAGE_SIZE);
                    cx.notify(view);
                }),
        )
        .into_any_element()
}

/// Why do not disturb switched itself on, for the panel subtitle.
fn auto_reason(reason: AutoDnd) -> String {
    match reason {
        AutoDnd::ScreenShare => t("Quiet while your screen is shared").to_string(),
        AutoDnd::Fullscreen => t("Quiet while a fullscreen app is focused").to_string(),
        AutoDnd::QuietHours => t("Quiet hours").to_string(),
    }
}

thread_local! {
    /// The notification being replied to, its draft, and the field.
    static REPLY: RefCell<Option<Reply>> = const { RefCell::new(None) };
}

struct Reply {
    id: u32,
    draft: Rc<RefCell<String>>,
    field: Option<Entity<crate::text_field::TextField>>,
    focused: bool,
}

/// Starts an inline reply: opens the notification center with a composer.
pub fn begin_reply(id: u32, cx: &mut App) {
    REPLY.with(|r| *r.borrow_mut() = Some(Reply { id, draft: Rc::default(), field: None, focused: false }));
    crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(ID.into()), cx));
}

fn end_reply() {
    REPLY.with(|r| *r.borrow_mut() = None);
}

fn send_reply(cx: &mut App) {
    let target = REPLY.with(|r| r.borrow().as_ref().map(|r| (r.id, r.draft.borrow().trim().to_string())));
    if let Some((id, text)) = target
        && !text.is_empty()
    {
        send(cx, NotificationCommand::Reply { id, text });
        end_reply();
    }
}

/// The inline-reply composer shown at the top of the notification center.
fn reply_composer(palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let id = REPLY.with(|r| r.borrow().as_ref().map(|r| r.id))?;
    let answered = hub(cx).read(cx).notifications.items.iter().find(|n| n.id == id && n.can_reply()).cloned();
    let Some(n) = answered else {
        end_reply();
        return None;
    };
    let (field, focus_now) = REPLY.with(|r| {
        let mut r = r.borrow_mut();
        let reply = r.as_mut()?;
        let draft = reply.draft.clone();
        let field = reply
            .field
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    crate::text_field::TextField::new(String::new(), t("Write a reply…"), true, Rc::new(move |value, _, _| *draft.borrow_mut() = value), cx)
                })
            })
            .clone();
        let focus_now = !reply.focused;
        reply.focused = true;
        Some((field, focus_now))
    })?;
    if focus_now {
        field.update(cx, |f, cx| f.focus(window, cx));
    }
    let accent = readable(palette.primary, palette);
    Some(
        panel_fx::glass_card(palette)
            .id("notif-reply")
            .p(px(CARD_PAD_PX))
            .flex()
            .flex_col()
            .gap(px(TEXT_GAP_PX * 2.0))
            .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).truncate().child(tf("Reply to {app}: {summary}", &[("app", &n.app_name), ("summary", &n.summary)])))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(ACTION_GAP_PX))
                    .on_key_down(|ev: &gpui::KeyDownEvent, _, cx| {
                        if ev.keystroke.key == "enter" {
                            send_reply(cx);
                        } else if ev.keystroke.key == "escape" {
                            end_reply();
                        }
                    })
                    .child(div().flex_1().min_w(px(0.0)).child(field))
                    .child(pill_button("notif-reply-send", Some("arrow-up"), t("Send"), accent, palette, |_, cx| send_reply(cx)))
                    .child(icon_button("notif-reply-cancel", "close", DISMISS_PX, palette.on_surface_variant, None, |_, _| end_reply())),
            )
            .into_any_element(),
    )
}

/// A duration such as `30m`, `2h`, `1h30m` or `90` (minutes).
fn parse_duration(s: &str) -> Option<i64> {
    let s = s.trim().to_lowercase();
    if let Ok(minutes) = s.parse::<i64>() {
        return (minutes > 0).then_some(minutes * SECS_PER_MIN);
    }
    let (mut total, mut num) = (0i64, String::new());
    for c in s.chars() {
        match c {
            '0'..='9' => num.push(c),
            'h' | 'm' | 's' | 'd' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match c {
                    'd' => SECS_PER_DAY,
                    'h' => SECS_PER_HOUR,
                    'm' => SECS_PER_MIN,
                    _ => 1,
                };
            }
            _ => return None,
        }
    }
    (num.is_empty() && total > 0).then_some(total)
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Notifications"), tk("Notification center with history and do-not-disturb"), Some(Zone::Right)), |window, cx, panel_cx| {
        // The bell and badge, or the latest notification's chip ([`bar`]).
        let latest = RefCell::new(bar::Latest::default());
        let bar = domain_view(Domains::NOTIFICATIONS, None, move |palette, _, cx| bar::render(&latest, palette, cx), window, cx);
        let p = panel_cx.clone();
        let size_cell = Rc::new(Cell::new(size(px(PANEL_W), px(INITIAL_PANEL_H))));
        let sc = size_cell.clone();
        let marked = Rc::new(Cell::new(false));
        // Cards shown in the panel; panel-only state, reset on close.
        let page = Rc::new(Cell::new(PAGE_SIZE));
        // The history's overlay scroll bar (per panel instance).
        let (scroll, scroll_bar) = (gpui::ScrollHandle::new(), crate::scrollbar::ScrollbarState::new());
        let swipe = swipe::Controller::new(cx);
        let observed = swipe.clone();
        let panel = domain_view_observing(Domains::NOTIFICATIONS,
            None,
            move |cx| Some(cx.observe(&observed, |_, _, cx| cx.notify())),
            move |palette, window, cx| {
                // Opening the panel marks everything read.
                let unread = hub(cx).read(cx).notifications.unread();
                if p.progress() > SEEN_PROGRESS && unread > 0 && !marked.get() {
                    marked.set(true);
                    send(cx, NotificationCommand::MarkAllRead);
                } else if p.progress() < CLOSED_PROGRESS {
                    marked.set(false);
                    page.set(PAGE_SIZE);
                }
                let hub = hub(cx);
                if p.progress() > 0.0
                    && let Some(delay) = relabel_delay(&hub.read(cx).notifications.items)
                {
                    redraw_in(delay, window, cx);
                }
                let r = PanelShape::of(cx).inner(PAD);
                if p.progress() < CLOSED_PROGRESS {
                    end_reply();
                    swipe.update(cx, |s, _| { s.clear(); });
                }
                let composer = reply_composer(palette, window, cx);
                let alive = swipe.read(cx).id().is_none_or(|id| hub.read(cx).notifications.items.iter().any(|n| n.id == id));
                let frame = swipe::Controller::frame(&swipe, alive, window, cx);
                // Borrow this frame's history instead of cloning it.
                let (body, h, more) = center(&hub.read(cx).notifications, palette, Some(&p), r, page.get(), false, Some(&frame));
                let h = if more { h + MORE_H } else { h } + if composer.is_some() { REPLY_H + tokens::MD } else { 0.0 };
                sc.set(size(px(PANEL_W), px((PAD * 2.0 + h).min(MAX_PANEL_H))));
                let list = div()
                    .id("notif-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .p(px(PAD))
                    .when_some(composer, |el, c| el.child(div().pb(px(tokens::MD)).child(c)))
                    .child(body)
                    .when(more, |el| el.child(show_more(page.clone(), palette, window)));
                crate::scrollbar::with_scrollbar(list, &scroll, &scroll_bar, palette).size_full().children(frame.listeners()).into_any_element()
            },
            window,
            cx,
        );
        let swipe = swipe::Controller::new(cx);
        let observed = swipe.clone();
        let sidebar = domain_view_observing(Domains::NOTIFICATIONS,
            None,
            move |cx| Some(cx.observe(&observed, |_, _, cx| cx.notify())),
            move |palette, window, cx| {
                let hub = hub(cx);
                // Only rendered while the sidebar shows: tick then, not on a timer.
                if let Some(delay) = relabel_delay(&hub.read(cx).notifications.items) {
                    redraw_in(delay, window, cx);
                }
                let alive = swipe.read(cx).id().is_none_or(|id| hub.read(cx).notifications.items.iter().any(|n| n.id == id));
                let frame = swipe::Controller::frame(&swipe, alive, window, cx);
                let narrow = crate::state::config(cx).read(cx).get().sidebar.width < NARROW_PX;
                card(palette).relative()
                    .child(center(&hub.read(cx).notifications, palette, None, SIDEBAR_RADIUS_PX, SIDEBAR_LIMIT, narrow, Some(&frame)).0)
                    .children(frame.listeners()).into_any_element()
            },
            window,
            cx,
        );
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: size_cell }),
            sidebar: Some(sidebar),
            on_click: None,
            on_secondary_click: Some(Rc::new(|_, cx| {
                let dnd = hub(cx).read(cx).notifications.dnd;
                send(cx, NotificationCommand::SetDnd(!dnd));
            })),
        }
    });
    // Cards decode app pictures into the shared thumbnail cache.
    r.sidebar_card(ID, mandara_plugins::CardRelease::shared(release_card));

    r.command(ID, CommandSpec::new("notifications list", tk("Notification history, newest first"), |_, cx| Ok(json(&hub(cx).read(cx).notifications.items))));
    r.command(
        ID,
        CommandSpec::new_output("notifications clear", tk("Clear all, or one app's notifications"), |a, cx| {
            match a.get(0) {
                Some(_) => request(cx, NotificationCommand::DismissApp(a.rest(0))),
                None => request(cx, NotificationCommand::DismissAll),
            }
        })
        .arg(ArgSpec::optional("app", ArgKind::String, tk("app name"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notifications dismiss", tk("Dismiss one notification by id"), |a, cx| request(cx, NotificationCommand::Dismiss(notification_id(a.int(0)?)?)))
            .arg(ArgSpec::required("id", ArgKind::Integer, tk("notification id"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notifications invoke", tk("Invoke a notification action"), |a, cx| {
            let action = a.get(1).unwrap_or("default").to_string();
            let id = notification_id(a.int(0)?)?;
            shell_action(id, &action, cx);
            request(cx, NotificationCommand::Invoke { id, action, token: None })
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, tk("notification id")))
        .arg(ArgSpec::optional("action", ArgKind::String, tk("action key (default: \"default\")"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notifications dnd", tk("Do not disturb on / off / toggle, optionally for a while (30m, 2h, 1h30m)"), |a, cx| {
            let current = hub(cx).read(cx).notifications.dnd;
            let on = match a.str(0)? {
                "on" => true,
                "off" => false,
                _ => !current,
            };
            match a.get(1) {
                Some(d) if on => {
                    let secs = parse_duration(d).ok_or_else(|| tf("\"{value}\" isn't a duration like 30m, 2h or 1h30m", &[("value", &d)]))?;
                    request(cx, NotificationCommand::DndUntil(Local::now().timestamp() + secs))
                }
                _ => request(cx, NotificationCommand::SetDnd(on)),
            }
        })
        .arg(ArgSpec::required("state", ArgKind::Enum, tk("on / off / toggle")).choices(&["on", "off", "toggle"]))
        .arg(ArgSpec::optional("for", ArgKind::String, tk("how long, e.g. 45m or 2h")))
        .example("notifications dnd on 1h"),
    );
    r.command(
        ID,
        CommandSpec::new("notifications status", tk("Do not disturb state, server status and counts"), |_, cx| {
            let st = &hub(cx).read(cx).notifications;
            Ok(serde_json::json!({
                "serving": st.active,
                "dnd": st.dnd,
                "dnd_until": st.dnd_until,
                "auto_dnd": st.auto_dnd,
                "quiet": st.quiet(),
                "total": st.items.len(),
                "unread": st.unread(),
                "popups": st.items.iter().filter(|n| n.popup).count(),
            }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output("notifications send", tk("Post a notification from the shell (--low / --critical for urgency)"), |a, cx| {
            let mut words: Vec<&str> = Vec::new();
            let mut urgency = Urgency::Normal;
            let mut i = 0;
            while let Some(w) = a.get(i) {
                match w {
                    "--low" => urgency = Urgency::Low,
                    "--critical" => urgency = Urgency::Critical,
                    other => words.push(other),
                }
                i += 1;
            }
            let summary = words.first().ok_or_else(|| t("A title is needed").to_string())?.to_string();
            let body = words[1..].join(" ");
            request(cx, NotificationCommand::PostUrgent { app: "Mandara".into(), icon: String::new(), summary, body, urgency })
        })
        .arg(ArgSpec::required("summary", ArgKind::String, tk("title")))
        .arg(ArgSpec::optional("body", ArgKind::String, tk("text")))
        .example("notifications send Hello \"from Mandara\"")
        .example("notifications send --critical Disk almost full"),
    );
    r.command(
        ID,
        CommandSpec::new_output("notifications reply", tk("Answer a notification that offers an inline reply"), |a, cx| {
            request(cx, NotificationCommand::Reply { id: notification_id(a.int(0)?)?, text: a.rest(1) })
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, tk("notification id")))
        .arg(ArgSpec::required("text", ArgKind::String, tk("the reply"))),
    );
    r.command(
        ID,
        CommandSpec::new("notifications rules list", tk("Per-app notification rules, in order"), |_, cx| {
            Ok(json(&crate::state::config(cx).read(cx).get().notifications.rules))
        }),
    );
    r.command(
        ID,
        CommandSpec::new("notifications rules add", tk("Add a rule for an app: mute, silent, no-history, allow-dnd, low, critical"), |a, cx| {
            let effect = a.str(0)?.to_string();
            let app = a.rest(1);
            if app.trim().is_empty() {
                return Err(t("Name the app the rule is for").to_string());
            }
            let rule = rule_for(&effect, app.trim()).ok_or_else(|| tf("Unknown effect \"{effect}\"", &[("effect", &effect)]))?;
            crate::state::update_config(cx, |c| c.notifications.rules.push(rule));
            Ok(serde_json::json!({ "rules": crate::state::config(cx).read(cx).get().notifications.rules.len() }))
        })
        .arg(ArgSpec::required("effect", ArgKind::Enum, tk("what the rule does")).choices(RULE_EFFECTS))
        .arg(ArgSpec::required("app", ArgKind::String, tk("app name (a regular expression)")))
        .example("notifications rules add silent Spotify"),
    );
    r.command(
        ID,
        CommandSpec::new("notifications rules remove", tk("Remove a rule by its position (from 1)"), |a, cx| {
            let n = a.int(0)?;
            let len = crate::state::config(cx).read(cx).get().notifications.rules.len();
            let i = usize::try_from(n).ok().filter(|i| (1..=len).contains(i)).ok_or_else(|| tf("There is no rule {n}", &[("n", &n)]))? - 1;
            crate::state::update_config(cx, |c| {
                c.notifications.rules.remove(i);
            });
            Ok(serde_json::json!({ "rules": len - 1 }))
        })
        .arg(ArgSpec::required("position", ArgKind::Integer, tk("rule number from `notifications rules list`"))),
    );
}

/// Effects `notifications rules add` understands.
const RULE_EFFECTS: &[&str] = &["mute", "silent", "no-history", "allow-dnd", "no-sound", "low", "critical"];

fn rule_for(effect: &str, app: &str) -> Option<mandara_config::alerts::NotificationRule> {
    use mandara_config::alerts::{NotificationRule, UrgencyLevel};
    let base = NotificationRule::for_app(app);
    Some(match effect {
        "mute" => NotificationRule { block: true, ..base },
        "silent" => NotificationRule { popup: false, sound: false, ..base },
        "no-history" => NotificationRule { history: false, ..base },
        "allow-dnd" => NotificationRule { bypass_dnd: true, ..base },
        "no-sound" => NotificationRule { sound: false, ..base },
        "low" => NotificationRule { set_urgency: Some(UrgencyLevel::Low), ..base },
        "critical" => NotificationRule { set_urgency: Some(UrgencyLevel::Critical), ..base },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_labels_tick_at_their_granularity() {
        assert_eq!(next_label_change(0), Some(60));
        assert_eq!(next_label_change(59), Some(1));
        assert_eq!(next_label_change(61), Some(59));
        assert_eq!(next_label_change(3600), Some(3600));
        assert_eq!(next_label_change(3601 + 1800), Some(1799));
        assert_eq!(next_label_change(90_000), None);
        assert_eq!(next_label_change(-5), Some(60), "clock skew reads as now");
    }

    /// A popup's strip names its app only where you show app names.
    #[test]
    fn a_strip_names_the_app_only_where_names_are_shown() {
        use mandara_config::alerts::NotificationsConfig;
        let n = |app: &str| Notification { app_name: app.into(), ..Default::default() };
        let style = |show_app_name| CardStyle::toast(&NotificationsConfig { show_app_name, design: NotificationDesign::Strip, ..Default::default() });
        assert_eq!(strip_name(&n("Mail"), &style(true)).as_deref(), Some("Mail"));
        assert_eq!(strip_name(&n(""), &style(true)).as_deref(), Some(t("System")));
        assert_eq!(strip_name(&n("Mail"), &style(false)), None);
    }

    #[test]
    fn vowel_marks_get_their_room() {
        assert_eq!(body_line_px("New message"), plain_line_px());
        assert_eq!(body_line_px("رسالة جديدة"), plain_line_px());
        assert_eq!(body_line_px("بِسْمِ اللَّهِ"), body_marked_line_px());
    }

    #[test]
    fn english_rows_line_up_in_arabic() {
        let body = |text: &str| Notification { body: text.into(), ..Default::default() };
        let theirs = body("The table is booked for tomorrow at two, near the station");
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            assert!(own_rows(&theirs));
            assert!(!own_rows(&body("12:30")), "numbers keep their order");
        });
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            assert!(!own_rows(&theirs));
            assert!(own_rows(&Notification { own: true, ..theirs.clone() }));
        });
    }

    #[test]
    fn one_notification_is_not_several() {
        use mandara_i18n::{Lang, with_language};
        let say = |lang, n| with_language(Some(lang), || [count_label(n), unread_label(n)]);
        assert_eq!(say(Lang::En, 1), ["1 notification", "1 unread notification"]);
        assert_eq!(say(Lang::En, 2), ["2 notifications", "2 unread notifications"]);
        assert_eq!(say(Lang::Ar, 1), ["إشعار واحد", "إشعار واحد غير مقروء"]);
        assert_eq!(say(Lang::Ar, 2), ["إشعاران", "إشعاران غير مقروءين"]);
        assert_eq!(say(Lang::Ar, 3), ["\u{200f}3 إشعارات", "\u{200f}3 إشعارات غير مقروءة"]);
        assert_eq!(say(Lang::Ar, 11), ["\u{200f}11 إشعارًا", "\u{200f}11 إشعارًا غير مقروء"]);
        assert_eq!(say(Lang::Ru, 22), ["22 уведомления", "22 непрочитанных уведомления"]);
    }

    /// The panel is as high as `center` says: a card it counts too low is
    /// cut off at the panel's edge.
    #[test]
    fn the_panel_has_room_for_every_card() {
        struct List(NotificationsState, Rc<Cell<f32>>);
        impl gpui::Render for List {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let (list, _, _) = center(&self.0, &mandara_theme::engine::default_palette(true), None, PAD, PAGE_SIZE, false, None);
                let height = self.1.clone();
                div().size_full().child(div().w(px(PANEL_W - 2.0 * PAD)).relative().child(list).child(gpui::canvas(move |b, _, _| height.set(b.size.height.into()), |_, _, _, _| {}).absolute().size_full()))
            }
        }
        crate::test_app::run(&[|cx| {
            let card = |id, progress| Notification { id, app_name: "mail".into(), summary: "New message".into(), body: "See you at six".into(), progress, ..Default::default() };
            for progress in [None, Some(40)] {
                for count in [1, 2, 6] {
                    let state = NotificationsState { active: true, items: (0..count).map(|id| card(id, progress)).collect(), ..Default::default() };
                    let (_, said, more) = center(&state, &mandara_theme::engine::default_palette(true), None, PAD, PAGE_SIZE, false, None);
                    let height = Rc::new(Cell::new(0.0));
                    let seen = height.clone();
                    let window = cx.open_window(gpui::WindowOptions::default(), |_, cx| cx.new(|_| List(state, seen))).expect("a window");
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).expect("a frame");
                    let real = height.get();
                    assert!(!more && real > 0.0 && said >= real - 1.0 && said <= real + PAD, "{count} cards, progress {progress:?}: {said} for {real}");
                }
            }
        }]);
    }

    /// The bar's badge and the other panels write 0 to 9 in every language.
    #[test]
    fn numbers_match_the_rest_of_the_shell_in_arabic() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            let now = Local::now().timestamp();
            // A mark in front keeps each number on the right of its words.
            assert_eq!([ago(now - 5 * 60), ago(now - 3 * 3600)], ["\u{200f}5 د", "\u{200f}3 س"]);
            let mut state = NotificationsState { items: vec![Notification::default(); 11], ..Default::default() };
            assert_eq!(subtitle(&state), "\u{200f}11 إشعارًا غير مقروء");
            state.items.iter_mut().for_each(|n| n.read = true);
            assert_eq!(subtitle(&state), "\u{200f}11 إشعارًا");
        });
    }

    #[test]
    fn a_note_has_its_own_room() {
        let mut n = Notification { summary: "s".into(), body: "a long body ".repeat(20), ..Default::default() };
        let without = card_height(&n);
        n.note = "Chain of narrators not shown".into();
        assert_eq!(card_height(&n), without + EST_NOTE_H);
    }

    /// A verse or a hadith is shown to its end, or to a whole word and "…"
    /// with the button that opens the rest: no setting cuts it silently.
    #[test]
    fn a_text_that_is_never_cut_has_room_and_its_button() {
        let plain = Notification { summary: "s".into(), body: "words of it ".repeat(23), actions: vec![("jannah-read:x".into(), "Read".into())], ..Default::default() };
        let whole = Notification { whole: true, ..plain.clone() };
        let mut cfg = mandara_config::alerts::NotificationsConfig { compact: true, show_actions: false, ..Default::default() };
        for style in [CardStyle::list(&cfg), CardStyle::toast(&cfg)] {
            assert_eq!(lines(&plain, &style), Some(style.body_lines));
            assert_eq!(lines(&whole, &style), None);
        }
        cfg.compact = false;
        assert_eq!(lines(&whole, &CardStyle::toast(&cfg)), None);
        assert!(card_height(&whole) >= card_height(&plain) + 3.0 * plain_line_px());
        // The pop-ups' surface makes room for it, more on a narrow card.
        assert_eq!(extra_height(&plain, 360.0), 0.0);
        assert!(extra_height(&whole, 260.0) > extra_height(&whole, 360.0) && extra_height(&whole, 360.0) > 3.0 * plain_line_px());
        // Its button stays when buttons are off, only while the text goes on.
        assert!(!goes_on(&whole) && !goes_on(&Notification { body: "cut…".into(), ..plain }));
        assert!(goes_on(&Notification { body: "cut…".into(), ..whole }));
    }

    #[test]
    fn marks_take_no_room_and_wide_letters_take_two() {
        assert_eq!(columns("abc"), 3);
        assert_eq!(columns("بِسْمِ"), 3);
        assert_eq!(columns("字か한"), 6);
    }

    #[test]
    fn durations_and_rule_effects_parse() {
        assert_eq!(parse_duration("30m"), Some(1800));
        assert_eq!(parse_duration("1h30m"), Some(5400));
        assert_eq!(parse_duration("90"), Some(5400));
        assert_eq!(parse_duration("2d"), Some(172_800));
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration("5x"), None);
        for e in RULE_EFFECTS {
            assert!(rule_for(e, "app").is_some(), "{e}");
        }
        assert!(rule_for("mute", "x").unwrap().block);
    }

    #[test]
    fn vector_icons_decode_at_their_drawn_size() {
        let svg: Arc<Path> = Arc::from(Path::new("/usr/share/icons/hicolor/scalable/apps/app.svg"));
        // A 38 px card icon on a 1.5x output: a 64 px bitmap (rounded up to
        // the icon step), whatever the SVG's own canvas.
        assert_eq!(ThumbKey::new(&svg, CARD_ICON_PX, 1.5), ThumbKey::Vector(svg.clone(), 64));
        assert_eq!(ThumbKey::new(&svg, GROUP_ICON_PX, 1.0), ThumbKey::Vector(svg.clone(), crate::icon_raster::edge_for(GROUP_ICON_PX, 1.0)));
        let png: Arc<Path> = Arc::from(Path::new("/tmp/shot.png"));
        assert_eq!(ThumbKey::new(&png, CARD_ICON_PX, 1.5), ThumbKey::Raster(png.clone()), "raster files stay bounded thumbnails");
        let carried: Arc<Path> = Arc::from(Path::new(crate::launcher_art::PLAYHEAD.path));
        assert_eq!(ThumbKey::new(&carried, CARD_ICON_PX, 1.5), ThumbKey::Vector(carried.clone(), 64), "a carried icon is no file to read");
    }

    #[test]
    fn ids_are_range_checked() {
        assert_eq!(notification_id(7), Ok(7));
        assert!(notification_id(-1).is_err() && notification_id(i64::from(u32::MAX) + 1).is_err());
    }
}
