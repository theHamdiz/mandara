//! The bar's customizable shortcuts menu, and hover menus on screen edges.
//!
//! Opens on a full-output overlay (`mandara-desktop-menu`) only while
//! shown. Built-in rows run existing shell actions; custom rows start a
//! program with its arguments, never through a shell.

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{
    App, AppContext as _, Context, FocusHandle, Global, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle, div, prelude::FluentBuilder as _, px,
};
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId};
use mandara_core::{SurfaceRole, ToGpui};
use mandara_i18n::t;
use mandara_theme::MandaraPalette;

use crate::glass::ReadOn as _;
use crate::glass::Bodied as _;
use crate::bidi::Bidi as _;
use crate::icons::icon;

/// Card width, logical px.
fn menu_w() -> f32 {
    crate::m3::or(220.0, 240.0)
}
/// One row height.
fn row_h() -> f32 {
    crate::m3::or(36.0, 38.0)
}
fn card_radius() -> f32 {
    crate::m3::or(crate::kit::tokens::LG, crate::m3::CORNER_L_PLUS)
}
/// Card padding.
const PAD: f32 = 8.0;
/// Least gap from the screen edge.
const EDGE: f32 = 8.0;
/// Icon size in a row.
const ICON: f32 = 16.0;
/// Row label size.
const LABEL: f32 = 13.0;

#[derive(Clone)]
struct Open(Option<WindowHandle<BarMenu>>);
impl Global for Open {}

/// Whether the shortcuts overlay is on screen. The shell watches this so an
/// edge-menu hold can end after the overlay closes.
#[derive(Clone, Copy, Default)]
pub struct Shown(pub bool);
impl Global for Shown {}

/// Whether the shortcuts overlay is open.
pub fn shown(cx: &App) -> bool {
    let Some(Open(Some(handle))) = cx.try_global::<Open>() else {
        return false;
    };
    cx.windows()
        .iter()
        .any(|window| window.window_id() == handle.window_id())
}

fn mark_shown(cx: &mut App, open: bool) {
    cx.set_global(Shown(open));
}

/// Opens the configured bar menu at `at` on `output`.
pub fn open_bar(output: &str, at: (f32, f32), vertical: bool, cx: &mut App) {
    let items = crate::state::config(cx).read(cx).get().bar_menu.items();
    open(
        output,
        at,
        vertical,
        items,
        KeyboardInteractivity::Exclusive,
        cx,
    );
}

/// Opens an edge hover menu (`[[edges.menus]]` index `which`).
pub fn open_edge(output: &str, which: usize, cx: &mut App) {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let Some(menu) = cfg.edges.menus.get(which).filter(|m| m.enabled) else {
        return;
    };
    if menu.open == mandara_config::bar_menu::EdgeOpen::Sidebar {
        crate::state::shell(cx).update(cx, |s, cx| s.hover_sidebar(output, cx));
        return;
    }
    let size = crate::plugins::dock::output_size(output, cx);
    let items = menu.as_bar_menu().items();
    let at = match menu.edge {
        mandara_config::bar_menu::EdgeSide::Left => (EDGE, size.1 * 0.5),
        mandara_config::bar_menu::EdgeSide::Right => (size.0 - EDGE, size.1 * 0.5),
        mandara_config::bar_menu::EdgeSide::Top => (size.0 * 0.5, EDGE),
        mandara_config::bar_menu::EdgeSide::Bottom => (size.0 * 0.5, size.1 - EDGE),
    };
    // Hover opens the menu. On-demand keyboard leaves typing in the focused
    // app until the person clicks the menu.
    open(
        output,
        at,
        false,
        items,
        KeyboardInteractivity::OnDemand,
        cx,
    );
}

