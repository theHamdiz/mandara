//! Shortcuts cheatsheet (built-in `keybinds` plugin, opt-in): every
//! keyboard shortcut in one searchable sheet — Mandara's own binds
//! (`[compositor] keybinds`, described by the commands they run) and the
//! user's own binds for the running compositor (MangoWM, Niri, Hyprland or
//! Umbriel: the config and every file it sources / includes, through
//! [`mandara_config::conflicts::user_binds`]).
//!
//! Binds are grouped (Mandara, windows, workspaces / tags, apps, media &
//! system, other; see [`mandara_services::keybinds`]) and laid out in three
//! newspaper columns, each chord drawn as rounded keycaps. The sheet opens
//! like the launcher: a centred overlay over a dimmed screen on the focused
//! output, with the keyboard (so a bound key can open it and type at once).
//! The config files are read on a background thread each time it opens,
//! never while it stays open or closed. Typing filters live; Esc or a click
//! outside closes it.
//!
//! No settings. Commands: `keybinds list` (JSON: chord, keys, action,
//! description, group, source file), `keybinds show`, `keybinds hide`,
//! `keybinds toggle`. Mandara adds no compositor bind for the sheet; bind
//! `mandara msg keybinds toggle` yourself.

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

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Entity, FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Window, WindowHandle, div, point, prelude::FluentBuilder as _, px,
};
use mandara_compositor::CompositorKind;
use mandara_config::ShellConfig;
use mandara_config::compositor::{BindAction, Keybind, Target};
use mandara_core::{LayerSurfaceSpec, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk, tn};
use mandara_plugins::{CommandSpec, Output, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::keybinds::{self as kb, Entry, Group};
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;

use super::extras::{control_h, caption, search_box};
use super::model_view;
use super::panel_fx::{CARD_RADIUS_PX, header_h, chip, elevation, empty_state, header, readable, rim};
use crate::glass::ReadOn as _;
use crate::bidi::{Bidi as _, paragraph};
use crate::fonts::{fonts, tabular_nums};
use crate::glass::Bodied as _;
use crate::icons::icon;
use crate::kit::text;
use crate::state::config;
use crate::text_field::TextField;

pub const ID: &str = "keybinds";

// ── Layout ───────────────────────────────────────────────────────────────

/// The sheet card: width, padding, gap, the share of the screen it may
/// take and its fade / rise on opening.
const SHEET_W: f32 = 1080.0;
const SCREEN_MARGIN_PX: f32 = 32.0;
const SCREEN_SHARE_H: f32 = 0.72;
const PAD: f32 = 20.0;
const GAP: f32 = 14.0;
const FADE_IN: Duration = Duration::from_millis(180);
const RISE_PX: f32 = 12.0;
/// The dimmed screen behind the sheet.
const SCRIM_ALPHA: f32 = 0.45;
const SCRIM_BASE_HEX: &str = "#000000";
/// Tallest the columns grow; longer sheets scroll.
const MAX_SHEET_H: f32 = 560.0;
const EMPTY_H: f32 = 200.0;
/// Newspaper columns and the gap between them.
const COLUMNS: usize = 3;
const COLUMN_GAP_PX: f32 = 20.0;
/// A group header, a bind row, the space above a group.
const GROUP_H: f32 = 26.0;
const ROW_H: f32 = 28.0;
const GROUP_GAP: f32 = 10.0;
const GROUP_ICON_PX: f32 = 13.0;
const ROW_GAP_PX: f32 = 10.0;
const ROW_PAD_X_PX: f32 = 6.0;
const ROW_RADIUS_PX: f32 = 8.0;
const ROW_HOVER_ALPHA: f32 = 0.05;
/// Keycaps: height, padding, radius, gap, text size and the soft key edge
/// `(alpha, offset, blur)`, lighter on light themes.
const KEY_H_PX: f32 = 20.0;
const KEY_PAD_X_PX: f32 = 6.0;
const KEY_MIN_W_PX: f32 = 20.0;
const KEY_RADIUS_PX: f32 = 6.0;
const KEY_GAP_PX: f32 = 3.0;
const KEY_TEXT_PX: f32 = 10.5;
const KEY_EDGE: (f32, f32, f32) = (0.22, 1.5, 1.5);
const KEY_EDGE_LIGHT: f32 = 0.6;
/// Edge fade for rows continuing past the sheet's scrolled edges.
const SCROLL_FADE_PX: f32 = 28.0;
/// Bar chip glyph.
const BAR_ICON_PX: f32 = 15.0;

// ── Building the sheet ───────────────────────────────────────────────────

/// The running compositor.
fn compositor(cx: &App) -> Option<CompositorKind> {
    crate::hub::hub(cx).read(cx).compositor.as_ref().map(|b| b.kind()).or_else(mandara_compositor::detected)
}

/// Mandara's own binds, described by the commands they run (only the ones
/// its drop-in writes; `skip` holds chords your config binds itself).
fn mandara_entries(cfg: &ShellConfig, target: Option<Target>, skip: &[String], cx: &App) -> Vec<Entry> {
    let registry = &cx.global::<PluginRegistry>().commands;
    written(cfg, target)
        .iter()
        .filter(|b| b.problem().is_none() && !skip.contains(&b.chord()))
        .map(|b| {
            let (action, description) = match &b.action {
                BindAction::Mandara(words) => {
                    let w: Vec<String> = words.split_whitespace().map(String::from).collect();
                    let summary = kb::mandara_label(words)
                        .map(str::to_string)
                        .unwrap_or_else(|| registry.resolve(&w).map(|r| t(r.spec.summary).to_string()).unwrap_or_else(|_| words.clone()));
                    (format!("mandara msg {words}"), summary)
                }
                BindAction::Spawn(cmd) => (cmd.clone(), tf("Run {program}", &[("program", &cmd)])),
            };
            let group = kb::group_of(&action, &b.chord());
            Entry::new(b.chord(), action, description, group, "mandara".into(), None)
        })
        .collect()
}

/// The shortcuts Mandara writes for the running compositor: none for one
/// that keeps its own settings.
fn written(cfg: &ShellConfig, target: Option<Target>) -> &[Keybind] {
    if cfg.compositor.manage && !target.is_some_and(Target::self_configured) { &cfg.compositor.keybinds } else { &[] }
}

/// Whether the sheet shows of `target`'s own shortcuts only those that run
/// Mandara. KWin's can't even say that: `kglobalshortcutsrc` names a key's
/// action, never the command behind it.
fn only_mandaras(target: Target) -> bool {
    target.self_configured() && !matches!(target, Target::Jay | Target::Pinnacle | Target::Zoolander)
}

/// The words for a sheet without a single shortcut.
fn nothing_listed(target: Option<Target>) -> (&'static str, String) {
    match target {
        Some(Target::Dwl) => (
            t("dwl's shortcuts are part of dwl itself"),
            t("They can't be listed here. To open Mandara with a key, add one in dwl's config.h that runs a command such as “mandara msg launcher toggle”, then build dwl again.").into(),
        ),
        Some(Target::KWin) => (
            t("Your shortcuts are in System Settings"),
            t("Shortcuts you give Mandara in Plasma's System Settings can't be listed here. Look for them there, and add one with a Mandara command such as “mandara msg launcher toggle”.").into(),
        ),
        Some(target) if only_mandaras(target) => (
            t("No shortcut runs Mandara yet"),
            tf(
                "Mandara can't add shortcuts on {target_name}. Add them in its own settings, and let them run a Mandara command such as “mandara msg launcher toggle”.",
                &[("target_name", &target.name())],
            ),
        ),
        _ => (t("No shortcuts found"), t("Mandara's shortcuts and your compositor's appear here").into()),
    }
}

/// The words for a sheet whose shortcuts couldn't be read.
fn not_read(target: Option<Target>) -> (&'static str, String) {
    let name = target.map_or("Mandara", Target::name);
    (t("Couldn't read your shortcuts"), tf("{compositor} gave no answer. Close this sheet and open it again to try once more.", &[("compositor", &name)]))
}

/// The user's binds for `target` (reads files: call off the UI thread).
fn user_entries(target: Target, cfg: &mandara_config::compositor::CompositorConfig) -> Result<Vec<Entry>, String> {
    // KWin's name no command, and dwl's are compiled into it.
    if matches!(target, Target::KWin | Target::Dwl) {
        return Ok(Vec::new());
    }
    // Aqueous, labwc, COSMIC and DriftWM: the keys the person gave Mandara's
    // commands in the compositor's own shortcuts, by hand or in Studio's
    // Compositor tab.
    if only_mandaras(target) {
        return mandara_services::shortcuts::load().map(|session| kb::mandara_binds(&session.scan)).map_err(|err| format!("{err:#}"));
    }
    Ok(mandara_config::conflicts::user_binds(target, cfg)
        .into_values()
        .map(|b| kb::user_entry(target, &b.chord, &b.body, b.file.display().to_string(), b.line))
        .collect())
}

/// A shortcut the running compositor listed, under the heading its own
/// description fits.
fn live_entry(bind: mandara_compositor::LiveBind) -> Entry {
    let words = format!("{} {}", bind.group, bind.description).to_lowercase().replace(' ', "-");
    let group = if ["process", "spawn", "launch"].iter().any(|word| words.contains(word)) { Group::Apps } else { kb::group_of(&words, &bind.chord) };
    let action = if bind.description.is_empty() { bind.group } else { bind.description };
    let text = if action.is_empty() { t("No description in your config").to_string() } else { action.clone() };
    Entry::new(bind.chord, action, text, group, String::new(), None)
}

/// What could be read: every bind, and why some are missing.
struct Read {
    entries: Vec<Entry>,
    failed: Option<String>,
}

/// Reads every bind on the background executor; `done` gets them.
fn load(cx: &mut App, done: impl FnOnce(Read, &mut App) + 'static) {
    let cfg = config(cx).read(cx).snapshot();
    let target = compositor(cx).map(CompositorKind::target);
    let compositor_cfg = cfg.compositor.clone();
    let backend = crate::hub::hub(cx).read(cx).compositor.clone();
    let scan = mandara_services::runtime::unblock(move || {
        let mut failed = None;
        let mut entries = target.map_or(Ok(Vec::new()), |t| user_entries(t, &compositor_cfg)).unwrap_or_else(|err| {
            failed = Some(err);
            Vec::new()
        });
        // A config that is a program (Pinnacle, Zoolander) can't be read: the running
        // compositor lists its shortcuts instead.
        match backend.map(|b| b.live_binds()) {
            Some(Ok(binds)) => entries.extend(binds.into_iter().map(live_entry)),
            Some(Err(err)) => failed = Some(format!("{err:#}")),
            None => {}
        }
        if let Some(err) = &failed {
            tracing::warn!("shortcuts: {err}");
        }
        (entries, failed)
    });
    cx.spawn(async move |cx| {
        let (user, failed) = scan.await;
        cx.update(|cx| {
            let chords: Vec<String> = user.iter().map(|e| e.chord.clone()).collect();
            let mut all = mandara_entries(&cfg, target, &chords, cx);
            all.extend(user);
            done(Read { entries: all, failed }, cx);
        });
    })
    .detach();
}

// ── Layout of the columns ────────────────────────────────────────────────

/// One cell of a column.
#[derive(Clone, Debug, PartialEq)]
enum Slot {
    /// A group header (`continued` when a group runs over from the column
    /// before) with its bind count.
    Head { group: Group, count: usize, continued: bool },
    Bind(usize),
}

impl Slot {
    fn height(&self, top: bool) -> f32 {
        match self {
            Slot::Head { .. } if top => GROUP_H,
            Slot::Head { .. } => GROUP_H + GROUP_GAP,
            Slot::Bind(_) => ROW_H,
        }
    }
}

/// Lays `groups` (entry indices per group) out in `columns` columns of
/// about equal height, top to bottom then left to right; a group cut by a
/// column break repeats its header, and a header never ends a column.
fn columns(groups: &[(Group, Vec<usize>)], columns: usize) -> Vec<Vec<Slot>> {
    let mut flat: Vec<Slot> = Vec::new();
    for (g, idx) in groups {
        flat.push(Slot::Head { group: *g, count: idx.len(), continued: false });
        flat.extend(idx.iter().map(|i| Slot::Bind(*i)));
    }
    let total = column_height(&flat);
    let target = total / columns.max(1) as f32 + ROW_H / 2.0;
    let mut out: Vec<Vec<Slot>> = Vec::new();
    let mut col: Vec<Slot> = Vec::new();
    let mut h = 0.0;
    let mut current: Option<(Group, usize)> = None;
    for slot in flat {
        let head = matches!(slot, Slot::Head { .. });
        if let Slot::Head { group, count, .. } = slot {
            current = Some((group, count));
        }
        // A header needs room for its first row too (groups are never
        // empty), so it never ends a column.
        let need = slot.height(col.is_empty()) + if head { ROW_H } else { 0.0 };
        // Nor does a short sheet leave its header behind: a header's first
        // row always follows it.
        let after_head = matches!(col.last(), Some(Slot::Head { .. }));
        if !col.is_empty() && !after_head && out.len() + 1 < columns && h + need > target {
            out.push(std::mem::take(&mut col));
            h = 0.0;
            if let (false, Some((group, count))) = (head, current) {
                col.push(Slot::Head { group, count, continued: true });
                h = GROUP_H;
            }
        }
        h += slot.height(col.is_empty());
        col.push(slot);
    }
    out.push(col);
    out
}

fn column_height(col: &[Slot]) -> f32 {
    col.iter().enumerate().map(|(i, c)| c.height(i == 0)).sum()
}

// ── Views ────────────────────────────────────────────────────────────────

/// Rounded keycaps for one chord.
fn keycaps(keys: &[String], palette: &MandaraPalette) -> AnyElement {
    let (edge_alpha, edge_dy, edge_blur) = KEY_EDGE;
    let edge = BoxShadow { color: palette.on_surface.with_alpha(edge_alpha * if palette.is_dark { 1.0 } else { KEY_EDGE_LIGHT }).hsla(), offset: point(px(0.0), px(edge_dy)), blur_radius: px(edge_blur), spread_radius: px(0.0), inset: false };
    // A chord reads left to right in every language.
    div()
        .ltr_row()
        .flex_none()
        .items_center()
        .gap(px(KEY_GAP_PX))
        .children(keys.iter().map(|k| {
            div()
                .h(px(KEY_H_PX))
                .min_w(px(KEY_MIN_W_PX))
                .px(px(KEY_PAD_X_PX))
                .rounded(px(crate::style::radius(KEY_RADIUS_PX)))
                .bg(palette.surface_container_high.hsla())
                .shadow(vec![edge.clone()])
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(KEY_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular_nums())
                .whitespace_nowrap()
                .child(SharedString::from(k.clone()))
        }))
        .into_any_element()
}

fn group_head(group: Group, count: usize, continued: bool, top: bool, tags: bool, palette: &MandaraPalette) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let label = if continued { tf("{group} (continued)", &[("group", &group.label(tags))]) } else { group.label(tags).to_string() };
    div()
        .h(px(GROUP_H))
        .when(!top, |el| el.mt(px(GROUP_GAP)))
        .row()
        .items_center()
        .gap(px(ROW_GAP_PX / 2.0))
        .child(icon(group.icon(), GROUP_ICON_PX, accent))
        .child(div().flex_1().text_size(px(text::label())).font_weight(FontWeight::SEMIBOLD).text_color(palette.on_surface_variant.hsla()).child(paragraph(label)))
        .child(caption(count.to_string(), palette).font_features(tabular_nums()))
        .into_any_element()
}

