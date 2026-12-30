//! Studio → Compositor: the page of the Compositor plugin (first-party, on
//! by default; switched off, the page offers the plugin instead).
//!
//! * **Overview**: the running compositor, whether Mandara writes its
//!   drop-in and whether the user's config includes it (read off the UI
//!   thread), with Sync, Add include line and Reload. Below it, which
//!   compositor the page edits: the seven Mandara writes a drop-in for
//!   (MangoWM, Niri, Hyprland, Umbriel, Sway, River, scroll) and the nine
//!   that keep their own settings (KWin, Aqueous, labwc, COSMIC, DriftWM,
//!   Jay, Pinnacle, dwl, Zoolander), which get a note on where those live
//!   instead of settings that would do nothing.
//! * **Config doctor**: the compositor's own verdict on its config.
//! * **Window rules**: one-click common rules and a visual builder over
//!   `compositor.window_rules` with tri-state option chips, per-compositor
//!   support dots, and "Pick running window" (`compositor clients`).
//! * **Tag & Layout Studio** (MangoWM), **Columns & outputs** (Niri) and
//!   **Decoration** (Hyprland); Umbriel, Sway, scroll and River get a note.
//! * **Window look**: one-click looks, then gaps, borders and effects.
//!
//! Everything writes the config; the shell's compositor sync regenerates
//! `~/.config/mandara/generated/<compositor>` and reloads — the user's own
//! compositor files are never edited here.

use mandara_ui::bidi::Bidi as _;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Global, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder as _, px,
};
use mandara_compositor::{ClientInfo, MonitorInfo};
use mandara_config::ShellConfig;
use mandara_config::compositor::{
    BorderColors, CompositorConfig, ManagedConfig, OutputRule, RULE_OPTIONS, TagRule, Target,
    WindowRule, emit, include_installed, rule_option_supported,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk, tr};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;
use smallvec::SmallVec;

use super::StudioView;
use super::section_pages::MAX_TABS;
use crate::registry::section_tabs::{self, SectionTab};
use crate::registry::{self, Section};
use crate::tokens::*;

// ── Small shared building blocks (also used by the audio / diagnostics pages) ──

/// A hover tooltip bubble.
pub(super) struct Tip {
    text: SharedString,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
}

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(mandara_ui::fonts::fonts(cx).studio)
            .max_w(px(DIM_420_PX))
            .px(px(SPACE_10_PX))
            .py(px(SPACE_6_PX))
            .rounded(px(RADIUS_9_PX))
            .bg(self.bg)
            .text_color(self.fg)
            .text_size(px(TEXT_12_PX))
            .child(self.text.clone())
    }
}

/// Builds a [`Tip`] for `.tooltip(…)`.
pub(super) fn tip(
    text: impl Into<SharedString>,
    p: &MandaraPalette,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let (text, bg, fg) = (
        text.into(),
        p.surface_container_high.hsla(),
        p.on_surface.hsla(),
    );
    move |_, cx| {
        gpui::AppContext::new(cx, |_| Tip {
            text: text.clone(),
            bg,
            fg,
        })
        .into()
    }
}

/// Radius of a settings card, from the selected Look's card design.
pub(super) fn card_radius() -> f32 {
    mandara_ui::style::studio_card_metrics().map_or(RADIUS_20_PX, |(radius, _)| radius)
}

/// The padding inside a settings card.
pub(super) fn card_padding() -> f32 {
    mandara_ui::style::studio_card_metrics().map_or(SPACE_18_PX, |(_, padding)| padding)
}

/// A settings card. Children (hover fills, bands, previews) are clipped to
/// its rounded corners.
pub(super) fn card(p: &MandaraPalette) -> Div {
    // Shaped and lifted in the card designs of Themes → Components.
    use mandara_ui::components::surfaces::{CardSurface as _, Fill};
    let radius = card_radius();
    let padding = card_padding();
    div()
        .clipped_card_surface(radius, Fill(p.surface_container, None), Vec::new(), p)
        .p(px(padding))
        .row()
        .flex_col()
        .gap(px(SPACE_12_PX))
}