/// Opens `rows` as a menu under the bar item just clicked in `window` (a
/// bar), beside the bars of that edge.
pub(crate) fn open_from_chip(rows: Vec<BarMenuItem>, window: &Window, cx: &mut App) {
    let Some(output) = crate::outputs::output_of(window, cx).or_else(|| crate::outputs::focused_monitor(cx)) else {
        return;
    };
    let pointer = window.mouse_position();
    let bar = window.viewport_size();
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let size = crate::plugins::dock::output_size(&output, cx);
    let position = cfg.bar().position;
    let at = on_output((f32::from(pointer.x), f32::from(pointer.y)), (f32::from(bar.width), f32::from(bar.height)), size, position);
    let live = crate::bar::gaps::Live::on(&cfg, &output, cx);
    let depth = crate::bar::layout::exclusive_zone;
    let radius_scale = 1.0; // (Corners take no room.)
    let bars = cfg.bars_on_output(&output).map(|(id, bar)| {
        let zone = if Some(id) == cfg.bars.primary_id() { live.main_metrics(&cfg, radius_scale) } else { live.metrics_of(&cfg, id, bar, false, radius_scale) };
        (bar.position, depth(&zone), if crate::bar::autohide::reserves(bar) { bar.window_gap() } else { -depth(&zone) })
    });
    let mut at = reaches(bars).into_iter().fold(at, |at, (edge, depth)| beside(at, depth, size, edge));
    for (right, edge) in [(false, mandara_config::BarPosition::Left), (true, mandara_config::BarPosition::Right)] {
        if cfg.side_bar_on(right) {
            at = beside(at, depth(&live.side_metrics(&cfg, right, radius_scale)), size, edge);
        }
    }
    let vertical = cfg.bar().position.is_vertical();
    open(&output, at, vertical, rows, KeyboardInteractivity::Exclusive, cx);
}

/// `at` in a bar's surface as a point of its output: a bottom bar's surface
/// ends at the output's bottom, a right bar's at its right edge.
fn on_output(at: (f32, f32), bar: (f32, f32), output: (f32, f32), position: mandara_config::BarPosition) -> (f32, f32) {
    match position {
        mandara_config::BarPosition::Bottom => (at.0, at.1 + output.1 - bar.1),
        mandara_config::BarPosition::Right => (at.0 + output.0 - bar.0, at.1),
        _ => at,
    }
}

/// How far the bars reach in from each edge: `bars` are their edge, their
/// depth and what lies between them and the next one, from the edge inwards.
/// One that reserves nothing leaves its own room to the next one too.
fn reaches(bars: impl Iterator<Item = (mandara_config::BarPosition, f32, f32)>) -> [(mandara_config::BarPosition, f32); 4] {
    use mandara_config::BarPosition::{Bottom, Left, Right, Top};
    let mut edges = [Top, Bottom, Left, Right].map(|edge| (edge, 0.0, 0.0));
    for (edge, depth, gap) in bars {
        for (_, used, reach) in edges.iter_mut().filter(|(e, ..)| *e == edge) {
            *reach = (*used + depth).max(*reach);
            *used += depth + gap;
        }
    }
    edges.map(|(edge, _, reach)| (edge, reach))
}

/// `at`, moved out of a bar that takes `depth` of the output's edge, so that
/// a menu opened there covers none of it.
fn beside(at: (f32, f32), depth: f32, output: (f32, f32), edge: mandara_config::BarPosition) -> (f32, f32) {
    let across = depth + EDGE + menu_w() * 0.5;
    match edge {
        mandara_config::BarPosition::Top if at.1 < depth => (at.0, depth),
        mandara_config::BarPosition::Bottom if at.1 > output.1 - depth => (at.0, output.1 - depth),
        mandara_config::BarPosition::Left if at.0 < depth => (across, at.1),
        mandara_config::BarPosition::Right if at.0 > output.0 - depth => (output.0 - across, at.1),
        _ => at,
    }
}

/// The card's top for a menu `h` tall opened at `y` on a screen `screen`
/// tall: under the pointer, or above it in the lower half (a bottom bar).
fn card_top(y: f32, h: f32, screen: f32) -> f32 {
    let top = if y > screen * 0.5 { y - EDGE - h } else { y + EDGE };
    top.clamp(EDGE, (screen - h - EDGE).max(EDGE))
}

fn open(
    output: &str,
    at: (f32, f32),
    vertical: bool,
    items: Vec<BarMenuItem>,
    keyboard: KeyboardInteractivity,
    cx: &mut App,
) {
    close(cx);
    if crate::lock::is_locked() {
        return;
    }
    let rows: Vec<BarMenuItem> = items.into_iter().filter(|i| i.enabled).collect();
    if rows.is_empty() {
        return;
    }
    let size = crate::plugins::dock::output_size(output, cx);
    let display = crate::plugins::dock::display_for(output, cx);
    let options = crate::plugins::dock::layer_options(
        SurfaceRole::DesktopMenu,
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size,
        Some(crate::desktop_menu::IGNORE_ZONES),
        keyboard,
        display,
    );
    let output = output.to_string();
    match cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            BarMenu {
                output,
                at,
                vertical,
                size,
                rows,
                hover: Some(0),
                focus,
                scroll: gpui::ScrollHandle::new(),
            }
        })
    }) {
        Ok(h) => {
            cx.set_global(Open(Some(h)));
            mark_shown(cx, true);
        }
        Err(err) => tracing::warn!("bar menu: {err:#}"),
    }
}