fn bind_row(e: &Entry, palette: &MandaraPalette) -> AnyElement {
    div()
        .h(px(ROW_H))
        .px(px(ROW_PAD_X_PX))
        .rounded(px(crate::components::lists::radius(crate::style::radius(ROW_RADIUS_PX))))
        .hover(|s| s.bg(palette.on_surface.with_alpha(ROW_HOVER_ALPHA).hsla()))
        .row()
        .items_center()
        .gap(px(ROW_GAP_PX))
        .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(text::body_s())).child(paragraph(SharedString::from(e.description.clone()))))
        .child(keycaps(&e.keys, palette))
        .into_any_element()
}

/// The loaded sheet.
struct Sheet {
    entries: Rc<[Entry]>,
    compositor: Option<CompositorKind>,
    /// Height of the unfiltered columns (kept while typing, so the card
    /// doesn't jump).
    height: f32,
    /// The compositor's shortcuts couldn't be read.
    failed: bool,
}

/// The filtered column layout for one query over one loaded sheet.
#[derive(Clone)]
struct Laid {
    query: String,
    entries: Rc<[Entry]>,
    cols: Rc<[Vec<Slot>]>,
    shown: usize,
}

fn sheet_height(cols: &[Vec<Slot>]) -> f32 {
    cols.iter().map(|c| column_height(c)).fold(0.0, f32::max)
}