/// A section's title over its card: the same calm header every grouped
/// page uses (no accent: the accent marks choices and actions).
pub(super) fn group_title(text: impl Into<SharedString>, p: &MandaraPalette) -> Div {
    div()
        .px(px(SPACE_4_PX))
        .text_size(px(TEXT_15_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.on_surface.hsla())
        .child(text.into())
}

pub(super) fn heading(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    p: &MandaraPalette,
) -> Div {
    div()
        .row()
        .flex_col()
        .gap(px(SPACE_3_PX))
        .child(
            div()
                .text_size(px(TEXT_14_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(TEXT_12_PX))
                .line_height(px(LEADING_17_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(mandara_ui::bidi::paragraph(detail)),
        )
}

pub(super) fn badge(text: impl Into<SharedString>, color: Color) -> Div {
    div()
        .px(px(SPACE_9_PX))
        .h(px(DIM_22_PX))
        .rounded_full()
        .row()
        .items_center()
        .flex_none()
        .bg(color.with_alpha(ALPHA_16).hsla())
        .text_color(color.hsla())
        .text_size(px(TEXT_11_PX))
        .child(text.into())
}

/// A Studio button (filled for the main action, tonal otherwise) in the
/// button design picked under Themes → Components.
pub(super) fn button(
    id: impl Into<SharedString>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    filled: bool,
    p: &MandaraPalette,
) -> Stateful<Div> {
    button_as(
        mandara_ui::style::button_design(),
        Into::<SharedString>::into(id),
        icon_name,
        label,
        filled,
        p,
    )
}

/// [`button`] in `design` (the Components previews draw every design).
/// `id` is the button's own: the press of a morphing design is tracked by
/// it, so buttons drawn side by side need different ones.
pub(super) fn button_as(
    design: mandara_ui::components::ButtonDesign,
    id: impl Into<gpui::ElementId>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    filled: bool,
    p: &MandaraPalette,
) -> Stateful<Div> {
    let (bg, fg) = if filled {
        (p.primary, p.on_primary)
    } else {
        (p.surface_container_high, p.on_surface)
    };
    let id: gpui::ElementId = id.into();
    let el = div().id(id.clone()).h(px(DIM_34_PX)).px(px(SPACE_14_PX));
    let el = if design == mandara_ui::components::ButtonDesign::Classic {
        el.rounded_full()
            .bg(bg.hsla())
            .hover(|s| s.opacity(ALPHA_88))
    } else {
        let ink = mandara_ui::components::buttons::Ink {
            bg: Some(bg),
            hover: bg.mix(fg, ALPHA_8),
            outline: None,
        };
        mandara_ui::components::buttons::dress(el, id, DIM_34_PX, false, ink, design, Some(p))
    };
    el.row()
        .flex_none()
        .items_center()
        .gap(px(SPACE_7_PX))
        .cursor_pointer()
        .text_color(fg.hsla())
        .text_size(px(TEXT_12_5_PX))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(
            icon_name,
            ICON_14_PX,
            if filled { p.on_primary } else { p.primary },
        ))
        .child(label.into())
}

/// A Studio filter chip in the chip design picked under Themes → Components.
pub(super) fn chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    p: &MandaraPalette,
) -> Stateful<Div> {
    chip_as(mandara_ui::style::chip_design(), id, label, active, p)
}

/// [`chip`] in `design`: Material's outlined filter chip (a check and a
/// tint when chosen), an outlined pill (Connected), or a label with a bar
/// under it when chosen (Tabs).
pub(super) fn chip_as(
    design: mandara_ui::components::ChipDesign,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    p: &MandaraPalette,
) -> Stateful<Div> {
    use mandara_ui::components::{ChipDesign, chips};
    let el = div()
        .id(id.into())
        .h(px(DIM_30_PX))
        .px(px(SPACE_12_PX))
        .row()
        .flex_none()
        .items_center()
        .gap(px(SPACE_6_PX))
        .cursor_pointer()
        .text_size(px(TEXT_12_5_PX));
    if design == ChipDesign::Classic {
        return el
            .rounded(px(RADIUS_10_PX))
            .when(active, |el| {
                el.bg(p.primary.hsla())
                    .text_color(p.on_primary.hsla())
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!active, |el| {
                el.bg(p.surface_container_high.hsla())
                    .text_color(p.on_surface_variant.hsla())
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
            })
            .child(label.into());
    }
    if design == ChipDesign::Tabs {
        // A label; the chosen one in the accent over its bar.
        return el
            .relative()
            .rounded_t(px(RADIUS_10_PX))
            .when(active, |el| {
                el.text_color(p.primary.hsla())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(chips::tab_bar(p.primary))
            })
            .when(!active, |el| {
                el.text_color(p.on_surface_variant.hsla())
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
            })
            .child(label.into());
    }
    let material = design == ChipDesign::Material;
    el.rounded(px(chips::chip_radius(design, DIM_30_PX)))
        .when(active && material, |el| {
            el.bg(chips::chosen(p).hsla())
                .text_color(p.primary.hsla())
                .font_weight(FontWeight::MEDIUM)
                .child(icon("check", ICON_14_PX, p.primary))
        })
        .when(active && !material, |el| {
            el.bg(p.primary.hsla())
                .text_color(p.on_primary.hsla())
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |el| {
            el.border_1()
                .border_color(chips::outline(p).hsla())
                .text_color(p.on_surface_variant.hsla())
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
        })
        .child(label.into())
}

/// An inline slider for an optional number: "Off" chip when unset.
#[allow(clippy::too_many_arguments)]
pub(super) fn opt_slider(
    id: SharedString,
    value: Option<f32>,
    (min, max, step): (f32, f32, f32),
    default: f32,
    format: fn(f32) -> String,
    unset: &'static str,
    apply: Rc<dyn Fn(&mut ShellConfig, Option<f32>)>,
    p: &MandaraPalette,
) -> AnyElement {
    match value {
        None => {
            let apply = apply.clone();
            chip(SharedString::from(format!("{id}-set")), tr(unset), false, p)
                .child(icon("plus", ICON_11_PX, p.primary))
                .on_click(move |_, _, cx| {
                    let apply = apply.clone();
                    update_config(cx, move |c| apply(c, Some(default)));
                })
                .into_any_element()
        }
        Some(v) => {
            let (slide, reset) = (apply.clone(), apply);
            div()
                .row()
                .items_center()
                .gap(px(SPACE_10_PX))
                .child(div().w(px(DIM_150_PX)).child(mandara_ui::kit::slider(
                    id.clone(),
                    ((v - min) / (max - min)).clamp(0.0, 1.0),
                    p,
                    move |f, _, cx| {
                        let raw = min + (max - min) * f;
                        let snapped = ((raw / step).round() * step).clamp(min, max);
                        let slide = slide.clone();
                        update_config(cx, move |c| slide(c, Some(snapped)));
                    },
                )))
                .child(
                    div()
                        .w(px(DIM_44_PX))
                        .text_size(px(TEXT_12_PX))
                        .font_features(mandara_ui::fonts::tabular_nums())
                        .text_color(p.on_surface_variant.hsla())
                        .child(format(v)),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-reset")))
                        .size(px(DIM_24_PX))
                        .rounded_full()
                        .row()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
                        .child(icon("close", ICON_11_PX, p.on_surface_variant))
                        .on_click(move |_, _, cx| {
                            let reset = reset.clone();
                            update_config(cx, move |c| reset(c, None));
                        }),
                )
                .into_any_element()
        }
    }
}

pub(super) fn percent(v: f32) -> String {
    format!("{:.0}%", v * PERCENT)
}

// ── Page state ──────────────────────────────────────────────────────────────

/// Clients for the window picker: `None` while loading.
type Loaded<T> = Option<Result<Vec<T>, String>>;

#[derive(Default)]
struct CompositorStudio {
    /// Selected compositor tab (`None` = the running one).
    tab: Option<Target>,
    /// Window picker: the rule it fills (`None` = a new rule) and its list,
    /// sorted once when it arrives and shared with every frame that draws it.
    picker: Option<(Option<usize>, Option<Result<Rc<[ClientInfo]>, String>>)>,
    /// Tag & Layout Studio selection (1..=9).
    tag: u32,
    monitors: Loaded<MonitorInfo>,
    monitors_at: Option<Instant>,
    /// The previewed drop-in text and what it was generated from.
    preview_text: Option<(Target, CompositorConfig, Option<BorderColors>, SharedString)>,
    /// "Include line installed" per target, read in the background.
    included: Option<(Instant, [bool; Target::ALL.len()])>,
    /// An include check is running.
    included_loading: bool,
    /// Moved on by every overview action: an include check started before
    /// it is dropped (its answer may predate the action).
    included_gen: u64,
    /// The last overview action's outcome (`true` = it worked).
    action_note: Option<(bool, SharedString)>,
    /// An overview action is running.
    action_busy: bool,
    /// Open the window picker on first show (`…_TAB=<tab>,picker`).
    auto_picker: bool,
    /// Moved on by [`CompositorStudio::release`]: an answer started in an
    /// earlier visit of the page is dropped.
    visit: u64,
}
impl Global for CompositorStudio {}

impl CompositorStudio {
    /// Whether the page holds anything [`CompositorStudio::release`] would drop.
    fn holds(&self) -> bool {
        self.picker.is_some()
            || self.monitors.is_some()
            || self.monitors_at.is_some()
            || self.preview_text.is_some()
            || self.included.is_some()
            || self.included_loading
            || self.action_note.is_some()
            || self.action_busy
    }

    /// Lets go of what the page loaded (the window list, the outputs, the
    /// drop-in preview, the include check, the last action's note) and
    /// makes the answers still on their way stale. Only the chosen
    /// compositor and tag stay, so coming back looks the same.
    fn release(&mut self) {
        *self = Self {
            tab: self.tab,
            tag: self.tag,
            included_gen: self.included_gen.wrapping_add(1),
            visit: self.visit.wrapping_add(1),
            ..Self::default()
        };
    }

    /// Clears the in-flight marks when their page closed before they
    /// finished, so the next page checks and acts again.
    fn settle(cx: &mut gpui::App) {
        if cx.has_global::<CompositorStudio>() {
            let st = cx.global_mut::<CompositorStudio>();
            st.included_loading = false;
            st.action_busy = false;
        }
    }
}

/// The window picker's order: Studio itself last, then by app and title.
fn picker_order(mut clients: Vec<ClientInfo>) -> Rc<[ClientInfo]> {
    clients.sort_by_cached_key(|c| (c.app_id == mandara_core::STUDIO_APP_ID, c.app_id.to_lowercase(), c.title.clone()));
    clients.into()
}

/// Releases the Compositor page's loaded state and its Config doctor
/// reports (the page was left, Studio hidden, or the plugin switched off).
pub(super) fn release(cx: &mut gpui::App) {
    if cx.try_global::<CompositorStudio>().is_some_and(CompositorStudio::holds) {
        cx.global_mut::<CompositorStudio>().release();
    }
    super::config_doctor::release(cx);
}

/// The page's tabs, by their route names (`registry/section_tabs.rs`).
const OVERVIEW: &str = "overview";
const LOOK: &str = "look";
const RULES: &str = "rules";
const LAYOUTS: &str = "layouts";
const FILE: &str = "file";
/// Tallest the generated file grows before it scrolls.
const FILE_MAX_H_PX: f32 = 560.0;

/// Whether the page has the tab `slug` for `target`: a compositor that keeps
/// its own settings has only the overview, and the layouts are for the three
/// with layout settings.
fn has_tab(target: Target, slug: &str) -> bool {
    match slug {
        OVERVIEW => true,
        LAYOUTS => matches!(target, Target::Mango | Target::Niri | Target::Hyprland),
        _ => !target.self_configured(),
    }
}

/// Percent per whole.
const PERCENT: f32 = 100.0;
/// MangoWM tags (1…9).
const TAGS: u32 = 9;
/// Tag & Layout Studio: the board and chip grids are `TAG_GRID` and
/// `LAYOUT_CHIP_GRID` (tokens.rs). Layout sketch inside a layout chip:
const LAYOUT_CHIP_GLYPH_W_PX: f32 = 58.0;
const LAYOUT_CHIP_GLYPH_H_PX: f32 = 32.0;
/// Sketches wider than this use the large "default" label.
const GLYPH_LARGE_W_PX: f32 = 70.0;
/// Gap between the windows of a layout sketch.
const GLYPH_GAP_PX: f32 = 1.5;
/// Opacity of a sketch's secondary windows (a deck's stacked one shows more).
const GLYPH_TILE_ALPHA: f32 = 0.32;
const GLYPH_DECK_ALPHA: f32 = 0.55;
/// App icons in a rule card and in the window picker.
const RULE_APP_ICON_PX: f32 = 30.0;
const PICKER_APP_ICON_PX: f32 = 28.0;
/// Outputs for the monitor pickers are re-read this often while shown.
const MONITORS_REFRESH: Duration = Duration::from_secs(10);
/// "Include line installed" is re-read from the user's config this often.
const INCLUDE_REFRESH: Duration = Duration::from_secs(3);
/// Column widths closer than this are the same preset.
const SAME_WIDTH_EPSILON: f32 = 0.01;

fn running() -> Option<Target> {
    mandara_compositor::detected().map(mandara_compositor::CompositorKind::target)
}

pub(super) fn target_name(t: Target) -> &'static str {
    t.name()
}

fn target_index(t: Target) -> usize {
    t.index()
}

/// `^…$` around `s` with regex metacharacters escaped.
pub fn exact_regex(s: &str) -> String {
    let mut out = String::from("^");
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('$');
    out
}

/// What's wrong with pattern `s`, in words, from a real parse (Rust's
/// regex syntax, which notification rules use and Niri reads; the other
/// compositors' engines accept the same everyday patterns). Look-around and
/// back-references are flagged too: not every compositor has them.
pub fn regex_problem(s: &str) -> Option<&'static str> {
    use regex_syntax::ast::ErrorKind as Kind;
    let error = regex_syntax::ast::parse::Parser::new().parse(s).err()?;
    Some(match error.kind() {
        Kind::GroupUnclosed => tk("has an unclosed group"),
        Kind::GroupUnopened => tk("closes a group it never opened"),
        Kind::ClassUnclosed => tk("has an unclosed [ ] set"),
        Kind::EscapeUnexpectedEof => tk("ends with a lone backslash"),
        Kind::RepetitionMissing => tk("repeats nothing; for any text write .* instead of *"),
        Kind::UnsupportedLookAround | Kind::UnsupportedBackreference => {
            tk("uses look-around or a back-reference, which not every compositor supports")
        }
        _ => tk("isn't a valid regular expression"),
    })
}

/// Display name + English help of a window-rule option.
fn option_label(name: &str) -> (&'static str, &'static str) {
    match name {
        "floating" => (tk("Floating"), tk("Open as a floating window")),
        "global" => (
            tk("Global"),
            tk("Visible on every tag / workspace (pinned)"),
        ),
        "overlay" => (tk("Overlay"), tk("Always above other windows")),
        "focused_opacity" => (tk("Focused opacity"), tk("Opacity while focused")),
        "unfocused_opacity" => (
            tk("Unfocused opacity"),
            tk("Opacity while another window has focus"),
        ),
        "no_blur" => (tk("No blur"), tk("Never blur behind this window")),
        "no_shadow" => (tk("No shadow"), tk("Draw no drop shadow")),
        "confine_pointer" => (
            tk("Confine pointer"),
            tk("Keep the pointer inside the window (games)"),
        ),
        "force_tiled_state" => (
            tk("Force tiled state"),
            tk("Tell the app it is tiled, even when floating"),
        ),
        "fullscreen" => (tk("Fullscreen"), tk("Open in fullscreen")),
        "maximized" => (tk("Maximized"), tk("Open maximized")),
        "no_focus" => (tk("No focus"), tk("Open without taking the focus")),
        _ => ("", ""),
    }
}

fn rule_flag<'a>(r: &'a mut WindowRule, name: &str) -> Option<&'a mut Option<bool>> {
    Some(match name {
        "floating" => &mut r.floating,
        "global" => &mut r.global,
        "overlay" => &mut r.overlay,
        "no_blur" => &mut r.no_blur,
        "no_shadow" => &mut r.no_shadow,
        "confine_pointer" => &mut r.confine_pointer,
        "force_tiled_state" => &mut r.force_tiled_state,
        "fullscreen" => &mut r.fullscreen,
        "maximized" => &mut r.maximized,
        "no_focus" => &mut r.no_focus,
        _ => return None,
    })
}

fn rule_opacity<'a>(r: &'a mut WindowRule, name: &str) -> Option<&'a mut Option<f32>> {
    Some(match name {
        "focused_opacity" => &mut r.focused_opacity,
        "unfocused_opacity" => &mut r.unfocused_opacity,
        _ => return None,
    })
}

/// MangoWM layouts: (config name, label).
pub const MANGO_LAYOUTS: &[(&str, &str)] = &[
    ("tile", tk("Master-Stack")),
    ("scroller", tk("Scroller")),
    ("monocle", tk("Monocle")),
    ("grid", tk("Grid")),
    ("deck", tk("Deck")),
    ("center_tile", tk("Center tile")),
    ("right_tile", tk("Right tile")),
    ("dwindle", tk("Dwindle")),
    ("vertical_tile", tk("Vertical tile")),
    ("vertical_scroller", tk("Vertical scroller")),
    ("vertical_grid", tk("Vertical grid")),
    ("vertical_deck", tk("Vertical deck")),
];

/// Window rectangles (fractions of the screen) that sketch a layout.
pub fn layout_sketch(layout: &str) -> &'static [(f32, f32, f32, f32)] {
    match layout {
        "tile" => &[
            (0.0, 0.0, 0.56, 1.0),
            (0.56, 0.0, 0.44, 0.5),
            (0.56, 0.5, 0.44, 0.5),
        ],
        "right_tile" => &[
            (0.44, 0.0, 0.56, 1.0),
            (0.0, 0.0, 0.44, 0.5),
            (0.0, 0.5, 0.44, 0.5),
        ],
        "center_tile" => &[
            (0.24, 0.0, 0.52, 1.0),
            (0.0, 0.0, 0.24, 1.0),
            (0.76, 0.0, 0.24, 1.0),
        ],
        "scroller" => &[
            (0.2, 0.0, 0.6, 1.0),
            (0.0, 0.0, 0.17, 1.0),
            (0.83, 0.0, 0.17, 1.0),
        ],
        "vertical_scroller" => &[
            (0.0, 0.2, 1.0, 0.6),
            (0.0, 0.0, 1.0, 0.17),
            (0.0, 0.83, 1.0, 0.17),
        ],
        "monocle" => &[(0.0, 0.0, 1.0, 1.0)],
        "grid" | "vertical_grid" => &[
            (0.0, 0.0, 0.5, 0.5),
            (0.5, 0.0, 0.5, 0.5),
            (0.0, 0.5, 0.5, 0.5),
            (0.5, 0.5, 0.5, 0.5),
        ],
        "deck" => &[
            (0.0, 0.0, 0.56, 1.0),
            (0.62, 0.0, 0.38, 1.0),
            (0.56, 0.08, 0.38, 0.92),
        ],
        "vertical_deck" => &[
            (0.0, 0.0, 1.0, 0.56),
            (0.0, 0.62, 1.0, 0.38),
            (0.08, 0.56, 0.92, 0.38),
        ],
        "vertical_tile" => &[
            (0.0, 0.0, 1.0, 0.56),
            (0.0, 0.56, 0.5, 0.44),
            (0.5, 0.56, 0.5, 0.44),
        ],
        "dwindle" => &[
            (0.0, 0.0, 0.5, 1.0),
            (0.5, 0.0, 0.5, 0.5),
            (0.5, 0.5, 0.25, 0.5),
            (0.75, 0.5, 0.25, 0.5),
        ],
        _ => &[],
    }
}