pub fn close(cx: &mut App) {
    if let Some(Open(Some(h))) = cx.try_global::<Open>().cloned() {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
    cx.set_global(Open(None));
    mark_shown(cx, false);
}

/// The words of `item`, its own if it has any.
pub fn label_of(item: &BarMenuItem) -> String {
    if !item.label.trim().is_empty() {
        return item.label.trim().to_string();
    }
    if !item.profile.is_empty() {
        return item.profile.clone();
    }
    match item.id {
        BarMenuItemId::MainMenu => t("Main menu").into(),
        BarMenuItemId::Studio => t("Mandara Studio").into(),
        BarMenuItemId::Launcher => t("Launcher").into(),
        BarMenuItemId::Screenshot => t("Screenshot").into(),
        BarMenuItemId::Clipboard => t("Clipboard").into(),
        BarMenuItemId::Wallpaper => t("Wallpaper").into(),
        BarMenuItemId::NextWallpaper => t("Next wallpaper").into(),
        BarMenuItemId::Profiles => t("Profiles").into(),
        BarMenuItemId::Sidebar => t("Sidebar").into(),
        BarMenuItemId::EditDesktop => t("Edit desktop").into(),
        BarMenuItemId::ReloadConfig => t("Reload config").into(),
        BarMenuItemId::Custom | BarMenuItemId::Unknown => t("Action").into(),
    }
}

/// The icon of `item`, its own if it names one.
pub fn glyph(item: &BarMenuItem) -> &'static str {
    if !item.icon.trim().is_empty() {
        return crate::desktop_menu::icon_named(item.icon.trim());
    }
    match item.id {
        BarMenuItemId::MainMenu => "grid",
        BarMenuItemId::Studio => "sliders",
        BarMenuItemId::Launcher => "search",
        BarMenuItemId::Screenshot => "camera",
        BarMenuItemId::Clipboard => "clipboard",
        BarMenuItemId::Wallpaper | BarMenuItemId::NextWallpaper => "image",
        BarMenuItemId::Profiles => "layers",
        BarMenuItemId::Sidebar => "sidebar",
        BarMenuItemId::EditDesktop => "pencil",
        BarMenuItemId::ReloadConfig => "refresh",
        BarMenuItemId::Custom | BarMenuItemId::Unknown => "package",
    }
}

fn run_item(item: &BarMenuItem, output: &str, at: (f32, f32), vertical: bool, cx: &mut App) {
    match item.id {
        BarMenuItemId::MainMenu => {
            let along = if vertical { at.1 } else { at.0 };
            crate::shell::toggle_main_menu(output, along, cx);
        }
        BarMenuItemId::Studio => crate::state::open_studio(cx),
        BarMenuItemId::Launcher => {
            let _ = crate::overlays::open_launcher_with(String::new(), cx);
        }
        BarMenuItemId::Screenshot => {
            crate::state::shell(cx).update(cx, |s, cx| {
                s.toggle_panel(crate::plugins::screenshot::ID, cx)
            });
        }
        BarMenuItemId::Clipboard => {
            crate::state::shell(cx).update(cx, |s, cx| {
                s.toggle_panel(crate::plugins::clipboard::ID, cx)
            });
        }
        BarMenuItemId::Wallpaper => crate::state::open_studio_at(Some("wallpaper".into()), cx),
        BarMenuItemId::NextWallpaper => crate::slideshow::advance_logged(cx),
        BarMenuItemId::Profiles if !item.profile.is_empty() => crate::plugins::profiles::apply(&item.profile, cx),
        BarMenuItemId::Profiles => crate::state::open_studio_at(Some("profiles".into()), cx),
        BarMenuItemId::Sidebar => crate::state::shell(cx).update(cx, |s, cx| {
            let open = !s.sidebar_visible();
            s.set_sidebar(open, cx);
        }),
        BarMenuItemId::EditDesktop => crate::desktop_edit::enter(cx),
        BarMenuItemId::ReloadConfig => crate::state::reload_config_from_disk(cx).detach(),
        BarMenuItemId::Custom => spawn(item),
        BarMenuItemId::Unknown => {}
    }
}

/// Starts the program of `item`, if it has one.
pub(crate) fn spawn(item: &BarMenuItem) {
    if let Some((program, args)) = item.argv() {
        run_program(program, args);
    }
}