/// The overlay: one per open sheet, on the focused output.
pub struct SheetView {
    field: Entity<TextField>,
    sheet: Option<Sheet>,
    laid: Option<Laid>,
    opened: Instant,
    /// The output's logical size (the card fits inside it).
    output: (f32, f32),
    focused: bool,
    scroll: ScrollHandle,
}

#[derive(Default)]
struct OpenSheet(Option<WindowHandle<SheetView>>);
impl Global for OpenSheet {}

impl SheetView {
    fn new(output: (f32, f32), cx: &mut Context<Self>) -> Self {
        let view = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                String::new(),
                t("Search shortcuts…"),
                true,
                Rc::new(move |_, _, cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }),
                cx,
            )
        });
        let this = cx.entity().downgrade();
        let kind = compositor(cx);
        load(cx, move |Read { entries, failed }, cx| {
            let height = sheet_height(&columns(&kb::grouped(&entries, ""), COLUMNS));
            let _ = this.update(cx, |v, cx| {
                v.sheet = Some(Sheet { entries: entries.into(), compositor: kind, height, failed: failed.is_some() });
                cx.notify();
            });
        });
        Self { field, sheet: None, laid: None, opened: Instant::now(), output, focused: false, scroll: ScrollHandle::new() }
    }

    /// The columns for `query`, laid out once per query (not per frame).
    fn laid(&mut self, query: &str) -> Laid {
        let entries: Rc<[Entry]> = self.sheet.as_ref().map_or_else(|| Rc::from([]), |s| s.entries.clone());
        if let Some(l) = self.laid.as_ref().filter(|l| l.query == query && Rc::ptr_eq(&l.entries, &entries)) {
            return l.clone();
        }
        let groups = kb::grouped(&entries, query);
        let shown = groups.iter().map(|(_, l)| l.len()).sum();
        let cols = columns(&groups, COLUMNS);
        let laid = Laid { query: query.to_string(), entries, cols: cols.into(), shown };
        // Another search starts at its first rows.
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.laid = Some(laid.clone());
        laid
    }
}