/// A miniature drawing of a layout: rounded window tiles, the first (the
/// master / focused one) in the accent color.
pub(super) fn layout_glyph(
    layout: Option<&str>,
    w: f32,
    h: f32,
    accent: Color,
    p: &MandaraPalette,
) -> Div {
    let frame = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(RADIUS_5_PX))
        .bg(p.surface_dim.hsla());
    let Some(layout) = layout else {
        // No rule: an empty frame that says it keeps the default.
        return frame
            .border_1()
            .border_color(p.outline.with_alpha(ALPHA_25).hsla())
            .row()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(px(if w > GLYPH_LARGE_W_PX {
                        TEXT_18_PX
                    } else {
                        TEXT_13_PX
                    }))
                    .text_color(p.on_surface_variant.with_alpha(ALPHA_45).hsla())
                    .child("·  ·  ·"),
            );
    };
    let gap = GLYPH_GAP_PX;
    frame.children(
        layout_sketch(layout)
            .iter()
            .enumerate()
            .map(|(i, (x, y, rw, rh))| {
                let c = if i == 0 {
                    accent
                } else {
                    p.on_surface_variant
                        .with_alpha(if layout.contains("deck") && i == 2 {
                            GLYPH_DECK_ALPHA
                        } else {
                            GLYPH_TILE_ALPHA
                        })
                };
                div()
                    .absolute()
                    .left(px(x * w + gap))
                    .top(px(y * h + gap))
                    .w(px((rw * w - 2.0 * gap).max(1.0)))
                    .h(px((rh * h - 2.0 * gap).max(1.0)))
                    .rounded(px(RADIUS_3_PX))
                    .bg(c.hsla())
            }),
    )
}

impl StudioView {
    /// The Compositor plugin was switched off or removed: drop what its
    /// page loaded, even if the page isn't shown.
    pub(super) fn release_compositor(&mut self, cx: &mut Context<Self>) {
        release(cx);
    }