/// Starts `program` from the home folder, never through a shell.
pub(crate) fn run_program(program: &str, args: &[String]) {
    use std::os::unix::process::CommandExt as _;
    let mut c = std::process::Command::new(program);
    c.args(args).process_group(0);
    if let Some(home) = std::env::var_os("HOME") {
        c.current_dir(home);
    }
    if let Err(err) = mandara_services::reaper::spawn(&mut c) {
        tracing::warn!("bar: starting {program}: {err}");
    }
}

/// Closes the overlay and tells the shell, so an edge-menu hold can end
/// once the pointer is off the strip.
fn dismiss(window: &mut Window, cx: &mut Context<BarMenu>) {
    window.remove_window();
    cx.defer(|cx| {
        cx.set_global(Open(None));
        mark_shown(cx, false);
    });
}

struct BarMenu {
    output: String,
    at: (f32, f32),
    vertical: bool,
    size: (f32, f32),
    rows: Vec<BarMenuItem>,
    hover: Option<usize>,
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
}

impl BarMenu {
    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.rows.get(i).cloned() else {
            return;
        };
        let (output, at, vertical) = (self.output.clone(), self.at, self.vertical);
        dismiss(window, cx);
        cx.defer(move |cx| crate::state::on_bar(&output, cx, |cx| run_item(&item, &output, at, vertical, cx)));
    }
}

impl Render for BarMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        let behind = crate::glass::behind_whole(&palette, window, cx);
        let full_h = PAD * 2.0 + row_h() * self.rows.len() as f32;
        let h = full_h.min((self.size.1 - EDGE * 2.0).max(row_h()));
        let x = (self.at.0 - menu_w() * 0.5).clamp(EDGE, (self.size.0 - menu_w() - EDGE).max(EDGE));
        let y = card_top(self.at.1, h, self.size.1);
        let hover = self.hover;
        div()
            .id("bar-menu-root")
            .size_full()
            .relative()
            .font_family(crate::fonts::fonts(cx).ui.clone())
            .text_color(palette.on_surface.hsla())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let n = this.rows.len();
                match e.keystroke.key.as_str() {
                    "escape" => dismiss(window, cx),
                    "up" if n > 0 => {
                        this.hover = Some(this.hover.map_or(n - 1, |i| (i + n - 1) % n));
                        if let Some(i) = this.hover {
                            this.scroll.scroll_to_item(i);
                        }
                    }
                    "down" if n > 0 => {
                        this.hover = Some(this.hover.map_or(0, |i| (i + 1) % n));
                        if let Some(i) = this.hover {
                            this.scroll.scroll_to_item(i);
                        }
                    }
                    "enter" | "space" => {
                        if let Some(i) = this.hover {
                            this.pick(i, window, cx);
                        }
                    }
                    _ => return,
                }
                cx.notify();
            }))
            .child(
                div()
                    .id("bar-menu-outside")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, window, cx| dismiss(window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, _: &MouseDownEvent, window, cx| dismiss(window, cx)),
                    ),
            )
            .child(
                card(&self.rows, hover, h, &self.scroll, &palette, behind.as_ref(), cx)
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .occlude(),
            )
            .read_on(behind.as_ref())
    }
}