impl Render for SheetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        if !self.focused {
            self.focused = true;
            self.field.update(cx, |f, cx| f.focus(window, cx));
        }
        let p = (self.opened.elapsed().as_secs_f32() / FADE_IN.as_secs_f32()).clamp(0.0, 1.0);
        if p < 1.0 {
            window.request_animation_frame();
        }
        let eased = p * p * (3.0 - 2.0 * p);
        let query = self.field.read(cx).value.trim().to_string();
        let Laid { entries, cols, shown, .. } = self.laid(&query);
        let (kind, height) = self.sheet.as_ref().map_or((compositor(cx), EMPTY_H), |s| (s.compositor, s.height));
        let tags = matches!(kind, Some(CompositorKind::MangoWM | CompositorKind::River | CompositorKind::Pinnacle | CompositorKind::Dwl));
        let accent = readable(palette.primary, &palette);
        let subtitle = match kind {
            Some(k) => tn("1 shortcut · Mandara and {compositor}", "{n} shortcuts · Mandara and {compositor}", entries.len(), &[("n", &entries.len()), ("compositor", &k.target().name())]),
            None => tn("1 shortcut", "{n} shortcuts", entries.len(), &[("n", &entries.len())]),
        };
        let trailing = (!query.is_empty()).then(|| chip("search", tf("{n} found", &[("n", &shown)]), accent, &palette).into_any_element());
        let room = self.output.1 * SCREEN_SHARE_H - (PAD * 2.0 + header_h() + GAP + control_h() + GAP);
        let sheet_h = height.clamp(EMPTY_H, MAX_SHEET_H.min(room.max(EMPTY_H)));
        let body: AnyElement = if self.sheet.is_none() {
            div().h(px(sheet_h)).into_any_element()
        } else if entries.is_empty() {
            let target = kind.map(CompositorKind::target);
            let (title, text) = if self.sheet.as_ref().is_some_and(|s| s.failed) { not_read(target) } else { nothing_listed(target) };
            empty_state("keyboard", title, text, sheet_h, &palette).into_any_element()
        } else if shown == 0 {
            empty_state("search", t("Nothing matches"), tf("No shortcut matches \u{201c}{query}\u{201d}", &[("query", &query)]), sheet_h, &palette).into_any_element()
        } else {
            div()
                .id("keybinds-sheet")
                .h(px(sheet_h))
                .overflow_y_scroll()
                .scroll_fade(px(SCROLL_FADE_PX))
                .track_scroll(&self.scroll)
                .row()
                .items_start()
                .gap(px(COLUMN_GAP_PX))
                .children(cols.iter().map(|col| {
                    div().flex_1().min_w(px(0.0)).flex().flex_col().children(col.iter().enumerate().map(|(i, slot)| match slot {
                        Slot::Head { group, count, continued } => group_head(*group, *count, *continued, i == 0, tags, &palette),
                        Slot::Bind(ix) => {
                            // The rows under one head are one list.
                            let head = |slot: &Slot| matches!(slot, Slot::Head { .. });
                            let from = col[..i].iter().rposition(head).map_or(0, |at| at + 1);
                            let to = col[i..].iter().position(head).map_or(col.len(), |at| i + at);
                            crate::components::lists::item(i - from, to - from, &palette, bind_row(&entries[*ix], &palette))
                        }
                    }))
                }))
                // Fewer columns than the layout holds keep their width.
                .children((cols.len()..COLUMNS).map(|_| div().flex_1()))
                .into_any_element()
        };
        let behind = crate::glass::behind_whole(&palette, window, cx);
        let radius = crate::style::radius(CARD_RADIUS_PX);
        let card = div()
            .id("keybinds-card")
            .w(px(SHEET_W.min(self.output.0 - SCREEN_MARGIN_PX * 2.0)))
            .p(px(PAD))
            .mt(px(RISE_PX * (1.0 - eased)))
            .rounded(px(radius))
            .bodied(behind.as_ref(), radius, crate::glass::opaque(palette.surface_container_low, &palette).hsla())
            .shadow([rim(&palette), elevation(&palette, eased)].concat())
            .flex()
            .flex_col()
            .gap(px(GAP))
            // Presses on the card stay on it (outside closes the sheet).
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header("keyboard", accent, t("Shortcuts"), subtitle, &palette, trailing))
            .child(div().flex().child(search_box("keybinds-clear", &self.field, &query, &palette, cx)))
            .child(body);
        let scrim = palette.surface_dim.mix(Color::hex(SCRIM_BASE_HEX), SCRIM_ALPHA).with_alpha(SCRIM_ALPHA * eased);
        div()
            .size_full()
            .bg(scrim.hsla())
            .opacity(eased)
            .font_family(fonts(cx).ui.clone())
            .text_color(palette.on_surface.hsla())
            .text_start()
            .flex()
            .items_center()
            .justify_center()
            .capture_key_down(|e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(cx);
                    window.remove_window();
                }
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                close(cx);
                window.remove_window();
            })
            .child(card)
            .read_on(behind.as_ref())
    }
}