    fn comp_state<'a>(cx: &'a mut Context<Self>) -> &'a mut CompositorStudio {
        if !cx.has_global::<CompositorStudio>() {
            // `MANDARA_STUDIO_COMPOSITOR_TAB=niri` opens another tab first
            // (screenshots, layout testing).
            let env = std::env::var("MANDARA_STUDIO_COMPOSITOR_TAB").unwrap_or_default();
            let auto_picker = env.ends_with(",picker");
            let tab = Target::parse(env.trim_end_matches(",picker"));
            cx.set_global(CompositorStudio {
                tag: 1,
                tab,
                auto_picker,
                ..Default::default()
            });
        }
        cx.global_mut::<CompositorStudio>()
    }

    /// Loads the outputs (for monitor pickers) every 10 s while shown.
    fn refresh_monitors(cx: &mut Context<Self>) {
        let st = Self::comp_state(cx);
        if st
            .monitors_at
            .is_some_and(|t| t.elapsed() < MONITORS_REFRESH)
        {
            return;
        }
        st.monitors_at = Some(Instant::now());
        let visit = st.visit;
        let Some(task) = crate::perf::query(&["compositor", "monitors"], cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = task.await.and_then(|v| {
                serde_json::from_value::<Vec<MonitorInfo>>(v).map_err(|e| e.to_string())
            });
            let _ = this.update(cx, |_, cx| {
                let st = Self::comp_state(cx);
                if st.visit == visit {
                    st.monitors = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_picker(&mut self, rule: Option<usize>, cx: &mut Context<Self>) {
        let st = Self::comp_state(cx);
        st.picker = Some((rule, None));
        let visit = st.visit;
        cx.notify();
        let Some(task) = crate::perf::query(&["compositor", "clients"], cx) else {
            Self::comp_state(cx).picker = Some((
                rule,
                Some(Err(t("Studio isn't connected to the shell").into())),
            ));
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = task.await.and_then(|v| {
                serde_json::from_value::<Vec<ClientInfo>>(v).map_err(|e| e.to_string())
            }).map(picker_order);
            let _ = this.update(cx, |_, cx| {
                let st = Self::comp_state(cx);
                if st.visit != visit {
                    return;
                }
                if let Some((r, list)) = st.picker.as_mut()
                    && *r == rule
                {
                    *list = Some(result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads, off the UI thread, whether each compositor's config includes
    /// Mandara's drop-in (it opens the user's files, following includes),
    /// every few seconds while the page shows.
    fn refresh_included(cx: &mut Context<Self>) {
        let st = Self::comp_state(cx);
        if st.included_loading || st.included.is_some_and(|(at, _)| at.elapsed() < INCLUDE_REFRESH) {
            return;
        }
        st.included_loading = true;
        let generation = st.included_gen;
        let visit = st.visit;
        let task = cx.background_executor().spawn(async { Target::ALL.map(include_installed) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let shown = this.update(cx, |_, cx| {
                let st = Self::comp_state(cx);
                // An action finished meanwhile: this answer may predate it,
                // so the next render checks again.
                if st.included_gen == generation {
                    st.included = Some((Instant::now(), found));
                }
                // A check of an earlier visit doesn't end this visit's own.
                if st.visit == visit {
                    st.included_loading = false;
                }
                cx.notify();
            });
            // The page went away meanwhile: the next one checks afresh.
            if shown.is_err() {
                cx.update(CompositorStudio::settle);
            }
        })
        .detach();
    }

    /// Runs an overview action (`compositor sync`, `install-include`,
    /// `reload`) in the shell, then re-reads the include state. `done`
    /// words the outcome from the shell's answer.
    fn comp_action(
        &mut self,
        args: &'static [&'static str],
        done: impl FnOnce(&serde_json::Value) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        if Self::comp_state(cx).action_busy {
            return;
        }
        let Some(task) = crate::perf::query(args, cx) else {
            Self::comp_state(cx).action_note = Some((false, t("Studio isn't connected to the shell").into()));
            cx.notify();
            return;
        };
        let st = Self::comp_state(cx);
        st.action_busy = true;
        st.action_note = None;
        let visit = st.visit;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let shown = this.update(cx, |_, cx| {
                let st = Self::comp_state(cx);
                // The page was left meanwhile: its note went with it.
                if st.visit != visit {
                    return;
                }
                st.action_busy = false;
                st.included = None;
                st.included_gen = st.included_gen.wrapping_add(1);
                st.action_note = Some(match result {
                    Ok(answer) => (true, done(&answer).into()),
                    Err(error) => (false, error.into()),
                });
                cx.notify();
            });
            if shown.is_err() {
                cx.update(CompositorStudio::settle);
            }
        })
        .detach();
    }

    pub(super) fn compositor_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plugin = mandara_ui::plugins::compositor::ID;
        let on = cx
            .try_global::<mandara_plugins::PluginRegistry>()
            .is_none_or(|r| r.is_enabled(plugin, &cfg.plugins));
        if !on {
            release(cx);
            return self.plugin_gate(plugin, &GATE, p, window, cx);
        }
        // `…_TAB=<compositor>,picker` opens the window picker's own tab.
        if std::mem::take(&mut Self::comp_state(cx).auto_picker) {
            self.section_tab = section_tabs::parse(Section::Compositor, RULES);
            self.open_picker(None, cx);
        }
        let live = running();
        let target = Self::comp_state(cx).tab.or(live).unwrap_or(Target::Mango);
        let tabs: SmallVec<[&'static SectionTab; MAX_TABS]> = section_tabs::of(Section::Compositor).iter().filter(|t| has_tab(target, t.slug)).collect();
        // A tab the chosen compositor lacks leads back to the first.
        let tab = Some(self.section_tab_of(Section::Compositor)).filter(|t| tabs.contains(t)).unwrap_or(tabs[0]);
        // Off "Manage compositor drop-in", the editors would save settings
        // Mandara never writes: each tab shows why instead (the rows lock
        // themselves with the same reason).
        let lock = registry::drop_in_locked(cfg, live);
        let locked = |title: &'static str| lock.map(|reason| card(p).child(heading(t(title), tr(reason), p)).into_any_element());
        let mut body: Vec<AnyElement> = Vec::with_capacity(4);
        if tab.slug != OVERVIEW && live != Some(target) {
            body.push(Self::comp_other(target, p, cx));
        }
        match tab.slug {
            LOOK => {
                body.push(match locked(tk("Quick looks")) {
                    Some(why) => why,
                    None => self.look_presets(cfg, p, cx),
                });
                body.push(self.tab_rows(tab, cfg, p, cx));
            }
            RULES => body.push(match locked(tk("Window rules")) {
                Some(why) => why,
                None => self.window_rules(cfg, target, p, cx),
            }),
            LAYOUTS => {
                Self::refresh_monitors(cx);
                let group = |names: &'static [&'static str]| names.iter().flat_map(|g| registry::in_section(Section::Compositor).filter(move |s| s.group == *g));
                match target {
                    Target::Niri => {
                        body.push(self.rows(group(&["Niri"]), cfg, p, cx));
                        body.push(match locked(tk("Columns & outputs")) {
                            Some(why) => why,
                            None => self.niri_studio(cfg, p, cx),
                        });
                    }
                    Target::Hyprland => body.push(self.rows(group(&["Hyprland", registry::system_settings::HYPR_LAYOUT]), cfg, p, cx)),
                    _ => {
                        body.push(match locked(tk("Tag & layout studio")) {
                            Some(why) => why,
                            None => {
                                let head = super::fold::FoldHead { title: t("Tag & layout studio").into(), preview: t("Pick a tag, then its layout, master share and scroller width. Tags without a rule keep MangoWM's default.").to_string(), badge: None, trailing: None, closed: false };
                                self.fold("Tag & layout studio", head, p, cx, |this, cx| this.tag_studio(cfg, p, cx))
                            }
                        });
                        body.push(self.rows(group(&["MangoWM"]), cfg, p, cx));
                    }
                }
            }
            FILE => body.push(self.dropin_preview(cfg, target, p, cx)),
            _ => {
                Self::refresh_included(cx);
                body.push(self.comp_overview(cfg, live, target, p, cx));
                // The compositor's own verdict on the config comes next.
                body.push(self.config_doctor(cfg, target, p, cx));
                body.push(self.tab_rows(tab, cfg, p, cx));
                // A compositor that keeps its own settings gets where they
                // live; one without a page of its own, how its drop-in
                // combines with the user's config.
                let about = if target.self_configured() {
                    Some((tf("{compositor} keeps its own settings", &[("compositor", &target_name(target))]), elsewhere_note(target)))
                } else {
                    (!has_tab(target, LAYOUTS)).then(|| (tf("How {compositor} reads Mandara's settings", &[("compositor", &target_name(target))]), drop_in_note(target)))
                };
                body.extend(about.map(|(title, note)| card(p).child(heading(title, note, p)).into_any_element()));
            }
        }
        self.section_page_of("compositor-tabs", &tabs, tab, body, p, window, cx)
    }

    /// Over a tab that edits another compositor than the running one: whose
    /// settings these are, and the way back to choosing.
    fn comp_other(target: Target, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_10_PX))
            .text_size(px(TEXT_12_5_PX))
            .text_color(p.on_surface_variant.hsla())
            .child(mandara_ui::bidi::paragraph(tf("These settings are for {compositor}, which isn't running.", &[("compositor", &target_name(target))])))
            .child(
                super::keyboard::key_target(button("comp-other", "tiles", t("Choose a compositor"), false, p), p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(tab) = section_tabs::parse(Section::Compositor, OVERVIEW) {
                        this.show_section_tab(tab, cx);
                    }
                })),
            )
            .into_any_element()
    }

    /// The page's head: what runs, what Mandara does with it, the actions
    /// that fix the usual gaps, and which compositor the page edits.
    fn comp_overview(
        &mut self,
        cfg: &ShellConfig,
        live: Option<Target>,
        tab: Target,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (included, busy, note) = {
            let st = Self::comp_state(cx);
            (st.included.map(|(_, v)| v[target_index(tab)]), st.action_busy, st.action_note.clone())
        };
        let state = DropInState::of(tab, live, cfg.compositor.manage, included);
        let title = match live {
            Some(target) => tf("Running {compositor}", &[("compositor", &target_name(target))]),
            None => t("No supported compositor is running").to_string(),
        };
        let badges = div()
            .row()
            .flex_wrap()
            .gap(px(SPACE_6_PX))
            .when(!matches!(state, DropInState::Elsewhere), |el| {
                el.child(if matches!(state, DropInState::Off) {
                    badge(t("Drop-in off"), p.warning_amber)
                } else {
                    badge(t("Drop-in on"), p.success_emerald)
                })
            })
            .when(matches!(state, DropInState::Missing), |el| el.child(badge(t("Not included yet"), p.warning_amber)))
            .when(matches!(state, DropInState::Live), |el| el.child(badge(t("Included"), p.success_emerald)));
        let live_tab = live == Some(tab);
        let actions = div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_8_PX))
            // River's init is a script Mandara never edits: the status line
            // gives the line to add by hand.
            .when(live_tab && tab != Target::River && matches!(state, DropInState::Missing), |el| {
                let file = tab.user_config().display().to_string();
                el.child(
                    button("comp-install-include", "plus", t("Add include line"), true, p)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let file = file.clone();
                            this.comp_action(&["compositor", "install-include"], move |_| tf("Include added to {file} (backup kept)", &[("file", &file)]), cx)
                        })),
                )
            })
            .when(live_tab && matches!(state, DropInState::Live | DropInState::Missing), |el| {
                el.child(
                    button("comp-sync", "download", t("Write now"), false, p)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.comp_action(
                            &["compositor", "sync"],
                            // Not included yet: written, but nothing reloaded.
                            |answer| if answer.get("included").and_then(serde_json::Value::as_bool) == Some(false) {
                                t("Regenerated Mandara's drop-in.").to_string()
                            } else {
                                t("Wrote the drop-in and reloaded the compositor.").to_string()
                            },
                            cx,
                        ))),
                )
            })
            .when_some(registry::reload_locked().filter(|_| live_tab), |el, reason| {
                el.child(button("comp-reload", "refresh", t("Reload compositor"), false, p).opacity(ALPHA_50).cursor_default()).child(
                    div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t(reason))),
                )
            })
            .when(live_tab && registry::reload_locked().is_none(), |el| {
                el.child(
                    button("comp-reload", "refresh", t("Reload compositor"), false, p)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.comp_action(&["compositor", "reload"], |_| t("Asked the compositor to reload its config.").to_string(), cx))),
                )
            })
            .when(busy, |el| el.child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(t("Working…"))));
        let note = note.map(|(ok, text)| {
            div()
                .text_size(px(TEXT_12_PX))
                .line_height(px(LEADING_17_PX))
                .text_color(if ok { p.success_emerald.hsla() } else { p.urgent_coral.hsla() })
                .child(mandara_ui::bidi::paragraph(text))
        });
        card(p)
            .child(heading(title, status_line(tab, live, cfg.compositor.manage, included), p))
            .child(badges)
            .child(actions)
            .children(note)
            .child(self.comp_targets(live, tab, p, cx))
            .into_any_element()
    }

    /// Which compositor the page edits: those Mandara writes a drop-in for,
    /// then those that keep their own settings. The running one is marked.
    fn comp_targets(&mut self, live: Option<Target>, tab: Target, p: &MandaraPalette, cx: &mut Context<Self>) -> Div {
        let line = |label: &'static str, targets: Vec<Target>, cx: &mut Context<Self>| {
            // Chips that don't fit wrap under the first chip, not under the label.
            let chips = div()
                .row()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap(px(SPACE_6_PX))
                .children(targets.into_iter().map(|target| {
                    // On the chosen chip's accent the dot takes the label's colour.
                    let dot = if target == tab && mandara_ui::style::chip_design() == mandara_ui::components::ChipDesign::Classic { p.on_primary } else { p.success_emerald };
                    chip(SharedString::from(format!("comp-tab-{}", target.id())), target_name(target), target == tab, p)
                        .when(live == Some(target), |el| el.child(div().size(px(SPACE_6_PX)).rounded_full().bg(dot.hsla())))
                        .when(live == Some(target), |el| el.tooltip(tip(t("Running"), p)))
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            Self::comp_state(cx).tab = Some(target);
                            cx.notify();
                        }))
                }));
            div()
                .row()
                .items_start()
                .gap(px(SPACE_6_PX))
                .child(
                    div()
                        .row()
                        .flex_none()
                        .items_center()
                        .w(px(DIM_150_PX))
                        .min_h(px(DIM_30_PX))
                        .text_size(px(TEXT_12_PX))
                        .line_height(px(LEADING_17_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .child(mandara_ui::bidi::paragraph(tr(label))),
                )
                .child(chips)
        };
        let (written, own): (Vec<Target>, Vec<Target>) = Target::ALL.into_iter().partition(|t| !t.self_configured());
        let first = line(tk("Mandara writes for"), written, cx);
        let second = line(tk("Keep their own settings"), own, cx);
        div().row().flex_col().gap(px(SPACE_8_PX)).pt(px(SPACE_4_PX)).child(first).child(second)
    }

    fn dropin_preview(
        &mut self,
        cfg: &ShellConfig,
        tab: Target,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Generated once per config change, not per frame.
        // What the shell writes: gaps that follow the bar and the
        // palette's border colours included.
        let effective = cfg.effective_compositor().into_owned();
        let borders = cfg
            .integrations
            .compositor_borders
            .then(|| preview_borders(p));
        let cached = Self::comp_state(cx)
            .preview_text
            .as_ref()
            .filter(|(t, c, b, _)| *t == tab && *c == effective && *b == borders)
            .map(|(.., text)| text.clone());
        let text = cached.unwrap_or_else(|| {
            let text = SharedString::from(preview_text(tab, &effective, borders.clone()));
            Self::comp_state(cx).preview_text = Some((tab, effective, borders, text.clone()));
            text
        });
        let (scroll, bar) = mandara_ui::scrollbar::keyed("dropin-text");
        let text_box = div()
            .id("dropin-text")
            .max_h(px(FILE_MAX_H_PX))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .rounded(px(RADIUS_14_PX))
            .bg(p.surface_dim.hsla())
            .p(px(SPACE_14_PX))
            .font_family(mandara_ui::fonts::fonts(cx).mono.clone())
            .text_size(px(TEXT_11_5_PX))
            .line_height(px(LEADING_16_PX))
            .text_color(p.on_surface_variant.hsla())
            // One text element: GPUI lays out each line itself.
            .child(text);
        let head = super::grouped::header(
            t("Generated file"),
            Some(tf("What Mandara writes for {compositor} from these settings, in {file}", &[("compositor", &target_name(tab)), ("file", &target_file(tab))]).into()),
            Vec::new(),
            p,
        );
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(head)
            .child(mandara_ui::scrollbar::with_scrollbar(text_box, &scroll, &bar, p))
            .into_any_element()
    }

    // ── Window rules ────────────────────────────────────────────────────────

    fn window_rules(
        &mut self,
        cfg: &ShellConfig,
        tab: Target,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(note) = tab.settings_elsewhere() {
            return card(p)
                .child(heading(t("Window rules"), tr(note), p))
                .into_any_element();
        }
        let rules = cfg.compositor.window_rules.clone();
        let mut list = div().row().flex_col().gap(px(SPACE_10_PX));
        if rules.is_empty() {
            list = list.child(
                div()
                    .p(px(SPACE_14_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(mandara_ui::bidi::paragraph(t(
                        "No window rules yet. Add one, or pick a running window to start from it.",
                    ))),
            );
        }
        for (i, rule) in rules.iter().enumerate() {
            list = list.child(self.rule_card(i, rule, tab, p, cx));
        }
        let actions = div()
            .row()
            .flex_wrap()
            .gap(px(SPACE_8_PX))
            .child(
                button(
                    "rule-pick-new",
                    "crosshair",
                    t("Pick running window"),
                    true,
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_picker(None, cx))),
            )
            .child(
                button("rule-add", "plus", t("Add rule"), false, p).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.list_fields.retain(|k, _| !k.starts_with("wr-"));
                        update_config(cx, |c| {
                            c.compositor.window_rules.push(WindowRule {
                                floating: Some(true),
                                ..Default::default()
                            })
                        });
                    },
                )),
            );
        let picker = self.picker(p, cx);
        let presets = self.rule_presets(cfg, p, cx);
        let legend = div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_12_PX))
            .text_size(px(TEXT_11_5_PX))
            .text_color(p.on_surface_variant.hsla())
            .child(t("Supported by:"))
            .children(Target::ALL.map(|target| {
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_5_PX))
                    .child(support_dot(target, true, target == tab, p))
                    .child(target_name(target))
            }));
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(
                card(p)
                    .child(heading(
                        t("Visual window rule builder"),
                        t("Match windows by app id or title (regular expressions) and choose what happens to them. Options a compositor can't do are dimmed for it and left out of its file."),
                        p,
                    ))
                    .child(presets)
                    .child(legend)
                    .child(list)
                    .child(actions)
                    .when_some(picker, |el, picker| el.child(picker)),
            )
            .into_any_element()
    }

    fn rule_card(
        &mut self,
        i: usize,
        rule: &WindowRule,
        tab: Target,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = |this: &mut Self,
                     key: &str,
                     current: &str,
                     placeholder: &'static str,
                     title: bool,
                     cx: &mut Context<Self>| {
            this.list_field(
                format!("wr-{i}-{key}"),
                current,
                placeholder,
                Rc::new(move |c: &mut ShellConfig, v: String| {
                    if let Some(r) = c.compositor.window_rules.get_mut(i) {
                        let v = v.trim().to_string();
                        let slot = if title { &mut r.title } else { &mut r.app_id };
                        *slot = (!v.is_empty()).then_some(v);
                    }
                }),
                cx,
            )
        };
        let app_field = field(
            self,
            "app",
            rule.app_id.as_deref().unwrap_or_default(),
            t("App id, e.g. ^pavucontrol$"),
            false,
            cx,
        );
        let title_field = field(
            self,
            "title",
            rule.title.as_deref().unwrap_or_default(),
            t("Title, e.g. Picture-in-Picture"),
            true,
            cx,
        );
        let problem = [rule.app_id.as_deref(), rule.title.as_deref()]
            .into_iter()
            .flatten()
            .find_map(regex_problem);
        let matches_nothing = rule.app_id.is_none() && rule.title.is_none();
        // A plain `^id$` app id shows that app's icon.
        let literal_id = rule
            .app_id
            .as_deref()
            .and_then(|a| a.strip_prefix('^'))
            .and_then(|a| a.strip_suffix('$'))
            .map(|a| a.replace('\\', ""));
        let icon_el = match literal_id.as_deref() {
            Some(id) if !id.is_empty() => mandara_ui::plugins::workspaces::app_icon(
                id,
                RULE_APP_ICON_PX,
                p.on_surface,
                false,
                p,
            ),
            _ => super::grouped::mark("window", p.on_surface_variant).into_any_element(),
        };
        let fields = div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_10_PX))
            .child(icon_el)
            .child(div().flex_1().min_w(px(DIM_180_PX)).child(app_field))
            .child(div().flex_1().min_w(px(DIM_180_PX)).child(title_field))
            .child(
                div()
                    .id(("rule-pick", i))
                    .size(px(DIM_34_PX))
                    .rounded_full()
                    .row()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(p.primary.with_alpha(ALPHA_12).hsla())
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_22).hsla()))
                    .child(icon("crosshair", ICON_15_PX, p.primary))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_picker(Some(i), cx)
                    })),
            )
            .child(
                div()
                    .id(("rule-del", i))
                    .size(px(DIM_34_PX))
                    .rounded_full()
                    .row()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()))
                    .child(icon("trash", ICON_15_PX, p.on_surface_variant))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.list_fields.retain(|k, _| !k.starts_with("wr-"));
                        update_config(cx, |c| {
                            if i < c.compositor.window_rules.len() {
                                c.compositor.window_rules.remove(i);
                            }
                        });
                    })),
            );
        let mut options = div().row().flex_wrap().gap(px(SPACE_8_PX));
        for (name, support) in RULE_OPTIONS {
            let name: &'static str = name;
            let supported_here = rule_option_supported(tab, name);
            let (label, help) = option_label(name);
            // An option this compositor lacks says so, and is changed on
            // the tab of one that has it.
            let lacking = (!supported_here).then(|| {
                tf(
                    "{compositor} can't do this. The coloured letters are the compositors that can.",
                    &[("compositor", &tab.name())],
                )
            });
            let dots = div()
                .row()
                .gap(px(SPACE_3_PX))
                .children(Target::ALL.map(|target| {
                    support_dot(target, support[target_index(target)], target == tab, p)
                }));
            let mut r = rule.clone();
            let el = if let Some(flag) = rule_flag(&mut r, name).map(|f| *f) {
                // Tri-state: unset → on → off → unset.
                let (state, color) = match flag {
                    None => (t("Unset"), p.on_surface_variant),
                    Some(true) => (t("On"), p.success_emerald),
                    Some(false) => (t("Off"), p.urgent_coral),
                };
                div()
                    .id(SharedString::from(format!("rule-{i}-{name}")))
                    .h(px(DIM_50_PX))
                    .min_w(px(DIM_138_PX))
                    .px(px(SPACE_12_PX))
                    .rounded(px(RADIUS_12_PX))
                    .row()
                    .flex_col()
                    .justify_center()
                    .gap(px(SPACE_4_PX))
                    .bg(if flag.is_some() {
                        color.with_alpha(ALPHA_12).hsla()
                    } else {
                        p.surface_container_high.hsla()
                    })
                    .border_1()
                    .border_color(if flag.is_some() {
                        color.with_alpha(ALPHA_45).hsla()
                    } else {
                        gpui::transparent_black()
                    })
                    .when(!supported_here, |el| el.opacity(ALPHA_45))
                    .child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(SPACE_8_PX))
                            .child(
                                div()
                                    .text_size(px(TEXT_12_5_PX))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(mandara_ui::bidi::paragraph(tr(label))),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_11_PX))
                                    .text_color(color.hsla())
                                    .child(state),
                            ),
                    )
                    .child(dots)
                    .tooltip(tip(lacking.unwrap_or_else(|| tr(help)), p))
                    .when(supported_here, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, |c| {
                                    if let Some(slot) = c
                                        .compositor
                                        .window_rules
                                        .get_mut(i)
                                        .and_then(|r| rule_flag(r, name))
                                    {
                                        *slot = match *slot {
                                            None => Some(true),
                                            Some(true) => Some(false),
                                            Some(false) => None,
                                        };
                                    }
                                });
                            }))
                    })
                    .into_any_element()
            } else {
                let value = rule_opacity(&mut r, name).and_then(|v| *v);
                let slider = opt_slider(
                    SharedString::from(format!("rule-{i}-{name}")),
                    value,
                    (0.3, 1.0, 0.01),
                    0.9,
                    percent,
                    tk("Unset"),
                    Rc::new(move |c: &mut ShellConfig, v| {
                        if let Some(slot) = c
                            .compositor
                            .window_rules
                            .get_mut(i)
                            .and_then(|r| rule_opacity(r, name))
                        {
                            *slot = v;
                        }
                    }),
                    p,
                );
                div()
                    .px(px(SPACE_12_PX))
                    .py(px(SPACE_6_PX))
                    .rounded(px(RADIUS_12_PX))
                    .bg(p.surface_container_high.hsla())
                    .row()
                    .flex_col()
                    .gap(px(SPACE_4_PX))
                    .when(!supported_here, |el| el.opacity(ALPHA_45))
                    .child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(SPACE_8_PX))
                            .child(
                                div()
                                    .text_size(px(TEXT_12_5_PX))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(mandara_ui::bidi::paragraph(tr(label))),
                            )
                            .child(dots),
                    )
                    .child(slider)
                    .when_some(lacking, |el, why| {
                        el.relative().child(
                            div()
                                .id(SharedString::from(format!("rule-{i}-{name}-lacking")))
                                .absolute()
                                .inset_0()
                                .occlude()
                                .tooltip(tip(why, p)),
                        )
                    })
                    .into_any_element()
            };
            options = options.child(el);
        }
        div()
            .p(px(SPACE_12_PX))
            .rounded(px(RADIUS_16_PX))
            .bg(p.surface_container_low.hsla())
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(fields)
            .when(matches_nothing, |el| {
                el.child(badge(
                    t("Matches nothing yet — set an app id or a title"),
                    p.warning_amber,
                ))
            })
            .when_some(problem, |el, why| {
                el.child(badge(
                    tf("This pattern {problem}", &[("problem", &tr(why))]),
                    p.urgent_coral,
                ))
            })
            .child(options)
            .into_any_element()
    }

    fn picker(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (rule, list) = Self::comp_state(cx).picker.clone()?;
        let close = div()
            .id("picker-close")
            .size(px(DIM_30_PX))
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
            .child(icon("close", ICON_13_PX, p.on_surface_variant))
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                Self::comp_state(cx).picker = None;
                cx.notify();
            }));
        let body = match list {
            None => div()
                .p(px(SPACE_12_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(t("Asking the compositor for its windows…"))
                .into_any_element(),
            Some(Err(e)) => div()
                .p(px(SPACE_12_PX))
                .text_color(p.urgent_coral.hsla())
                .child(tf("Couldn't list windows: {error}", &[("error", &e)]))
                .into_any_element(),
            Some(Ok(clients)) => {
                let (scroll, bar) = mandara_ui::scrollbar::keyed("picker-list");
                let mut col = div()
                    .id("picker-list")
                    .max_h(px(DIM_360_PX))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .row()
                    .flex_col()
                    .gap(px(SPACE_4_PX));
                for (n, c) in clients.iter().enumerate() {
                    let name = mandara_ui::apps::name_for_app_id(&c.app_id)
                        .unwrap_or_else(|| c.app_id.clone());
                    let (app_id, title) = (c.app_id.clone(), c.title.clone());
                    let (a2, t2) = (app_id.clone(), title.clone());
                    col = col.child(
                        div()
                            .id(("picker-row", n))
                            .px(px(SPACE_10_PX))
                            .py(px(SPACE_8_PX))
                            .rounded(px(RADIUS_12_PX))
                            .row()
                            .items_center()
                            .gap(px(SPACE_12_PX))
                            .cursor_pointer()
                            .hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
                            .child(mandara_ui::plugins::workspaces::app_icon(
                                &c.app_id,
                                PICKER_APP_ICON_PX,
                                p.on_surface,
                                false,
                                p,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .row()
                                    .flex_col()
                                    .child(
                                        div()
                                            .row()
                                            .items_center()
                                            .gap(px(SPACE_8_PX))
                                            .child(
                                                div().font_weight(FontWeight::MEDIUM).child(name),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(TEXT_11_PX))
                                                    .text_color(p.on_surface_variant.hsla())
                                                    .child(c.app_id.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_12_PX))
                                            .text_color(p.on_surface_variant.hsla())
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(c.title.clone()),
                                    ),
                            )
                            .when(c.floating, |el| el.child(badge(t("Floating"), p.tertiary)))
                            .child(
                                chip(
                                    SharedString::from(format!("picker-title-{n}")),
                                    t("App + title"),
                                    false,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.apply_pick(rule, &a2, Some(&t2), cx);
                                    },
                                )),
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.apply_pick(rule, &app_id, None, cx)
                            })),
                    );
                }
                mandara_ui::scrollbar::with_scrollbar(col, &scroll, &bar, p).into_any_element()
            }
        };
        Some(
            div()
                .mt(px(SPACE_4_PX))
                .p(px(SPACE_14_PX))
                .rounded(px(RADIUS_18_PX))
                .bg(p.surface_container_high.hsla())
                .border_1()
                .border_color(p.primary.with_alpha(ALPHA_35).hsla())
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .child(icon("crosshair", ICON_16_PX, p.primary))
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(if rule.is_some() { t("Pick a window for this rule") } else { t("Pick a window to make a rule for") }))
                        .child(close),
                )
                .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Click a window to match its app; “App + title” matches that exact title too."))))
                .child(body)
                .into_any_element(),
        )
    }

    fn apply_pick(
        &mut self,
        rule: Option<usize>,
        app_id: &str,
        title: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        // Another app chose these: no control characters into the config.
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
        let app = exact_regex(&clean(app_id));
        let title = title
            .map(clean)
            .filter(|t| !t.is_empty())
            .map(|t| exact_regex(&t));
        self.list_fields.retain(|k, _| !k.starts_with("wr-"));
        update_config(cx, move |c| {
            match rule.and_then(|i| c.compositor.window_rules.get_mut(i)) {
                Some(r) => {
                    r.app_id = Some(app);
                    if title.is_some() {
                        r.title = title;
                    }
                }
                None => c.compositor.window_rules.push(WindowRule {
                    app_id: Some(app),
                    title,
                    floating: Some(true),
                    ..Default::default()
                }),
            }
        });
        Self::comp_state(cx).picker = None;
        cx.notify();
    }

    // ── Tag & Layout Studio (MangoWM) ───────────────────────────────────────

    fn tag_studio(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = Self::comp_state(cx).tag.clamp(1, TAGS);
        let rule_for =
            |c: &CompositorConfig, id: u32| c.tag_rules.iter().find(|r| r.id == id).cloned();
        // The board (3 × 3) beside its editor when both fit, else stacked.
        let avail = self.page.column_w - 2.0 * SECTION_CARD_PAD_PX;
        let board_min =
            TAG_GRID_COLS as f32 * TAG_GRID.min_w + (TAG_GRID_COLS - 1) as f32 * TAG_GRID.gap;
        let side_by_side = avail >= board_min + TAG_PANE_GAP_PX + TAG_EDITOR_MIN_W_PX;
        let board_avail = if side_by_side {
            avail - TAG_PANE_GAP_PX - TAG_EDITOR_MIN_W_PX
        } else {
            avail
        };
        let board = super::grid::fit(board_avail, TAG_GRID).at_most(TAG_GRID_COLS);
        let editor_w = if side_by_side {
            avail - TAG_PANE_GAP_PX - board.width
        } else {
            avail
        };
        let glyph_w = (board.card_w - 2.0 * (SPACE_10_PX + BORDER_1_PX)).max(0.0);
        let mut tiles: Vec<AnyElement> = Vec::with_capacity(TAGS as usize);
        for id in 1..=TAGS {
            let rule = rule_for(&cfg.compositor, id);
            let active = id == selected;
            let layout = rule.as_ref().and_then(|r| r.layout.clone());
            let label = layout
                .as_deref()
                .map(layout_label)
                .map(tr)
                .unwrap_or_else(|| t("Default").to_string());
            let mut facts: Vec<String> = Vec::new();
            if let Some(r) = &rule {
                if let Some(m) = r.master_factor {
                    facts.push(format!("{:.0}%", m * 100.0));
                }
                if let Some(s) = r.scroller_default_proportion {
                    facts.push(format!("↔{:.0}%", s * 100.0));
                }
                if let Some(m) = &r.monitor {
                    facts.push(m.clone());
                }
            }
            tiles.push(
                div()
                    .id(("tag-tile", id as usize))
                    .flex_1()
                    .p(px(SPACE_10_PX))
                    .rounded(px(RADIUS_16_PX))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_8_PX))
                    .cursor_pointer()
                    .bg(if active {
                        p.primary_container.hsla()
                    } else {
                        p.surface_container_high.hsla()
                    })
                    .border_1()
                    .border_color(if active {
                        p.primary.with_alpha(ALPHA_60).hsla()
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                    .child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(SPACE_8_PX))
                            .child(
                                div()
                                    .text_size(px(TEXT_18_PX))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_features(mandara_ui::fonts::tabular_nums())
                                    .text_color(if active {
                                        p.primary.hsla()
                                    } else {
                                        p.on_surface.hsla()
                                    })
                                    .child(id.to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(TEXT_11_5_PX))
                                    .text_color(p.on_surface_variant.hsla())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(label),
                            ),
                    )
                    .child(layout_glyph(
                        layout.as_deref(),
                        glyph_w,
                        (glyph_w * TAG_GLYPH_ASPECT).floor(),
                        p.primary,
                        p,
                    ))
                    .child(
                        div()
                            .h(px(DIM_14_PX))
                            .truncate()
                            .text_size(px(TEXT_10_5_PX))
                            .text_color(p.on_surface_variant.hsla())
                            .child(facts.join(" · ")),
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        Self::comp_state(cx).tag = id;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let grid = div()
            .flex_none()
            .w(px(board.width))
            .max_w_full()
            .child(board.render(tiles));
        let editor = self.tag_editor(
            selected,
            rule_for(&cfg.compositor, selected),
            editor_w,
            p,
            cx,
        );
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(
                div()
                    .p(px(SPACE_12_PX))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_12_PX))
                    .child(heading(t("Per-tag layouts"), t("Pick a tag, then its layout, master share and scroller width. Tags without a rule keep MangoWM's default."), p))
                    .child(
                        div()
                            .row()
                            .when(!side_by_side, |el| el.flex_col())
                            .items_start()
                            .gap(px(TAG_PANE_GAP_PX))
                            .child(grid)
                            .child(div().flex_1().min_w(px(0.0)).when(!side_by_side, |el| el.w_full()).child(editor)),
                    ),
            )
            .into_any_element()
    }

    fn tag_editor(
        &mut self,
        id: u32,
        rule: Option<TagRule>,
        width: f32,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edit = move |f: Box<dyn Fn(&mut TagRule)>| {
            let f: Rc<dyn Fn(&mut TagRule)> = f.into();
            move |c: &mut ShellConfig| {
                let rules = &mut c.compositor.tag_rules;
                let i = match rules.iter().position(|r| r.id == id) {
                    Some(i) => i,
                    None => {
                        rules.push(TagRule {
                            id,
                            ..Default::default()
                        });
                        rules.sort_by_key(|r| r.id);
                        rules.iter().position(|r| r.id == id).unwrap_or(0)
                    }
                };
                f(&mut rules[i]);
                // A rule with nothing set is no rule.
                if rules[i]
                    == (TagRule {
                        id,
                        ..Default::default()
                    })
                {
                    rules.remove(i);
                }
            }
        };
        let current = rule.clone().unwrap_or(TagRule {
            id,
            ..Default::default()
        });
        // The twelve layouts as an even grid; "MangoWM's default" (no rule)
        // is a chip in the heading, so no row ends with a lone sketch.
        let default_chip = {
            let apply = edit(Box::new(|r: &mut TagRule| r.layout = None));
            chip(
                SharedString::from(format!("tag-{id}-layout-default")),
                t("Default"),
                current.layout.is_none(),
                p,
            )
            .on_click(move |_, _, cx| update_config(cx, &apply))
        };
        let chips: Vec<_> = MANGO_LAYOUTS
            .iter()
            .map(|(n, l)| (Some(*n), *l))
            .enumerate()
            .map(|(n, (layout, label))| {
                let n = n + 1;
                let active = current.layout.as_deref() == layout;
                let apply = edit(Box::new(move |r: &mut TagRule| {
                    r.layout = layout.map(str::to_string)
                }));
                div()
                    .id(("tag-layout", n))
                    .p(px(SPACE_6_PX))
                    .rounded(px(RADIUS_12_PX))
                    .row()
                    .flex_col()
                    .items_center()
                    .gap(px(SPACE_4_PX))
                    .flex_1()
                    .cursor_pointer()
                    .bg(if active {
                        p.primary.with_alpha(ALPHA_16).hsla()
                    } else {
                        p.surface_container_high.hsla()
                    })
                    .border_1()
                    .border_color(if active {
                        p.primary.hsla()
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                    .child(layout_glyph(
                        layout,
                        LAYOUT_CHIP_GLYPH_W_PX,
                        LAYOUT_CHIP_GLYPH_H_PX,
                        if active {
                            p.primary
                        } else {
                            p.on_surface_variant.with_alpha(ALPHA_70)
                        },
                        p,
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_10_5_PX))
                            .text_color(if active {
                                p.primary.hsla()
                            } else {
                                p.on_surface_variant.hsla()
                            })
                            .text_center()
                            .child(mandara_ui::bidi::paragraph(tr(label))),
                    )
                    .on_click(move |_, _, cx| update_config(cx, &apply))
            })
            .collect();
        let layouts = super::grid::fit(width, LAYOUT_CHIP_GRID)
            .balanced(chips.len())
            .render(chips);
        let row = |label: String, control: AnyElement| {
            div()
                .row()
                .items_center()
                .justify_between()
                .gap(px(SPACE_12_PX))
                .min_h(px(DIM_36_PX))
                .child(div().text_size(px(TEXT_12_5_PX)).child(label))
                .child(control)
        };
        let mfact = {
            opt_slider(
                SharedString::from(format!("tag-{id}-mfact")),
                current.master_factor,
                (0.1, 0.9, 0.05),
                0.55,
                percent,
                tk("Default"),
                Rc::new(move |c: &mut ShellConfig, v| {
                    edit(Box::new(move |r: &mut TagRule| r.master_factor = v))(c)
                }),
                p,
            )
        };
        let proportion = opt_slider(
            SharedString::from(format!("tag-{id}-prop")),
            current.scroller_default_proportion,
            (0.2, 1.0, 0.05),
            0.8,
            percent,
            tk("Default"),
            Rc::new(move |c: &mut ShellConfig, v| {
                edit(Box::new(move |r: &mut TagRule| {
                    r.scroller_default_proportion = v
                }))(c)
            }),
            p,
        );
        let count = current.master_count;
        let step = |label: &'static str, delta: i32| {
            let apply = edit(Box::new(move |r: &mut TagRule| {
                let next = r.master_count.unwrap_or(1) as i32 + delta;
                r.master_count = if next < 1 || (delta < 0 && r.master_count.is_none()) {
                    None
                } else {
                    Some(next as u32)
                };
            }));
            div()
                .id(SharedString::from(format!("tag-{id}-count{label}")))
                .size(px(DIM_28_PX))
                .rounded_full()
                .row()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(p.surface_container_high.hsla())
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_14).hsla()))
                .child(label)
                .on_click(move |_, _, cx| update_config(cx, &apply))
        };
        let counter = div()
            .row()
            .items_center()
            .gap(px(SPACE_6_PX))
            .child(step("−", -1))
            .child(
                div()
                    .w(px(DIM_56_PX))
                    .text_center()
                    .font_features(mandara_ui::fonts::tabular_nums())
                    .child(
                        count
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| t("Default").to_string()),
                    ),
            )
            .child(step("+", 1));
        // Monitor: any, or one of the outputs.
        let monitors: Vec<String> = match &Self::comp_state(cx).monitors {
            Some(Ok(m)) => m.iter().map(|m| m.name.clone()).collect(),
            _ => Vec::new(),
        };
        let mut names: Vec<Option<String>> = vec![None];
        names.extend(monitors.into_iter().map(Some));
        if let Some(m) = &current.monitor
            && !names.contains(&Some(m.clone()))
        {
            names.push(Some(m.clone()));
        }
        let monitor = div().row().flex_wrap().gap(px(SPACE_6_PX)).children(
            names.into_iter().enumerate().map(|(n, name)| {
                let active = current.monitor == name;
                let label = name
                    .clone()
                    .unwrap_or_else(|| t("Every monitor").to_string());
                let apply = edit(Box::new(move |r: &mut TagRule| r.monitor = name.clone()));
                chip(
                    SharedString::from(format!("tag-{id}-mon-{n}")),
                    label,
                    active,
                    p,
                )
                .on_click(move |_, _, cx| update_config(cx, &apply))
            }),
        );
        let clear = rule.is_some().then(|| {
            button(
                SharedString::from(format!("tag-{id}-clear")),
                "trash",
                t("Clear rule"),
                false,
                p,
            )
            .on_click(move |_, _, cx| {
                update_config(cx, |c| c.compositor.tag_rules.retain(|r| r.id != id));
            })
        });
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(
                div()
                    .row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_15_PX))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf("Tag {id}", &[("id", &id)])),
                    )
                    .when_some(clear, |el, c| el.child(c)),
            )
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_8_PX))
                    .child(
                        div()
                            .text_size(px(TEXT_12_5_PX))
                            .text_color(p.on_surface_variant.hsla())
                            .child(t("Layout")),
                    )
                    .child(default_chip),
            )
            .child(layouts)
            .child(row(t("Master share").into(), mfact))
            .child(row(
                t("Windows in master").into(),
                counter.into_any_element(),
            ))
            .child(row(t("Scroller column width").into(), proportion))
            .child(
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .child(div().text_size(px(TEXT_12_5_PX)).child(t("Monitor")))
                    .child(monitor),
            )
            .into_any_element()
    }

    // ── Niri: columns & outputs ─────────────────────────────────────────────

    fn niri_studio(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presets = cfg.compositor.niri.preset_column_widths.clone();
        const SUGGESTED: &[f32] = &[0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0, 0.75, 1.0];
        let mut chips = div().row().flex_wrap().items_center().gap(px(SPACE_6_PX));
        for (n, w) in presets.iter().enumerate() {
            chips = chips.child(
                chip(
                    SharedString::from(format!("niri-preset-{n}")),
                    percent(*w),
                    true,
                    p,
                )
                .child(icon("close", ICON_10_PX, p.on_primary))
                .on_click(move |_, _, cx| {
                    update_config(cx, |c| {
                        if n < c.compositor.niri.preset_column_widths.len() {
                            c.compositor.niri.preset_column_widths.remove(n);
                        }
                    });
                }),
            );
        }
        for (n, w) in SUGGESTED
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, w)| !presets.iter().any(|p| (p - w).abs() < SAME_WIDTH_EPSILON))
        {
            chips = chips.child(
                chip(
                    SharedString::from(format!("niri-suggest-{n}")),
                    format!("+ {}", percent(w)),
                    false,
                    p,
                )
                .on_click(move |_, _, cx| {
                    update_config(cx, |c| {
                        let list = &mut c.compositor.niri.preset_column_widths;
                        list.push(w);
                        list.sort_by(|a, b| a.total_cmp(b));
                    });
                }),
            );
        }
        // Column preview: each preset width as a bar on a screen strip.
        let strip = div()
            .row()
            .flex_col()
            .gap(px(SPACE_4_PX))
            .children(presets.iter().map(|w| {
                div()
                    .h(px(DIM_10_PX))
                    .w_full()
                    .rounded_full()
                    .bg(p.surface_dim.hsla())
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(w.clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(p.primary.with_alpha(ALPHA_60).hsla()),
                    )
            }));

        // Outputs.
        let outputs = cfg.compositor.niri.outputs.clone();
        let known: Vec<MonitorInfo> = match &Self::comp_state(cx).monitors {
            Some(Ok(m)) => m.clone(),
            _ => Vec::new(),
        };
        let mut out_list = div().row().flex_col().gap(px(SPACE_8_PX));
        for (n, o) in outputs.iter().enumerate() {
            let pos_field =
                |this: &mut Self, axis: char, current: Option<i32>, cx: &mut Context<Self>| {
                    this.list_field(
                        format!("niri-out-{n}-{axis}"),
                        &current.map(|v| v.to_string()).unwrap_or_default(),
                        if axis == 'x' { "x" } else { "y" },
                        Rc::new(move |c: &mut ShellConfig, v: String| {
                            if let Some(o) = c.compositor.niri.outputs.get_mut(n) {
                                let v = v.trim().parse::<i32>().ok();
                                if axis == 'x' {
                                    o.x = v;
                                } else {
                                    o.y = v;
                                }
                            }
                        }),
                        cx,
                    )
                };
            let (x, y) = (pos_field(self, 'x', o.x, cx), pos_field(self, 'y', o.y, cx));
            let scale = opt_slider(
                SharedString::from(format!("niri-out-{n}-scale")),
                o.scale,
                (0.5, 3.0, 0.05),
                known
                    .iter()
                    .find(|m| m.name == o.name)
                    .map(|m| m.scale)
                    .filter(|s| *s > 0.0)
                    .unwrap_or(1.0),
                |v| format!("{v:.2}×"),
                tk("Your config"),
                Rc::new(move |c: &mut ShellConfig, v| {
                    if let Some(o) = c.compositor.niri.outputs.get_mut(n) {
                        o.scale = v;
                    }
                }),
                p,
            );
            out_list = out_list.child(
                div()
                    .p(px(SPACE_10_PX))
                    .rounded(px(RADIUS_14_PX))
                    .bg(p.surface_container_low.hsla())
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(icon("monitor", ICON_16_PX, p.primary))
                    .child(
                        div()
                            .w(px(DIM_110_PX))
                            .font_weight(FontWeight::MEDIUM)
                            .child(o.name.clone()),
                    )
                    .child(scale)
                    .child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(SPACE_6_PX))
                            .child(t("Position"))
                            .child(div().w(px(DIM_70_PX)).child(x))
                            .child(div().w(px(DIM_70_PX)).child(y)),
                    )
                    .child(
                        div()
                            .id(("niri-out-del", n))
                            .size(px(DIM_30_PX))
                            .rounded_full()
                            .row()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()))
                            .child(icon("trash", ICON_14_PX, p.on_surface_variant))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.list_fields.retain(|k, _| !k.starts_with("niri-out-"));
                                update_config(cx, |c| {
                                    if n < c.compositor.niri.outputs.len() {
                                        c.compositor.niri.outputs.remove(n);
                                    }
                                });
                            })),
                    ),
            );
        }
        let addable: Vec<MonitorInfo> = known
            .into_iter()
            .filter(|m| !outputs.iter().any(|o| o.name == m.name))
            .collect();
        let add = div().row().flex_wrap().gap(px(SPACE_6_PX)).children(
            addable.into_iter().enumerate().map(|(n, m)| {
                let name = m.name.clone();
                chip(
                    SharedString::from(format!("niri-out-add-{n}")),
                    format!("+ {}", m.name),
                    false,
                    p,
                )
                .on_click(move |_, _, cx| {
                    let o = OutputRule {
                        name: name.clone(),
                        scale: (m.scale > 0.0).then_some(m.scale),
                        x: Some(m.x),
                        y: Some(m.y),
                    };
                    update_config(cx, move |c| c.compositor.niri.outputs.push(o));
                })
            }),
        );
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(group_title(t("Columns & outputs"), p))
            .child(
                card(p)
                    .child(heading(t("Preset column widths"), t("The widths Mod+R cycles through (switch-preset-column-width)"), p))
                    .child(chips)
                    .when(!presets.is_empty(), |el| el.child(strip))
                    .child(heading(t("Outputs"), t("Scale and position per monitor. Only what you add here is written; other outputs keep your config."), p))
                    .child(out_list)
                    .child(add),
            )
            .into_any_element()
    }
}