fn card(
    rows: &[BarMenuItem],
    hover: Option<usize>,
    height: f32,
    scroll: &gpui::ScrollHandle,
    p: &MandaraPalette,
    behind: Option<&crate::glass::Behind>,
    cx: &mut Context<BarMenu>,
) -> gpui::Stateful<gpui::Div> {
    let mut list = div()
        .id("bar-menu-rows")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p(px(PAD))
        .flex()
        .flex_col();
    for (i, item) in rows.iter().enumerate() {
        let on = hover == Some(i);
        let label = label_of(item);
        list = list.child(
            div()
                .id(SharedString::from(format!("bar-menu-{i}")))
                .h(px(row_h()))
                .px(px(PAD))
                .rounded(px(crate::m3::or(crate::kit::tokens::SM, crate::m3::CORNER_M)))
                .row()
                .items_center()
                .gap(px(PAD))
                .cursor_pointer()
                .when(on, |el| {
                    el.bg(p.primary.with_alpha(crate::kit::alpha::SELECTED).hsla())
                })
                .hover(|s| {
                    s.bg(p
                        .on_surface
                        .with_alpha(crate::kit::alpha::HOVER_FILLED)
                        .hsla())
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.hover != Some(i) {
                        this.hover = Some(i);
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    this.pick(i, window, cx)
                }))
                .child(icon(
                    glyph(item),
                    ICON,
                    if on { p.primary } else { p.on_surface_variant },
                ))
                // As it is: the menu's own labels are translated already, and a
                // profile's name or a person's label is theirs.
                .child(div().text_size(px(LABEL)).child(label)),
        );
    }
    div()
        .id("bar-menu-card")
        .w(px(menu_w()))
        .h(px(height))
        .rounded(px(card_radius()))
        .bodied(behind, card_radius(), if crate::m3::on() { crate::m3::menu_fill(p) } else { crate::shell::frame_color(p) }.hsla())
        .when(crate::style::borders() && behind.is_none(), |el| {
            el.border_1().border_color(
                p.specular_rim_light
                    .with_alpha(crate::kit::alpha::SECONDARY_TEXT)
                    .hsla(),
            )
        })
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::bar_menu::BarMenuConfig;

    /// The menu opens on the clicked item, clear of the bar at either edge.
    #[test]
    fn a_menu_opens_beside_the_bar_at_every_edge() {
        use mandara_config::BarPosition;
        let screen = (1920.0, 1080.0);
        assert_eq!(on_output((900.0, 20.0), (1920.0, 60.0), screen, BarPosition::Top), (900.0, 20.0));
        assert_eq!(on_output((900.0, 40.0), (1920.0, 60.0), screen, BarPosition::Bottom), (900.0, 1060.0));
        assert_eq!(on_output((30.0, 500.0), (60.0, 1080.0), screen, BarPosition::Right), (1890.0, 500.0));
        assert_eq!(card_top(20.0, 200.0, 1080.0), 20.0 + EDGE);
        assert_eq!(card_top(1060.0, 200.0, 1080.0), 1060.0 - EDGE - 200.0, "above a bottom bar");
        assert_eq!(card_top(600.0, 2000.0, 1080.0), EDGE, "a long list scrolls inside the screen");
    }

    #[test]
    fn a_menu_of_an_item_covers_none_of_its_bar() {
        use mandara_config::BarPosition::{Bottom, Left, Right, Top};
        let screen = (1920.0, 1080.0);
        let half = menu_w() * 0.5;
        assert_eq!(card_top(beside((900.0, 12.0), 30.0, screen, Top).1, 200.0, screen.1), 30.0 + EDGE);
        assert_eq!(card_top(beside((900.0, 1070.0), 44.0, screen, Bottom).1, 200.0, screen.1), 1080.0 - 44.0 - EDGE - 200.0);
        assert_eq!(beside((10.0, 400.0), 48.0, screen, Left).0 - half, 48.0 + EDGE);
        assert_eq!(beside((1910.0, 400.0), 48.0, screen, Right).0 + half, 1920.0 - 48.0 - EDGE);
        for edge in [Top, Bottom, Left, Right] {
            assert_eq!(beside((900.0, 500.0), 48.0, screen, edge), (900.0, 500.0), "a bar elsewhere leaves it");
        }
        // Two bars at the top, a gap between them, and an extra one at the left.
        let stacked = reaches([(Top, 30.0, 4.0), (Left, 48.0, 0.0), (Top, 20.0, 4.0)].into_iter());
        assert_eq!(stacked, [(Top, 54.0), (Bottom, 0.0), (Left, 48.0), (Right, 0.0)]);
        // One that hides lies over the next one.
        assert_eq!(reaches([(Top, 30.0, -30.0), (Top, 20.0, 4.0)].into_iter())[0], (Top, 30.0));
        let at = |from| stacked.into_iter().fold(from, |at, (edge, depth)| beside(at, depth, screen, edge));
        assert_eq!(at((900.0, 40.0)), (900.0, 54.0));
        assert_eq!(at((20.0, 400.0)).0 - half, 48.0 + EDGE);
    }

    #[test]
    fn default_menu_keeps_every_shortcut() {
        let items = BarMenuConfig::default().items();
        assert_eq!(items.len(), BarMenuItemId::BUILTIN.len());
        assert!(items.iter().all(|i| i.enabled));
    }

    #[test]
    fn every_shortcut_has_an_icon_that_exists() {
        for item in BarMenuConfig::default().items().into_iter().chain(mandara_config::main_menu::MainMenuConfig::default().rows()) {
            let glyph = glyph(&item);
            assert!(crate::icons::ICON_NAMES.contains(&glyph), "{glyph}");
        }
    }
}