fn is_open(cx: &App) -> bool {
    cx.try_global::<OpenSheet>().and_then(|o| o.0.as_ref()).is_some_and(|h| cx.windows().iter().any(|w| w.window_id() == h.window_id()))
}

/// Opens the sheet on the focused output (with the keyboard, like the
/// launcher).
fn open(cx: &mut App) {
    if is_open(cx) {
        return;
    }
    let (display, (w, h)) = crate::outputs::overlay_target(cx);
    let mut spec = LayerSurfaceSpec::overlay(SurfaceRole::Launcher, gpui::size(px(w), px(h)), display).with_keyboard(KeyboardInteractivity::Exclusive);
    spec.layer = Layer::Overlay;
    spec.anchor = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
    let handle = cx.open_window(spec.window_options(), move |_, cx| cx.new(|cx| SheetView::new((w, h), cx))).map_err(|e| tracing::error!("shortcuts sheet: {e:#}")).ok();
    cx.set_global(OpenSheet(handle));
}

/// Forgets the open sheet (its window removes itself) or closes it.
fn close(cx: &mut App) {
    let Some(handle) = cx.try_global::<OpenSheet>().and_then(|o| o.0) else { return };
    cx.set_global(OpenSheet(None));
    // Already being removed by its own handler, or closed from outside.
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

fn set_open(open_: Option<bool>, cx: &mut App) -> serde_json::Value {
    let want = open_.unwrap_or(!is_open(cx));
    if want {
        open(cx);
    } else {
        close(cx);
    }
    json!({ "open": want })
}

fn bar_view(palette: &MandaraPalette, _: &mut Window, _: &mut App) -> AnyElement {
    icon("keyboard", crate::style::bar_icon(BAR_ICON_PX), palette.on_surface).into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Shortcuts cheatsheet"), tk("Every keyboard shortcut, Mandara's and your compositor's, in one searchable sheet"), Some(Zone::Right)).opt_in(), |window, cx, _| {
        let bar = model_view(None, bar_view, window, cx);
        PluginInstance {
            bar: Some(bar),
            on_click: Some(Rc::new(|_, cx| {
                set_open(None, cx);
            })),
            ..PluginInstance::empty()
        }
    });
    r.command(
        ID,
        CommandSpec::new_output("keybinds list", tk("Every shortcut: chord, keys, action, description, group and source file (JSON)"), |_, cx| {
            let (tx, rx) = async_channel::bounded(1);
            load(cx, move |read, _| {
                let _ = tx.try_send(match read.failed {
                    Some(err) if read.entries.is_empty() => Err(err),
                    _ => serde_json::to_string(&read.entries).map_err(|e| e.to_string()),
                });
            });
            Ok(Output::Pending(rx))
        })
        .example("keybinds list"),
    );
    r.command(ID, CommandSpec::new("keybinds show", tk("Open the shortcuts cheatsheet"), |_, cx| Ok(set_open(Some(true), cx))).example("keybinds show"));
    r.command(ID, CommandSpec::new("keybinds hide", tk("Close the shortcuts cheatsheet"), |_, cx| Ok(set_open(Some(false), cx))).example("keybinds hide"));
    r.command(ID, CommandSpec::new("keybinds toggle", tk("Open or close the shortcuts cheatsheet (bind this to a key yourself)"), |_, cx| Ok(set_open(None, cx))).example("keybinds toggle"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mandaras_shortcuts_are_listed_only_where_it_writes_them() {
        let mut cfg = ShellConfig::default();
        assert!(cfg.compositor.manage && !cfg.compositor.keybinds.is_empty());
        for target in Target::ALL {
            assert_eq!(written(&cfg, Some(target)).is_empty(), target.self_configured(), "{target:?}");
        }
        cfg.compositor.manage = false;
        assert!(written(&cfg, Some(Target::Niri)).is_empty());
    }

    fn entry(group: Group, desc: &str) -> Entry {
        Entry::new("super+x".into(), "x".into(), desc.into(), group, "mandara".into(), None)
    }

    /// The words are Pinnacle's own default config's.
    #[test]
    fn shortcuts_the_compositor_lists_get_a_fitting_heading() {
        let group = |chord: &str, description: &str, group: &str| {
            let entry = live_entry(mandara_compositor::LiveBind { chord: chord.into(), description: description.into(), group: group.into() });
            assert_eq!(entry.description, if description.is_empty() { group } else { description });
            entry.group
        };
        assert_eq!(group("alt+return", "Spawn a terminal", "Process"), Group::Apps);
        assert_eq!(group("alt+shift+1", "Move the focused window to tag 1", "Tag"), Group::Workspaces);
        assert_eq!(group("alt+shift+c", "Close the focused window", "Window"), Group::Windows);
        assert_eq!(group("xf86audiomute", "Toggle mute", "Media"), Group::Media);
        assert_eq!(group("alt+space", "", "Layout"), Group::Workspaces);
    }

    #[test]
    fn groups_follow_sheet_order_and_filter() {
        let entries = vec![entry(Group::Apps, "Run firefox"), entry(Group::Mandara, "Open the launcher"), entry(Group::Apps, "Run alacritty"), entry(Group::Windows, "Close window")];
        let g = kb::grouped(&entries, "");
        assert_eq!(g.iter().map(|(g, _)| *g).collect::<Vec<_>>(), [Group::Mandara, Group::Windows, Group::Apps]);
        assert_eq!(g[2].1, [2, 0], "sorted by description");
        let g = kb::grouped(&entries, "run");
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn columns_balance_and_repeat_headers() {
        let groups = vec![(Group::Mandara, (0..12).collect::<Vec<_>>()), (Group::Windows, (12..18).collect()), (Group::Apps, (18..21).collect())];
        let cols = columns(&groups, 3);
        assert_eq!(cols.len(), 3);
        let binds: usize = cols.iter().flatten().filter(|c| matches!(c, Slot::Bind(_))).count();
        assert_eq!(binds, 21, "every bind is placed once");
        for col in &cols {
            assert!(matches!(col.first(), Some(Slot::Head { .. })), "each column starts with a header");
            assert!(!matches!(col.last(), Some(Slot::Head { .. })), "no header ends a column");
        }
        assert!(cols.iter().skip(1).any(|c| matches!(c.first(), Some(Slot::Head { continued: true, .. }))), "a long group continues");
        let heights: Vec<f32> = cols.iter().map(|c| column_height(c)).collect();
        let (lo, hi) = heights.iter().fold((f32::MAX, 0.0f32), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
        assert!(hi - lo <= GROUP_H + GROUP_GAP + ROW_H * 2.0, "{heights:?}");
        assert!(columns(&[], 3).iter().all(Vec::is_empty));
    }

    /// A sheet of one or two shortcuts (Pinnacle's, before a config adds
    /// more) once left its header alone in the first column.
    #[test]
    fn a_short_sheet_keeps_its_header_with_its_rows() {
        for binds in 1..=4 {
            let cols = columns(&[(Group::Other, (0..binds).collect())], 3);
            assert_eq!(cols.iter().flatten().filter(|c| matches!(c, Slot::Bind(_))).count(), binds);
            for col in &cols {
                assert!(!matches!(col.last(), Some(Slot::Head { .. })), "{binds} shortcuts: {cols:?}");
            }
            assert!(matches!(cols[0][..2], [Slot::Head { continued: false, .. }, Slot::Bind(0)]), "{binds} shortcuts: {cols:?}");
        }
    }

    #[test]
    fn a_shortcut_without_a_description_says_so() {
        let bind = |description: &str, group: &str| live_entry(mandara_compositor::LiveBind { chord: "super+x".into(), description: description.into(), group: group.into() });
        assert_eq!(bind("", "").description, "No description in your config");
        assert_eq!((bind("", "Windows").description.as_str(), bind("Close", "Windows").description.as_str()), ("Windows", "Close"));
    }

    #[test]
    fn a_sheet_that_could_not_be_read_does_not_claim_to_be_empty() {
        let (title, text) = not_read(Some(Target::Zoolander));
        assert_ne!(title, nothing_listed(Some(Target::Zoolander)).0);
        assert!(text.contains("Zoolander"), "{text}");
    }

    #[test]
    fn an_empty_sheet_says_what_to_do_on_each_compositor() {
        let (title, text) = nothing_listed(Some(Target::KWin));
        assert!(title.contains("System Settings") && text.contains("mandara msg launcher toggle"), "{title}: {text}");
        let (title, text) = nothing_listed(Some(Target::Dwl));
        assert!(title.contains("dwl") && text.contains("config.h") && text.contains("mandara msg launcher toggle"), "{title}: {text}");
        for target in [Target::Aqueous, Target::Labwc, Target::Cosmic, Target::Drift] {
            let (title, text) = nothing_listed(Some(target));
            assert!(title.contains("runs Mandara") && text.contains(target.name()), "{target:?} {title}: {text}");
        }
        for target in [Some(Target::Jay), Some(Target::Pinnacle), Some(Target::Zoolander), Some(Target::Sway), Some(Target::Scroll), None] {
            assert_eq!(nothing_listed(target).0, "No shortcuts found", "{target:?}");
        }
    }
}