/// `~/.config/mandara/generated/<file>` with `~` for display.
/// The border colours the shell pushes for palette `p` (the same roles as
/// `mandara_ui::plugins::compositor::border_colors`).
pub(super) fn preview_borders(p: &MandaraPalette) -> BorderColors {
    BorderColors {
        active: p.primary.to_hex(),
        active_end: p.accent_gradient_end.to_hex(),
        inactive: p.surface_container_high.to_hex(),
        urgent: p.urgent_coral.to_hex(),
    }
}

/// The drop-in the shell would write for `tab` (Studio's preview).
pub(super) fn preview_text(
    tab: Target,
    config: &CompositorConfig,
    borders: Option<BorderColors>,
) -> String {
    let managed = ManagedConfig {
        config,
        borders,
        existing_chords: Default::default(),
        mandara_bin: "mandara".into(),
        version: None,
        user_autostarts: false,
    };
    emit(tab, &managed).text
}

/// The page while the Compositor plugin is off or removed.
pub(super) const GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        tk("Writes window rules, layouts, looks, input settings and your theme's border colors to Mandara's own drop-in, and reloads your compositor"),
        tk("Checks your compositor config with the compositor's own checker and offers fixes, each backed up"),
        tk("Adds the one include line to your config when you ask, with a backup"),
    ],
    wont: &[tk("Edit your own compositor files without asking; switched off, it stops syncing its drop-in")],
};

/// What Mandara does with the edited compositor's drop-in right now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DropInState {
    /// The compositor keeps its own settings: nothing to write.
    Elsewhere,
    /// "Manage compositor drop-in" is off.
    Off,
    /// Another compositor (or none) runs: saved for later.
    Pending,
    /// The include check hasn't answered yet.
    Checking,
    /// Written, but the user's config doesn't include it (River: init
    /// doesn't start Mandara).
    Missing,
    /// Written, included and reloaded on every change.
    Live,
}

impl DropInState {
    fn of(tab: Target, live: Option<Target>, manage: bool, included: Option<bool>) -> Self {
        if tab.self_configured() {
            Self::Elsewhere
        } else if !manage {
            Self::Off
        } else if live != Some(tab) {
            Self::Pending
        } else {
            match included {
                None => Self::Checking,
                Some(true) => Self::Live,
                Some(false) => Self::Missing,
            }
        }
    }
}

/// The overview's sentence on what happens to the edited compositor's
/// settings.
fn status_line(tab: Target, live: Option<Target>, manage: bool, included: Option<bool>) -> String {
    let file = target_file(tab);
    let compositor = target_name(tab);
    let river = tab == Target::River;
    match DropInState::of(tab, live, manage, included) {
        DropInState::Elsewhere => tab.settings_elsewhere().map(|note| tr(note).to_string()).unwrap_or_default(),
        DropInState::Off => tf(
            "“Manage compositor drop-in” is off, so Mandara writes nothing for {compositor}; your own config is in charge.",
            &[("compositor", &compositor)],
        ),
        DropInState::Pending if live.is_none() => tf(
            "Changes are saved; {file} is written the next time Mandara runs under {compositor}.",
            &[("file", &file), ("compositor", &compositor)],
        ),
        DropInState::Pending => tf(
            "Saved now; {file} is generated the next time Mandara runs under {compositor}.",
            &[("file", &file), ("compositor", &compositor)],
        ),
        DropInState::Checking => tf("Checking whether your config includes {file}…", &[("file", &file)]),
        DropInState::Live if river => t("Mandara sends River its settings on every change, and your init starts Mandara.").to_string(),
        DropInState::Live => tf(
            "Writing {file} and reloading {compositor} on every change.",
            &[("file", &file), ("compositor", &compositor)],
        ),
        DropInState::Missing if river => tf(
            "Mandara sends River its settings, but your init doesn't start Mandara yet. Add this line to it: {line}",
            &[("line", &tab.include_line())],
        ),
        DropInState::Missing => tf(
            "{file} is written, but your config doesn't include it yet. Add the include line here, or in Maintenance → Compositor.",
            &[("file", &file)],
        ),
    }
}

/// Where a compositor that keeps its own settings keeps them, and what
/// Mandara does with it.
fn elsewhere_note(tab: Target) -> String {
    match tab {
        Target::KWin => t("Manage KWin in Plasma System Settings. Its window shortcuts are also editable in Keyboard shortcuts → Compositor.").into(),
        Target::Aqueous => t("Aqueous reloads its settings from ~/.config/aqueous. Mandara follows its workspaces, windows and outputs over its socket. Edit native bindings in Keyboard shortcuts → Compositor, with backups and Undo.").into(),
        Target::Labwc => t("labwc keeps its settings in ~/.config/labwc. Mandara follows its workspaces, windows and outputs over Wayland protocols. Edit native bindings in Keyboard shortcuts → Compositor. To start Mandara with labwc, add “mandara &” to ~/.config/labwc/autostart.").into(),
        Target::Drift => t("DriftWM keeps its settings in ~/.config/driftwm/config.toml. Mandara follows its bookmarks, windows and outputs over its socket. It changes nothing there but DriftWM's colours, and only after you turn on DriftWM in App themes.").into(),
        Target::Jay => t("Jay keeps its settings in ~/.config/jay/config.toml. Mandara follows its workspaces and windows over Wayland protocols. It changes nothing there but Jay's colours, and only after you turn on Jay in App themes. Run “mandara setup --compositor jay” for the lines that start Mandara and let it see them.").into(),
        Target::Pinnacle => t("Pinnacle's settings are your own Rust or Lua program in ~/.config/pinnacle. Mandara shows and switches its tags over its socket, lists its shortcuts, and writes nothing there. Run “mandara setup --compositor pinnacle” for the line that starts Mandara.").into(),
        Target::Zoolander => t("Zoolander's settings are your own Lua program in ~/.config/zoolander. Mandara shows and switches its workspaces and layouts over its control socket, lists its shortcuts, and writes nothing there. Run “mandara setup --compositor zoolander” for the line that starts Mandara.").into(),
        Target::Dwl => t("dwl has no config file: its settings and shortcuts are in the config.h it is built from. Start it with “dwl -s mandara”, and Mandara shows its tags, layout and focused window. To switch tags and layouts from Mandara, build dwl with its ipc patch.").into(),
        Target::Cosmic => t("Manage the desktop in COSMIC Settings, or edit its native bindings in Keyboard shortcuts → Compositor. Default bindings become personal overrides; packaged defaults stay intact. To start Mandara with COSMIC, add it in COSMIC Settings → Applications → Startup applications.").into(),
        _ => tab.settings_elsewhere().map(|note| tr(note).to_string()).unwrap_or_default(),
    }
}

/// How a compositor without settings of its own on this page reads
/// Mandara's drop-in.
fn drop_in_note(tab: Target) -> String {
    match tab {
        Target::Umbriel => t("Umbriel reads your config.toml after Mandara's file, so a value you set there wins. Each workspace keeps its own layout; the bar's layout pill switches it.").into(),
        Target::Sway => t("Sway reads Mandara's file where your config includes it. Mandara adds that line at the end, so its colours and gaps apply over the settings above it, but not over any you add below it. Mandara sets no rounded corners, opacity, blur, shadows or animations on Sway; the bar's layout pill cycles through the focused container's layouts.").into(),
        Target::Scroll => t("scroll reads Mandara's file where your config includes it. Mandara adds that line at the end, so its colours, gaps and window looks apply over the settings above it, but not over any you add below it. The bar's layout pill switches between placing new windows side by side and one above another, and Mandara's Overview action shows all of scroll's workspaces.").into(),
        Target::River => tf("River's config is your init program, which Mandara never edits: Mandara sends River its colours, rules, input settings and keys when the shell starts and on every change. To start Mandara with River, add this line to your init: {line}", &[("line", &tab.include_line())]),
        _ => String::new(),
    }
}

fn target_file(t: Target) -> String {
    let path = t.generated_file().display().to_string();
    match dirs::home_dir() {
        Some(home) => path.replacen(&home.display().to_string(), "~", 1),
        None => path,
    }
}

/// A tiny initial (M / N / H): tinted when the compositor supports an
/// option, faint when it doesn't; the selected tab's is filled.
fn support_dot(target: Target, supported: bool, current: bool, p: &MandaraPalette) -> Div {
    let letter = &target_name(target)[..1];
    let base = div()
        .w(px(DIM_15_PX))
        .h(px(DIM_15_PX))
        .rounded(px(RADIUS_5_PX))
        .row()
        .flex_none()
        .items_center()
        .justify_center()
        .text_size(px(TEXT_9_5_PX))
        .font_weight(FontWeight::BOLD);
    match (supported, current) {
        (true, true) => base
            .bg(p.primary.hsla())
            .text_color(p.on_primary.hsla())
            .child(letter.to_string()),
        (true, false) => base
            .bg(p.primary.with_alpha(ALPHA_16).hsla())
            .text_color(p.primary.hsla())
            .child(letter.to_string()),
        (false, _) => base
            .border_1()
            .border_color(p.outline.with_alpha(ALPHA_30).hsla())
            .text_color(p.outline.with_alpha(ALPHA_50).hsla())
            .child(letter.to_string()),
    }
}

/// The label of a MangoWM layout name.
fn layout_label(layout: &str) -> &'static str {
    MANGO_LAYOUTS
        .iter()
        .find(|(n, _)| *n == layout)
        .map(|(_, l)| *l)
        .unwrap_or(tk("Custom"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compositor_shows_the_tabs_it_can_use() {
        let slugs = |target| section_tabs::of(Section::Compositor).iter().map(|t| t.slug).filter(|s| has_tab(target, s)).collect::<Vec<_>>();
        assert_eq!(slugs(Target::Mango), [OVERVIEW, LOOK, RULES, LAYOUTS, FILE]);
        assert_eq!(slugs(Target::Sway), [OVERVIEW, LOOK, RULES, FILE]);
        for target in Target::ALL {
            assert_eq!(target.self_configured(), slugs(target) == [OVERVIEW], "{target:?}");
        }
    }

    #[test]
    fn leaving_the_page_keeps_only_the_tab_and_tag() {
        let client = |app: &str, title: &str| ClientInfo { app_id: app.into(), title: title.into(), ..Default::default() };
        let mut st = CompositorStudio {
            tab: Some(Target::Niri),
            tag: 4,
            picker: Some((None, Some(Ok(picker_order(vec![client("foot", "a")]))))),
            monitors: Some(Ok(vec![MonitorInfo::default(); 3])),
            monitors_at: Some(Instant::now()),
            preview_text: Some((Target::Niri, CompositorConfig::default(), None, "drop-in".into())),
            included: Some((Instant::now(), [true; Target::ALL.len()])),
            included_loading: true,
            action_note: Some((true, "done".into())),
            action_busy: true,
            ..Default::default()
        };
        assert!(st.holds());
        let (visit, generation) = (st.visit, st.included_gen);
        st.release();
        assert!(!st.holds(), "the window list, outputs, preview text and notes are gone");
        assert_eq!((st.tab, st.tag), (Some(Target::Niri), 4));
        assert_ne!(st.visit, visit, "answers started before leaving are stale");
        assert_ne!(st.included_gen, generation, "an include check in flight is stale");
    }

    #[test]
    fn the_window_picker_list_is_sorted_once_with_studio_last() {
        let client = |app: &str, title: &str| ClientInfo { app_id: app.into(), title: title.into(), ..Default::default() };
        let list = picker_order(vec![client(mandara_core::STUDIO_APP_ID, "Studio"), client("Zed", "b"), client("foot", "z"), client("foot", "a")]);
        let order: Vec<(&str, &str)> = list.iter().map(|c| (c.app_id.as_str(), c.title.as_str())).collect();
        assert_eq!(order, [("foot", "a"), ("foot", "z"), ("Zed", "b"), (mandara_core::STUDIO_APP_ID, "Studio")]);
        // Drawing the picker shares the list instead of copying it.
        let shared = list.clone();
        assert!(Rc::ptr_eq(&shared, &list));
    }

    #[test]
    fn exact_regex_escapes_metacharacters() {
        assert_eq!(
            exact_regex("org.gnome.Nautilus"),
            "^org\\.gnome\\.Nautilus$"
        );
        assert_eq!(exact_regex("a+b (1)"), "^a\\+b \\(1\\)$");
        assert!(regex_problem(&exact_regex("weird[name](x)\\")).is_none());
    }

    #[test]
    fn regex_problems() {
        assert!(regex_problem("^firefox$").is_none());
        assert!(regex_problem("(a|b").is_some());
        assert!(regex_problem("a)").is_some());
        assert!(regex_problem("trail\\").is_some());
        assert!(regex_problem("[abc]\\]").is_none());
    }

    /// Brackets and parentheses inside a set are plain characters; the old
    /// bracket counter called these broken.
    #[test]
    fn sets_with_brackets_inside_are_fine() {
        for ok in ["[(]", "[)]x", "^[^]]+$", "(?i)^steam_app_[0-9]+$", "^(Firefox|Zen)$"] {
            assert_eq!(regex_problem(ok), None, "{ok}");
        }
    }

    #[test]
    fn the_usual_mistakes_are_named() {
        assert_eq!(regex_problem("*firefox*"), Some("repeats nothing; for any text write .* instead of *"));
        assert_eq!(regex_problem("[abc"), Some("has an unclosed [ ] set"));
        assert_eq!(regex_problem("(a|b"), Some("has an unclosed group"));
        assert_eq!(regex_problem("a)"), Some("closes a group it never opened"));
        assert_eq!(regex_problem("trail\\"), Some("ends with a lone backslash"));
        assert_eq!(
            regex_problem("^foo(?=bar)"),
            Some("uses look-around or a back-reference, which not every compositor supports")
        );
        assert_eq!(regex_problem("a{2"), Some("isn't a valid regular expression"));
    }

    #[test]
    fn the_overview_says_what_happens_to_each_compositors_settings() {
        use DropInState::*;
        let of = DropInState::of;
        for target in Target::ALL.into_iter().filter(|t| t.self_configured()) {
            assert_eq!(of(target, Some(target), true, Some(true)), Elsewhere, "{target:?}");
            assert!(!status_line(target, Some(target), true, Some(true)).is_empty(), "{target:?}");
            assert!(!elsewhere_note(target).is_empty(), "{target:?}");
        }
        assert_eq!(of(Target::Niri, Some(Target::Niri), false, Some(true)), Off, "management off");
        assert_eq!(of(Target::Niri, Some(Target::Mango), true, Some(false)), Pending, "another runs");
        assert_eq!(of(Target::Niri, None, true, None), Pending, "none runs");
        assert_eq!(of(Target::Niri, Some(Target::Niri), true, None), Checking);
        assert_eq!(of(Target::Niri, Some(Target::Niri), true, Some(false)), Missing);
        assert_eq!(of(Target::Niri, Some(Target::Niri), true, Some(true)), Live);
        // Management off is never reported as "writing".
        let off = status_line(Target::Hyprland, Some(Target::Hyprland), false, Some(true));
        assert!(off.contains("writes nothing"), "{off}");
        assert!(!off.contains("Writing"), "{off}");
        let live = status_line(Target::Hyprland, Some(Target::Hyprland), true, Some(true));
        assert!(live.starts_with("Writing"), "{live}");
        // River reads no file: its line speaks of init, not of an include.
        let river = status_line(Target::River, Some(Target::River), true, Some(false));
        assert!(river.contains("init") && !river.contains("include"), "{river}");
        for target in [Target::Umbriel, Target::Sway, Target::Scroll, Target::River] {
            assert!(!drop_in_note(target).is_empty(), "{target:?}");
        }
    }

    #[test]
    fn every_layout_has_a_sketch_inside_the_frame() {
        for (name, _) in MANGO_LAYOUTS {
            let sketch = layout_sketch(name);
            assert!(!sketch.is_empty(), "{name}");
            for (x, y, w, h) in sketch {
                assert!(
                    *x >= 0.0 && *y >= 0.0 && x + w <= 1.0001 && y + h <= 1.0001,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn every_rule_option_has_a_label_and_an_editor() {
        for (name, _) in RULE_OPTIONS {
            assert!(!option_label(name).0.is_empty(), "{name}");
            let mut r = WindowRule::default();
            assert!(
                rule_flag(&mut r, name).is_some() || rule_opacity(&mut r, name).is_some(),
                "{name}"
            );
        }
    }
}
