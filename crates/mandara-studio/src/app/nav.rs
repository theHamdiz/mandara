//! Studio's sidebar and Home page.
//!
//! Home is a widget dashboard: a greeting over the live wallpaper with an
//! accent wash, a bento of live cards (shell status, the theme with a
//! one-click switch, quick settings, recent changes and profiles) and a
//! card per sidebar group with a pill for each of its pages.
//!
//! The sidebar lists Home, then every section under its group
//! ([`NavGroup`]): collapsible (remembered per user in
//! [`crate::ui_state`]), scrollable, compact enough to fit expanded at
//! 1440 px, keyboard-navigable and mirrored for right-to-left languages.
//! While searching, every group opens and sections without matches fade.
//!
//! Keyboard: Ctrl+F / Ctrl+K focus the search; Alt+↑/↓ (or
//! Ctrl+PgUp/PgDn) step through the sections from anywhere. With the
//! sidebar focused (click it, or Ctrl+L): ↑/↓ step, Home/End jump,
//! ←/→ (mirrored in RTL) collapse or expand the current group, Enter
//! toggles it.

use mandara_ui::bidi::Bidi as _;
use mandara_ui::style::ClipRounded as _;
use std::collections::HashMap;

use chrono::Timelike as _;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, div, img, prelude::FluentBuilder as _, px,
};
use mandara_config::{ShellConfig, ThemeMode};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tr};
use mandara_plugins::PluginRegistry;
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;
use mandara_ui::plugins::external::StudioPage;
use mandara_ui::state::update_config;

use super::compositor_page::{badge, button, card};
use super::themes_page::{apply_theme, section_head, shell_mock};
use super::{StudioView, grid};
use crate::registry::{self, Control, NavGroup, Section, Setting};
use crate::tokens::*;

/// Frames Tab waits for the focused control's place before giving up on
/// scrolling to it (one to draw it, a spare for a page still settling).
pub(super) const REVEAL_FRAMES: u8 = 3;

/// The active section's label is lifted off its container (darker in light mode).
const NAV_ACTIVE_LIGHTEN_DARK: f32 = 0.1;
const NAV_ACTIVE_LIGHTEN_LIGHT: f32 = -0.05;
/// The chevron points down when a group is open (a quarter turn).
const CHEVRON_OPEN_RAD: f32 = std::f32::consts::FRAC_PI_2;
/// …and towards the reading direction's end when collapsed (RTL: a half turn).
const CHEVRON_RTL_RAD: f32 = std::f32::consts::PI;
/// Leading accent bar on the active row while the sidebar has focus.
const FOCUS_BAR_W_PX: f32 = 3.0;
const FOCUS_BAR_H_PX: f32 = 14.0;
/// Angle of the Home hero's fallback gradient (no wallpaper) and of the
/// group chips' and theme swatches' fills.
const HERO_GRADIENT_DEG: f32 = 135.0;
/// The hero's accent wash runs from the reading start (opaque, under the
/// text) to the end (the wallpaper showing through).
const HERO_WASH_DEG: f32 = 90.0;
const HERO_WASH_RTL_DEG: f32 = 270.0;
const HERO_MIN_H_PX: f32 = 230.0;
const HERO_GREETING_PX: f32 = 34.0;
/// Greeting by local hour: morning from 5, afternoon from 12, evening from 18.
const MORNING_FROM_H: u32 = 5;
const AFTERNOON_FROM_H: u32 = 12;
const EVENING_FROM_H: u32 = 18;
/// The bento: two widgets per row from this column width (else stacked),
/// the wider one taking this share of the row.
const BENTO_SPLIT_MIN_W_PX: f32 = 720.0;
const BENTO_WIDE_SHARE: f32 = 0.58;
const WIDGET_PAD_PX: f32 = SPACE_18_PX;
/// Shell status: the CPU chart's samples (one a second, a minute kept),
/// its least height, the shortest bar as a share of it and the gap; the
/// scale never drops below this many percent.
const SPARK_BARS: usize = crate::perf::HISTORY;
const SPARK_H_PX: f32 = 56.0;
const SPARK_MIN_FRAC: f32 = 0.06;
const SPARK_GAP_PX: f32 = 2.0;
const CPU_SPARK_FLOOR_PERCENT: f32 = 5.0;
/// Theme widget: the mock's height per unit of width, and how many theme
/// swatches it offers.
const LOOK_MOCK_ASPECT: f32 = 0.5;
const HOME_THEME_SWATCHES: usize = 8;
/// Quick settings tiles.
const QUICK_TILE_GRID: CardGrid = CardGrid { min_w: 170.0, max_w: 400.0, gap: SPACE_8_PX };
const QUICK_TILE_MIN_H_PX: f32 = 60.0;
const QUICK_LOCKED_OPACITY: f32 = 0.45;
/// A tile's hover lifts its fill by this much lightness (darkens in light mode).
const QUICK_HOVER_LIFT: f32 = 0.04;
/// Recent changes listed, and saved profiles named.
const HOME_RECENT_SHOWN: usize = 4;
const HOME_PROFILES_SHOWN: usize = 3;
/// Emphasis of the active row, group headers and Home card titles: medium,
/// since the Arabic UI font has no semibold cut (synthesized bold smears
/// small Arabic text).
const NAV_STRONG: FontWeight = FontWeight::MEDIUM;
/// The widest share of a plugin page's sidebar row its plugin's name takes
/// (the page's title keeps the rest).
const PLUGIN_NAME_MAX_SHARE: f32 = 0.45;

/// One stop of the sidebar's keyboard walk: a Studio page, or a plugin's
/// page (plugin id, page id) where the sidebar lists it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum NavStop {
    Section(Section),
    Page(SharedString, SharedString),
}

/// The sidebar's order: Home, each group's pages, and after Extend's own
/// pages the plugins' `pages`.
pub(super) fn nav_stops(pages: &[StudioPage]) -> Vec<NavStop> {
    let mut out = vec![NavStop::Section(Section::Home)];
    for group in NavGroup::ALL {
        out.extend(group.sections().iter().copied().map(NavStop::Section));
        if group == NavGroup::Extend {
            out.extend(pages.iter().map(|p| NavStop::Page(p.plugin.clone(), p.id.clone())));
        }
    }
    out
}

/// Whether the sidebar lists a group's rows whole: when it isn't
/// collapsed, while searching, and always in the rail (which has no
/// headers to open a group with). `StudioView::nav` draws with it and
/// [`nav_row`] counts with it.
fn group_open(collapsed: bool, rail: bool, searching: bool) -> bool {
    searching || rail || !collapsed
}

/// Where Studio is now, as the sidebar draws it.
struct NavNow<'a> {
    section: Section,
    plugin_page: Option<&'a (String, String)>,
    rail: bool,
    searching: bool,
}

/// Index of `target`'s row among the sidebar scroller's children: the
/// spacer, the search, Home, then a header (or the rail's gap) per group
/// followed by the rows it lists ([`group_open`]; a closed group lists only
/// the page you're on), Extend's own, then the plugins' `pages`.
fn nav_row(target: &NavStop, pages: &[StudioPage], now: &NavNow, collapsed: impl Fn(NavGroup) -> bool) -> usize {
    // Top spacer, search field, Home.
    const LEADING_ROWS: usize = 3;
    let mut i = LEADING_ROWS;
    if *target == NavStop::Section(Section::Home) {
        return i - 1;
    }
    for g in NavGroup::ALL {
        let open = group_open(collapsed(g), now.rail, now.searching);
        i += 1;
        for s in g.sections() {
            let this = NavStop::Section(*s) == *target;
            if open || *s == now.section || this {
                if this {
                    return i;
                }
                i += 1;
            }
        }
        if g == NavGroup::Extend {
            if let NavStop::Page(plugin, page) = target {
                // A closed group shows only the page you're on.
                let at = pages.iter().position(|p| p.plugin == *plugin && p.id == *page).unwrap_or(0);
                return i + if open { at } else { 0 };
            }
            i += plugin_rows(pages, now.plugin_page, open, now.searching);
        }
    }
    i
}

/// Whether the sidebar lists plugin page `page`: never while searching
/// (search covers Studio's settings), in an open Extend group, and in a
/// collapsed one only when it is the page on screen (`current`).
fn plugin_row_shown(page: &StudioPage, current: Option<&(String, String)>, open: bool, searching: bool) -> bool {
    let shown = current.is_some_and(|(pl, pg)| page.plugin == pl.as_str() && page.id == pg.as_str());
    !searching && (open || shown)
}

/// The element id of plugin page `page`'s sidebar row: `/` is in neither
/// id, so two pairs never share one (and with it GPUI's press state).
fn plugin_row_id(plugin: &str, page: &str) -> SharedString {
    SharedString::from(format!("nav-plugin/{plugin}/{page}"))
}

/// How many plugin page rows the sidebar lists ([`plugin_row_shown`]).
fn plugin_rows(pages: &[StudioPage], current: Option<&(String, String)>, open: bool, searching: bool) -> usize {
    pages.iter().filter(|page| plugin_row_shown(page, current, open, searching)).count()
}

/// The settings Home offers directly (config paths in the registry).
pub(super) const QUICK_SETTINGS: &[&str] = &["/theme/mode", "/bar/layout", "/night_light/enabled", "/motion/reduce_motion", "/theme/adjustments/high_contrast"];

/// Matching settings and pages per section for a search query; settings
/// of a plugin that is off don't count, as the page doesn't show them.
fn search_hits(query: &str, cfg: &ShellConfig, plugins: Option<&PluginRegistry>) -> HashMap<Section, usize> {
    let mut hits: HashMap<Section, usize> = HashMap::new();
    for setting in super::search_hits(query, cfg, plugins) {
        *hits.entry(setting.section).or_default() += 1;
    }
    let found = super::form::found(query);
    for &(_, section) in &found.pages {
        hits.entry(section).or_insert(1);
    }
    for (target, ..) in &found.tabs {
        if let Some(section) = target.split('/').next().and_then(crate::resolve_section) {
            hits.entry(section).or_insert(1);
        }
    }
    hits
}

/// Scrolls `scroll` so `target` shows when it is one of its controls (its
/// parents clip it to `clip`); returns how far the content moved.
pub(super) fn reveal_in(scroll: &gpui::ScrollHandle, target: gpui::Bounds<gpui::Pixels>, clip: gpui::Bounds<gpui::Pixels>) -> Option<gpui::Pixels> {
    let viewport = scroll.bounds();
    // Inside it, its parents clip a control to its viewport (to nothing
    // when a clipping card is scrolled right out of it).
    let within = |inner: gpui::Bounds<gpui::Pixels>| {
        inner.origin.x >= viewport.origin.x - px(1.0)
            && inner.bottom_right().x <= viewport.bottom_right().x + px(1.0)
    };
    let clipped_out = clip.size.width <= px(0.0) || clip.size.height <= px(0.0);
    let inside = within(target)
        && (clipped_out
            || (within(clip)
                && clip.origin.y >= viewport.origin.y - px(1.0)
                && clip.bottom_right().y <= viewport.bottom_right().y + px(1.0)));
    let offset = scroll.offset();
    let top = viewport.top() + offset.y - px(1.0);
    let bottom = viewport.bottom() + offset.y + scroll.max_offset().y + px(1.0);
    if !inside || target.top() < top || target.bottom() > bottom {
        return None;
    }
    let y = super::keyboard::reveal_offset(
        offset.y.into(),
        scroll.max_offset().y.into(),
        (viewport.top().into(), viewport.bottom().into()),
        (target.top().into(), target.bottom().into()),
    )?;
    scroll.set_offset(gpui::point(offset.x, px(y)));
    Some(px(y) - offset.y)
}

impl StudioView {
    /// Collapses or expands a sidebar group and remembers it.
    pub(super) fn toggle_group(&mut self, group: NavGroup, cx: &mut Context<Self>) {
        self.ui.toggle(group);
        crate::ui_state::save(&self.ui);
        cx.notify();
    }

    fn set_group_collapsed(&mut self, group: NavGroup, collapsed: bool, cx: &mut Context<Self>) {
        if self.ui.is_collapsed(group) != collapsed {
            self.ui.set_collapsed(group, collapsed);
            crate::ui_state::save(&self.ui);
            cx.notify();
        }
    }

    /// Moves `delta` pages along the sidebar order (wrapping), plugins'
    /// pages included where the sidebar lists them.
    fn step_section(&mut self, delta: isize, cx: &mut Context<Self>) {
        let pages = mandara_ui::plugins::external::studio_pages(cx);
        let order = nav_stops(&pages);
        let here = match &self.plugin_page {
            Some((plugin, page)) => NavStop::Page(plugin.as_str().into(), page.as_str().into()),
            None => NavStop::Section(self.section),
        };
        let at = order.iter().position(|s| *s == here).unwrap_or(0) as isize;
        let next = &order[(at + delta).rem_euclid(order.len() as isize) as usize];
        match next {
            NavStop::Section(section) => self.show(*section, cx),
            NavStop::Page(plugin, page) => self.show_plugin_page(plugin, page, cx),
        }
        self.nav_scroll.scroll_to_item(self.nav_row_index(next, &pages));
    }

    /// Index of `target`'s row among the scroller's children (for
    /// scroll-into-view), counted as the sidebar draws its rows
    /// ([`nav_row`]) from where Studio is now.
    fn nav_row_index(&self, target: &NavStop, pages: &[StudioPage]) -> usize {
        let now = NavNow { section: self.section, plugin_page: self.plugin_page.as_ref(), rail: self.rail, searching: !self.query.is_empty() };
        nav_row(target, pages, &now, |g| self.ui.is_collapsed(g))
    }

    /// After Tab: scrolls the page so the control it reached shows, once a
    /// drawn frame says where that is. Controls outside the page (title
    /// bar, sidebar) leave it where it is.
    pub(super) fn reveal_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reveal_focus == 0 {
            return;
        }
        self.reveal_focus -= 1;
        let Some((target, clip)) = window.focused_bounds() else {
            if self.reveal_focus > 0 {
                window.request_animation_frame();
            }
            return;
        };
        self.reveal_focus = 0;
        // The login page lists its settings in a scroller of its own.
        let login = self.section == Section::LoginScreen && self.auth_tab == super::auth_page::AuthTab::Login;
        let target = match login.then(|| super::greeter_page::reveal(target, clip, cx)).flatten() {
            Some(moved) => gpui::Bounds { origin: gpui::point(target.origin.x, target.origin.y + moved), ..target },
            None => target,
        };
        reveal_in(&self.content_scroll, target, clip);
    }

    /// Studio-wide keys (bubbled from wherever focus is); returns whether
    /// the key was used.
    pub(super) fn nav_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A shortcut being recorded gets every key.
        if self.capturing.is_some() {
            return false;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let rtl = mandara_i18n::language().is_rtl();
        let nav_focused = self.nav_focus.is_focused(window);
        match k.key.as_str() {
            "f" | "k" if m.control && !m.alt && !m.shift => {
                self.search.update(cx, |f, cx| f.focus(window, cx));
            }
            "l" if m.control && !m.alt && !m.shift => self.nav_focus.focus(window, cx),
            "down" if m.alt => self.step_section(1, cx),
            "up" if m.alt => self.step_section(-1, cx),
            "pagedown" if m.control => self.step_section(1, cx),
            "pageup" if m.control => self.step_section(-1, cx),
            // Tab walks the page's tab stops (cards and chips that set a
            // `tab_index`, such as Themes → Cursor's gallery).
            // Not while a dialog is over the page: focus would land on a
            // control under its scrim.
            "tab" if !m.control && !m.alt && !m.platform && !self.overlay_open => {
                if m.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                // Scrolled into view once a frame shows where it landed.
                self.reveal_focus = REVEAL_FRAMES;
            }
            // A page's dialog: Tab walks its controls and wraps, skipping
            // the page's under the scrim. Nothing there to reach: focus
            // stays where it was.
            "tab" if !m.control && !m.alt && !m.platform && self.dialog_tab_scope.is_some() => {
                let Some(scope) = self.dialog_tab_scope.clone() else { return false };
                let start = window.focused(cx);
                let reached = tab_within(TAB_STOPS_MAX, || {
                    if m.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    scope.contains_focused(window, cx)
                });
                if !reached {
                    match start {
                        Some(handle) => window.focus(&handle, cx),
                        None => window.blur(cx),
                    }
                }
            }
            _ if !nav_focused || m.control || m.alt || m.platform => return false,
            "down" => self.step_section(1, cx),
            "up" => self.step_section(-1, cx),
            "home" => self.show(Section::Home, cx),
            "end" => {
                let last = registry::nav_order().last().unwrap_or(Section::Home);
                self.show(last, cx);
                let pages = mandara_ui::plugins::external::studio_pages(cx);
                self.nav_scroll.scroll_to_item(self.nav_row_index(&NavStop::Section(last), &pages));
            }
            "left" | "right" | "enter" | "space" => {
                // A plugin's page sits in Extend (the section under it is
                // Home, which has no group).
                let Some(group) = (if self.plugin_page.is_some() { Some(NavGroup::Extend) } else { self.section.group() }) else { return false };
                let collapse = match k.key.as_str() {
                    "enter" | "space" => !self.ui.is_collapsed(group),
                    "left" => !rtl,
                    _ => rtl,
                };
                self.set_group_collapsed(group, collapse, cx);
            }
            "escape" => window.blur(cx),
            _ => return false,
        }
        true
    }

    fn nav_item(&self, section: Section, rail: bool, frame: Option<&mandara_config::studio::StudioFrame>, hits: Option<&HashMap<Section, usize>>, focused: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let item_h = frame.map_or(NAV_ITEM_H_PX, |f| f.nav_height);
        let item_radius = frame.map_or(RADIUS_9_PX, |f| f.nav_radius);
        let active = section == self.section && self.query.is_empty() && self.plugin_page.is_none();
        let rtl = mandara_i18n::language().is_rtl();
        let count = hits.map(|h| h.get(&section).copied().unwrap_or(0));
        div()
            .id(("nav", section as usize))
            .relative()
            .h(px(item_h))
            .flex_none()
            .when(rail, |el| el.w(px(DIM_44_PX)).justify_center())
            .when(!rail, |el| el.px(px(SPACE_10_PX)))
            .rounded(px(item_radius))
            .row()
            .items_center()
            .gap(px(SPACE_10_PX))
            .cursor_pointer()
            .when(active, |el| el.bg(p.primary_container.hsla()).text_color(p.primary.lighten(if p.is_dark { NAV_ACTIVE_LIGHTEN_DARK } else { NAV_ACTIVE_LIGHTEN_LIGHT }).hsla()))
            .when(!active, |el| el.hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_6).hsla())))
            .when(count == Some(0), |el| el.opacity(NAV_NO_MATCH_ALPHA))
            // Keyboard focus: a short accent bar at the row's leading edge.
            .when(active && focused, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px((item_h - FOCUS_BAR_H_PX) / 2.0))
                        .when(rtl, |el| el.right_0())
                        .when(!rtl, |el| el.left_0())
                        .w(px(FOCUS_BAR_W_PX))
                        .h(px(FOCUS_BAR_H_PX))
                        .rounded_full()
                        .bg(p.primary.hsla()),
                )
            })
            .child(icon(section.icon(), NAV_ICON_PX, if active { p.primary } else { p.on_surface_variant }))
            .when(!rail, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .when(rtl, |el| el.text_right())
                        .font_weight(if active { NAV_STRONG } else { FontWeight::NORMAL })
                        .child(section.label()),
                )
                .when_some(count.filter(|n| *n > 0), |el, n| {
                    el.child(div().flex_none().text_size(px(TEXT_11_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(p.primary.hsla()).child(n.to_string()))
                })
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.nav_focus.focus(window, cx);
                this.show(section, cx);
            }))
            .into_any_element()
    }

    /// A plugin's whole Studio page in the sidebar (after Extend's own
    /// pages): its icon and title like a page of Studio's, and the plugin's
    /// name after it in a quiet caption (in the rail, a small plug on the
    /// icon), so it never passes for one of Studio's pages.
    fn plugin_nav_item(&self, page: &StudioPage, rail: bool, frame: Option<&mandara_config::studio::StudioFrame>, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let item_h = frame.map_or(NAV_ITEM_H_PX, |f| f.nav_height);
        let item_radius = frame.map_or(RADIUS_9_PX, |f| f.nav_radius);
        let active = self.query.is_empty() && self.plugin_page.as_ref().is_some_and(|(pl, pg)| page.plugin == pl.as_str() && page.id == pg.as_str());
        let rtl = mandara_i18n::language().is_rtl();
        let (plugin_id, page_id) = (page.plugin.clone(), page.id.clone());
        div()
            .id(plugin_row_id(&page.plugin, &page.id))
            .relative()
            .h(px(item_h))
            .flex_none()
            .when(rail, |el| el.w(px(DIM_44_PX)).justify_center())
            .when(!rail, |el| el.px(px(SPACE_10_PX)))
            .rounded(px(item_radius))
            .row()
            .items_center()
            .gap(px(SPACE_10_PX))
            .cursor_pointer()
            .when(active, |el| el.bg(p.primary_container.hsla()).text_color(p.primary.lighten(if p.is_dark { NAV_ACTIVE_LIGHTEN_DARK } else { NAV_ACTIVE_LIGHTEN_LIGHT }).hsla()))
            .when(!active, |el| el.hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_6).hsla())))
            .child(icon(page.icon, NAV_ICON_PX, if active { p.primary } else { p.on_surface_variant }))
            .when(rail, |el| el.child(div().absolute().inset_end(px(SPACE_4_PX)).bottom(px(SPACE_4_PX)).child(icon("plug", ICON_10_PX, p.on_surface_variant))))
            .when(!rail, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .when(rtl, |el| el.text_right())
                        .font_weight(if active { NAV_STRONG } else { FontWeight::NORMAL })
                        .child(page.title.clone()),
                )
                .child(div().min_w(px(0.0)).max_w(gpui::relative(PLUGIN_NAME_MAX_SHARE)).truncate().text_size(px(TEXT_11_PX)).text_color(p.on_surface_variant.hsla()).child(page.plugin_name.clone()))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.nav_focus.focus(window, cx);
                this.show_plugin_page(&plugin_id, &page_id, cx);
            }))
            .into_any_element()
    }

    fn nav_header(&self, group: NavGroup, open: bool, searching: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let rtl = mandara_i18n::language().is_rtl();
        let turn = if open { CHEVRON_OPEN_RAD } else if rtl { CHEVRON_RTL_RAD } else { 0.0 };
        div()
            .id(("nav-group", group as usize))
            .mt(px(NAV_GROUP_GAP_PX))
            .h(px(NAV_HEADER_H_PX))
            .flex_none()
            .px(px(SPACE_10_PX))
            .rounded(px(RADIUS_8_PX))
            .row()
            .items_center()
            .gap(px(SPACE_6_PX))
            .text_size(px(TEXT_11_5_PX))
            .font_weight(NAV_STRONG)
            .text_color(p.on_surface_variant.hsla())
            .when(!searching, |el| el.cursor_pointer().hover(|s| s.text_color(p.on_surface.hsla())))
            .child(div().flex_1().min_w(px(0.0)).truncate().when(rtl, |el| el.text_right()).child(tr(group.title())))
            .when(!searching, |el| {
                el.child(gpui::svg().path("icons/chevron-right.svg").size(px(NAV_CHEVRON_PX)).flex_none().text_color(p.on_surface_variant.hsla()).with_transformation(gpui::Transformation::rotate(gpui::radians(turn))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_group(group, cx)))
            })
            .into_any_element()
    }

    /// Search, Home and page groups. Branding belongs to the window title bar.
    pub(super) fn nav(&mut self, rail: bool, frame: Option<&mandara_config::studio::StudioFrame>, window: &mut Window, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.nav_focus.is_focused(window);
        let searching = !self.query.is_empty();
        let hits = searching.then(|| {
            let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
            search_hits(&self.query, &cfg, cx.try_global::<PluginRegistry>())
        });
        let titled = crate::client_controls(window.window_decorations(), registry::running_compositor());
        let mut nav = super::studio_frame::sidebar(div(), frame, titled, p)
            .id("studio-nav")
            .track_focus(&self.nav_focus)
            .track_scroll(&self.nav_scroll)
            .w(px(super::studio_frame::sidebar_width(frame, rail)))
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(SPACE_12_PX))
            .py(px(SPACE_14_PX))
            .row()
            .flex_col()
            .when(rail, |el| el.items_center())
            .gap(px(NAV_ITEM_GAP_PX))
            // Preserve row indices used by scroll-into-view as the rail changes.
            .child(div().h(px(SPACE_4_PX)).flex_none())
            // The rail moves the search into the page header; keep the
            // child count stable for scroll-into-view.
            .child(div().flex_none().when(!rail, |el| el.pb(px(SPACE_10_PX)).child(self.search.clone())))
            .child(self.nav_item(Section::Home, rail, frame, hits.as_ref(), focused, p, cx));
        for group in NavGroup::ALL {
            let open = group_open(self.ui.is_collapsed(group), rail, searching);
            nav = nav.child(if rail { div().h(px(NAV_GROUP_GAP_PX)).flex_none().into_any_element() } else { self.nav_header(group, open, searching, p, cx) });
            for section in group.sections().iter().copied() {
                // A collapsed group still shows the page you're on.
                if open || section == self.section {
                    nav = nav.child(self.nav_item(section, rail, frame, hits.as_ref(), focused, p, cx));
                }
            }
            // Pages switched-on plugins add, after Extend's own (never
            // while searching: search covers Studio's settings).
            if group == NavGroup::Extend {
                for page in mandara_ui::plugins::external::studio_pages(cx).iter() {
                    if plugin_row_shown(page, self.plugin_page.as_ref(), open, searching) {
                        nav = nav.child(self.plugin_nav_item(page, rail, frame, p, cx));
                    }
                }
            }
        }
        // The sidebar's overlay scroll bar (the wrapper takes its place).
        let bar = mandara_ui::scrollbar::keyed_state("studio-nav");
        mandara_ui::scrollbar::with_scrollbar(nav, &self.nav_scroll, &bar, p).h_full().flex_none().row().flex_col().into_any_element()
    }

    // ── Home ────────────────────────────────────────────────────────────

    /// Home: a greeting over the wallpaper, a bento of live widgets (shell
    /// status, the theme with a one-click switch, quick settings, recent
    /// changes and profiles), then a card per sidebar group.
    pub(super) fn home_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Sample the shell only while Home is on screen and the window can
        // be seen.
        self.poll_performance(window, cx);
        let fonts = mandara_ui::fonts::fonts(cx);
        let column = self.page.column_w;
        let split = column >= BENTO_SPLIT_MIN_W_PX;
        let wide_w = if split { ((column - BENTO_GAP_PX) * BENTO_WIDE_SHARE).floor() } else { column };
        let narrow_w = if split { column - BENTO_GAP_PX - wide_w } else { column };
        let hero = self.home_hero(cfg, p, cx);
        let status = self.home_status(cfg, p, cx);
        let look = self.home_look(cfg, narrow_w - 2.0 * WIDGET_PAD_PX, p, cx);
        let recent = self.home_recent(p, cx);
        let quick = self.home_quick(cfg, wide_w - 2.0 * WIDGET_PAD_PX, p, cx);
        let bento = div().row().flex_col().gap(px(BENTO_GAP_PX)).child(bento_row(split, [(status, wide_w), (look, narrow_w)])).child(bento_row(split, [(recent, narrow_w), (quick, wide_w)]));
        let fit = grid::fit(column, HOME_GROUP_GRID).balanced(NavGroup::ALL.len());
        let cards: Vec<AnyElement> = NavGroup::ALL.into_iter().map(|g| self.home_group_card(g, p, cx)).collect();
        let browse = div()
            .row()
            .flex_col()
            .gap(px(SPACE_14_PX))
            .child(section_head(t("Browse settings"), t("Every page of Studio, by group"), Vec::new(), fonts.display.clone(), p))
            .child(fit.render(cards));
        div().row().flex_col().gap(px(PAGE_SECTION_GAP_PX)).child(div().row().flex_col().gap(px(BENTO_GAP_PX)).child(hero).child(bento)).child(browse).into_any_element()
    }

    /// The greeting: the wallpaper under an accent wash, the date, the
    /// theme and compositor, and the most used shortcuts.
    fn home_hero(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let fonts = mandara_ui::fonts::fonts(cx);
        let rtl = mandara_i18n::language().is_rtl();
        let thumb = cfg.wallpaper.path.clone().and_then(|path| self.wallpaper_assets(&path, cx).0);
        let now = chrono::Local::now();
        let greeting = match now.hour() {
            h if (MORNING_FROM_H..AFTERNOON_FROM_H).contains(&h) => t("Good morning"),
            h if (AFTERNOON_FROM_H..EVENING_FROM_H).contains(&h) => t("Good afternoon"),
            _ => t("Good evening"),
        };
        let theme = mandara_core::theme_entity(cx).read(cx).target().name.clone();
        let mode = if cfg.theme.mode.is_dark() { t("Dark") } else { t("Light") };
        let compositor = mandara_compositor::detected().map(|k| k.target().name().to_string()).unwrap_or_else(|| t("no compositor detected").into());
        // Legible text on the reading-start side, the wallpaper showing
        // through towards the end.
        let wash = mandara_core::oklab_gradient(if rtl { HERO_WASH_RTL_DEG } else { HERO_WASH_DEG }, p.surface_base.with_alpha(ALPHA_88), p.primary.with_alpha(ALPHA_15));
        let glass = |el: gpui::Div| el.bg(p.surface_base.with_alpha(ALPHA_55).hsla()).rounded_full();
        div()
            .relative()
            .overflow_hidden()
            .min_h(px(HERO_MIN_H_PX))
            .rounded(px(RADIUS_26_PX))
            .bg(mandara_core::oklab_gradient(HERO_GRADIENT_DEG, p.primary_container, p.tertiary.with_alpha(ALPHA_35)))
            // Sized explicitly: an image only covers a box whose size it
            // doesn't have to infer.
            .when_some(thumb, |el, thumb| el.child(img(thumb).absolute().top_0().left_0().w(px(self.page.column_w)).h_full().object_fit(gpui::ObjectFit::Cover)))
            .child(div().absolute().inset_0().bg(wash))
            .child(
                div()
                    .relative()
                    .p(px(SPACE_28_PX))
                    .row()
                    .flex_col()
                    .cross_start()
                    .gap(px(SPACE_6_PX))
                    .child(div().text_size(px(TEXT_13_PX)).font_weight(NAV_STRONG).text_color(p.primary.hsla()).child(mandara_ui::widgets::clock::long_date(&now)))
                    .child(div().font_family(fonts.display.clone()).text_size(px(HERO_GREETING_PX)).font_weight(FontWeight::SEMIBOLD).child(greeting))
                    .child(div().text_size(px(TEXT_13_PX)).text_color(p.on_surface_variant.hsla()).child(desktop_line(&theme, mode, &compositor)))
                    .child(
                        div()
                            .pt(px(SPACE_14_PX))
                            .row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_8_PX))
                            .child(button("home-themes", "droplet", t("Change theme"), true, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Themes, cx))))
                            .child(button("home-wallpaper", "image", t("Wallpaper"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Wallpaper, cx))))
                            .child(button("home-plugins", "zap", t("Plugins"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Plugins, cx))))
                            .child(
                                glass(div())
                                    .h(px(DIM_34_PX))
                                    .px(px(SPACE_12_PX))
                                    .row()
                                    .items_center()
                                    .gap(px(SPACE_6_PX))
                                    .text_size(px(TEXT_12_PX))
                                    .font_features(mandara_ui::fonts::tabular_nums())
                                    .child(icon("note", ICON_13_PX, p.on_surface_variant))
                                    .child(format!("{} {}", t("Mandara"), mandara_ui::bidi::ltr_isolate(&mandara_core::build_info(cx).version))),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Shell status: CPU (with its last minute), memory and video memory,
    /// sampled once a second while Home shows.
    fn home_status(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let (usage, history) = {
            let monitor = self.perf.read(cx);
            let history: Vec<f32> = monitor.shell.iter().skip(monitor.shell.len().saturating_sub(SPARK_BARS)).map(|u| u.cpu).collect();
            (monitor.latest(), history)
        };
        let compositor = mandara_compositor::detected().map(|k| k.target().name().to_string()).unwrap_or_else(|| t("no compositor detected").into());
        let (on, total) = cx.try_global::<PluginRegistry>().map(|r| (r.manifests().filter(|m| r.is_enabled(&m.id, &cfg.plugins)).count(), r.manifests().count())).unwrap_or_default();
        let state = match usage {
            Some(_) => badge(t("Running"), p.success_emerald),
            None => badge(t("Not running"), p.urgent_coral),
        };
        let details = div()
            .id("home-performance")
            .cursor_pointer()
            .size(px(DIM_30_PX))
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
            .child(gpui::svg().path("icons/chevron-right.svg").size(px(ICON_14_PX)).text_color(p.on_surface_variant.hsla()).when(mandara_i18n::language().is_rtl(), |el| el.with_transformation(gpui::Transformation::rotate(gpui::radians(CHEVRON_RTL_RAD)))))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Performance, cx)));
        let head = widget_head("gauge", t("Shell status"), vec![state.into_any_element(), details.into_any_element()], p);
        let metric = |label: String, value: String, tone: mandara_theme::Color| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .p(px(SPACE_12_PX))
                .rounded(px(RADIUS_16_PX))
                .bg(p.surface_container_high.with_alpha(ALPHA_60).hsla())
                .row()
                .flex_col()
                .cross_start()
                .gap(px(SPACE_4_PX))
                .child(div().row().items_center().gap(px(SPACE_6_PX)).child(div().size(px(DIM_6_PX)).rounded_full().bg(tone.hsla())).child(div().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(label)))
                .child(div().text_size(px(TEXT_20_PX)).font_weight(FontWeight::SEMIBOLD).font_features(mandara_ui::fonts::tabular_nums()).child(mandara_ui::bidi::ltr_isolate(&value)))
        };
        let body = match usage {
            Some(u) => {
                // The last minute of CPU, oldest first, padded with empty
                // slots so the bars keep their width from the first second.
                let peak = history.iter().copied().fold(CPU_SPARK_FLOOR_PERCENT, f32::max);
                let empty = SPARK_BARS.saturating_sub(history.len());
                let bars = std::iter::repeat_n(None, empty).chain(history.iter().map(|v| Some(*v))).map(|v| {
                    let frac = v.map_or(0.0, |v| (v / peak).clamp(0.0, 1.0));
                    div().flex_1().h(gpui::relative(SPARK_MIN_FRAC + (1.0 - SPARK_MIN_FRAC) * frac)).rounded_full().bg(if v.is_some() { p.primary.with_alpha(ALPHA_70).hsla() } else { p.on_surface.with_alpha(ALPHA_8).hsla() })
                });
                let chart = div()
                    .flex_1()
                    .min_h(px(SPARK_H_PX))
                    .p(px(SPACE_12_PX))
                    .rounded(px(RADIUS_16_PX))
                    .bg(p.surface_container_high.with_alpha(ALPHA_60).hsla())
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .child(div().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(t("CPU graph")))
                    .child(div().flex_1().w_full().ltr_row().items_end().gap(px(SPARK_GAP_PX)).children(bars));
                let vram = u.vram_mib.map(|v| format!("{v:.0} MB")).unwrap_or_else(|| t("n/a").into());
                div()
                    .flex_1()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_14_PX))
                    .child(
                        div()
                            .row()
                            .flex_wrap()
                            .gap(px(SPACE_10_PX))
                            .child(metric(t("CPU").into(), format!("{:.1}%", u.cpu), p.primary))
                            .child(metric(t("Memory").into(), format!("{:.0} MB", u.rss_mib), p.tertiary))
                            .child(metric(t("Video memory").into(), vram, p.secondary)),
                    )
                    .child(chart)
                    .into_any_element()
            }
            None => div().text_size(px(TEXT_12_5_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Start it with `mandara`; its CPU and memory appear here live."))).into_any_element(),
        };
        let foot = format!("{} · {}", mandara_ui::bidi::ltr_isolate(&compositor), tf("{on} of {total} plugins on", &[("on", &on), ("total", &total)]));
        widget(p).child(head).child(body).child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(foot))).into_any_element()
    }

    /// The theme: a live mock in the current palette, a light / dark flip
    /// and one-click swatches of the designed themes.
    fn home_look(&mut self, cfg: &ShellConfig, inner_w: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let fonts = mandara_ui::fonts::fonts(cx);
        let dark = cfg.theme.mode.is_dark();
        let theme = mandara_core::theme_entity(cx).read(cx).target().name.clone();
        let thumb = cfg.wallpaper.path.clone().and_then(|path| self.wallpaper_assets(&path, cx).0);
        let active = match &cfg.theme.source {
            mandara_theme::ThemeSource::Preset { preset } => Some(preset.clone()),
            _ => None,
        };
        let source = if active.is_some() { t("Designed theme") } else { t("From your wallpaper") };
        let flip = div()
            .id("home-mode")
            .cursor_pointer()
            .size(px(DIM_30_PX))
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .bg(p.surface_container_high.hsla())
            .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
            .child(icon(if dark { "sun" } else { "moon" }, ICON_14_PX, p.primary))
            .on_click(move |_: &ClickEvent, _, cx| update_config(cx, move |c| c.theme.mode = if dark { ThemeMode::Light } else { ThemeMode::Dark }));
        let head = widget_head("droplet", t("Theme"), vec![flip.into_any_element()], p);
        let mock_w = inner_w.max(0.0);
        let mock = shell_mock(p, thumb.map(|t| (t, self.wallpaper_tone.clone())), mock_w, (mock_w * LOOK_MOCK_ASPECT).floor(), RADIUS_14_PX, true);
        let gallery = self.theme_gallery(dark);
        let swatches = gallery.themes_iter().take(HOME_THEME_SWATCHES).enumerate().map(|(i, (def, tp))| {
            let on = active.as_deref() == Some(def.id.as_str());
            let id = def.id.clone();
            div()
                .id(("home-theme", i))
                .size(px(DIM_28_PX))
                .flex_none()
                .rounded_full()
                .cursor_pointer()
                .border_2()
                .border_color(if on { p.on_surface.hsla() } else { tp.surface_base.hsla() })
                .bg(mandara_core::oklab_gradient(HERO_GRADIENT_DEG, tp.primary, tp.tertiary))
                .hover(|s| s.border_color(p.on_surface.with_alpha(ALPHA_50).hsla()))
                .on_click(move |_: &ClickEvent, _, cx| apply_theme(id.clone(), cx))
        });
        let all = div()
            .id("home-all-themes")
            .cursor_pointer()
            .h(px(DIM_28_PX))
            .px(px(SPACE_10_PX))
            .rounded_full()
            .row()
            .items_center()
            .text_size(px(TEXT_12_PX))
            .text_color(p.primary.hsla())
            .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
            .child(t("All themes"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Themes, cx)));
        widget(p)
            .child(head)
            .child(mock)
            .child(
                div()
                    .row()
                    .flex_col()
                    .cross_start()
                    .gap(px(SPACE_3_PX))
                    .child(div().font_family(fonts.display.clone()).text_size(px(TEXT_17_PX)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(theme)))
                    .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(format!("{} · {source}", if dark { t("Dark") } else { t("Light") }))),
            )
            .child(div().row().flex_wrap().items_center().gap(px(SPACE_6_PX)).children(swatches).child(all))
            .into_any_element()
    }

    /// Quick settings: choices as rows, switches as Control Center tiles
    /// (the whole tile flips it).
    fn home_quick(&mut self, cfg: &ShellConfig, inner_w: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let head = widget_head("sliders", t("Quick settings"), Vec::new(), p);
        let settings: Vec<Setting> = QUICK_SETTINGS.iter().filter_map(|path| registry::by_path(path)).cloned().collect();
        let mut choices = div().row().flex_col().gap(px(SPACE_10_PX));
        let mut tiles = Vec::new();
        for s in &settings {
            if s.control == Control::Toggle {
                tiles.push(self.quick_tile(s, cfg, p, cx));
                continue;
            }
            let control = self.control(s, super::choice::Room::beside(inner_w), cfg, p, cx);
            choices = choices.child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_10_PX))
                    .child(div().row().items_center().gap(px(SPACE_8_PX)).child(icon(quick_icon(s.path), ICON_15_PX, p.on_surface_variant)).child(div().text_size(px(TEXT_13_PX)).font_weight(NAV_STRONG).child(tr(s.label))))
                    .child(control),
            );
        }
        let fit = grid::fit(inner_w, QUICK_TILE_GRID).balanced(tiles.len());
        widget(p).child(head).child(choices).child(fit.render(tiles)).into_any_element()
    }

    fn quick_tile(&mut self, s: &Setting, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let on = registry::get(cfg, s).as_bool().unwrap_or(false);
        let locked = registry::locked(s, cfg);
        let setting = s.clone();
        let (bg, chip_bg, glyph) = if on { (p.primary_container, p.primary, p.on_primary) } else { (p.surface_container_high, p.surface_container, p.on_surface_variant) };
        let state: String = match locked {
            Some(reason) => tr(reason),
            None if on => t("On").into(),
            None => t("Off").into(),
        };
        div()
            .id(s.path)
            .flex_1()
            .min_h(px(QUICK_TILE_MIN_H_PX))
            .p(px(SPACE_12_PX))
            .rounded(px(RADIUS_18_PX))
            .bg(bg.hsla())
            .row()
            .items_center()
            .gap(px(SPACE_10_PX))
            .when(locked.is_some(), |el| el.opacity(QUICK_LOCKED_OPACITY))
            .when_some(if locked.is_some() { registry::locked_toggle_click(on) } else { Some(!on) }, |el, next| {
                el.cursor_pointer().hover(|st| st.bg(bg.lighten(if p.is_dark { QUICK_HOVER_LIFT } else { -QUICK_HOVER_LIFT }).hsla())).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply(&setting, serde_json::Value::from(next), cx)))
            })
            .child(div().size(px(DIM_32_PX)).flex_none().rounded_full().bg(chip_bg.hsla()).row().items_center().justify_center().child(icon(quick_icon(s.path), ICON_15_PX, glyph)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .row()
                    .flex_col()
                    .cross_start()
                    .child(div().w_full().truncate().text_start().text_size(px(TEXT_13_PX)).font_weight(NAV_STRONG).child(tr(s.label)))
                    .child(div().w_full().truncate().text_start().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(state)),
            )
            .into_any_element()
    }

    /// Recent changes (newest first, with Undo) and the saved profiles.
    fn home_recent(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let on = super::profiles_page::plugin_on(&mandara_ui::state::config(cx).read(cx).get().plugins, cx);
        if !on {
            // Profiles & backups is off: no history is kept, so say so and
            // point at the page that offers it.
            let open = button("home-profiles", Section::Profiles.icon(), Section::Profiles.label(), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Profiles, cx)));
            return widget(p)
                .child(widget_head("clock", t("Recent changes"), Vec::new(), p))
                .child(
                    div()
                        .flex_1()
                        .row()
                        .flex_col()
                        .gap(px(SPACE_3_PX))
                        .child(div().text_size(px(TEXT_13_PX)).font_weight(NAV_STRONG).child(t("Recent changes are off")))
                        .child(div().text_size(px(TEXT_12_5_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Turn on Profiles & backups to undo edits and switch between saved setups.")))),
                )
                .child(div().row().child(open))
                .into_any_element();
        }
        let (changes, total) = super::profiles_page::recent_changes(HOME_RECENT_SHOWN, cx);
        let names = super::profiles_page::profile_names(cx);
        let undo = (total > 0).then(|| button("home-undo", "undo", t("Undo"), false, p).on_click(|_, _, cx| super::profiles_page::undo_last(cx)).into_any_element());
        let head = widget_head("clock", t("Recent changes"), undo.into_iter().collect(), p);
        let list = if changes.is_empty() {
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_3_PX))
                .child(div().text_size(px(TEXT_13_PX)).font_weight(NAV_STRONG).child(t("No changes yet")))
                .child(div().text_size(px(TEXT_12_5_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Edits you make in Studio appear here, newest first, with an Undo."))))
                .into_any_element()
        } else {
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_8_PX))
                .children(changes.into_iter().enumerate().map(|(i, (what, ago))| {
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .child(div().size(px(DIM_8_PX)).flex_none().rounded_full().bg(if i == 0 { p.primary.hsla() } else { p.on_surface.with_alpha(ALPHA_25).hsla() }))
                        .child(div().flex_1().min_w(px(0.0)).truncate().text_start().text_size(px(TEXT_12_5_PX)).child(what))
                        .child(div().flex_none().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(ago))
                }))
                .into_any_element()
        };
        let profiles = names.iter().take(HOME_PROFILES_SHOWN).enumerate().map(|(i, name)| {
            div()
                .id(("home-profile", i))
                .cursor_pointer()
                .h(px(DIM_28_PX))
                .px(px(SPACE_10_PX))
                .rounded_full()
                .row()
                .items_center()
                .gap(px(SPACE_6_PX))
                .bg(p.surface_container_high.hsla())
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
                .text_size(px(TEXT_12_PX))
                .child(icon("user", ICON_12_PX, p.primary))
                .child(name.clone())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Profiles, cx)))
        });
        let shortcut = button("home-profiles", Section::Profiles.icon(), Section::Profiles.label(), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Profiles, cx)));
        widget(p)
            .child(head)
            .child(div().flex_1().child(list))
            .child(
                div()
                    .row()
                    .flex_col()
                    .cross_start()
                    .gap(px(SPACE_8_PX))
                    .child(div().row().items_center().gap(px(SPACE_8_PX)).child(div().text_size(px(TEXT_12_PX)).font_weight(NAV_STRONG).text_color(p.on_surface_variant.hsla()).child(t("Saved profiles"))).child(badge(names.len().to_string(), p.primary).font_features(mandara_ui::fonts::tabular_nums())))
                    .child(div().row().flex_wrap().items_center().gap(px(SPACE_6_PX)).children(profiles).child(shortcut)),
            )
            .into_any_element()
    }

    /// A sidebar group: its icon, title and summary (opens its first page)
    /// and a pill per page.
    fn home_group_card(&mut self, group: NavGroup, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let first = group.sections().first().copied().unwrap_or(Section::Home);
        let links = group.sections().iter().copied().map(|section| {
            div()
                .id(("home-section", section as usize))
                .h(px(HOME_LINK_H_PX))
                .px(px(SPACE_10_PX))
                .rounded_full()
                .row()
                .items_center()
                .gap(px(SPACE_6_PX))
                .cursor_pointer()
                .bg(p.surface_container_high.with_alpha(ALPHA_70).hsla())
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
                .text_size(px(TEXT_12_PX))
                .child(icon(section.icon(), ICON_13_PX, p.on_surface_variant))
                .child(section.label())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(section, cx)))
        });
        card(p)
            .flex_1()
            .gap(px(SPACE_14_PX))
            .child(
                div()
                    .id(("home-group", group as usize))
                    .cursor_pointer()
                    .row()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(
                        div()
                            .size(px(HOME_CHIP_PX))
                            .flex_none()
                            .rounded(px(RADIUS_14_PX))
                            .bg(mandara_core::oklab_gradient(HERO_GRADIENT_DEG, p.primary_container, p.tertiary.with_alpha(ALPHA_35)))
                            .row()
                            .items_center()
                            .justify_center()
                            .child(icon(group.icon(), ICON_17_PX, p.primary)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .row()
                            .flex_col()
                            .cross_start()
                            .child(div().text_size(px(TEXT_14_5_PX)).font_weight(NAV_STRONG).child(mandara_ui::bidi::paragraph(tr(group.title()))))
                            .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(tr(group.blurb())))),
                    )
                    .child(badge(tf("{count} pages", &[("count", &group.sections().len())]), p.primary))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(first, cx))),
            )
            .child(div().row().flex_wrap().gap(px(SPACE_6_PX)).children(links))
            .into_any_element()
    }
}

/// "Mandara Corniche · Dark theme · Jay". A right-to-left line has to start
/// at the theme too: the name is set apart, or its letters would turn the
/// whole line round.
fn desktop_line(theme: &str, mode: &str, compositor: &str) -> String {
    format!("{} · {}", mandara_ui::bidi::ltr_isolate(theme), tf("{mode} theme · {compositor}", &[("mode", &mode), ("compositor", &compositor)]))
}

/// A Home widget card.
fn widget(p: &MandaraPalette) -> gpui::Div {
    div().flex_1().clip_rounded().rounded(px(RADIUS_26_PX)).bg(p.surface_container.hsla()).p(px(WIDGET_PAD_PX)).row().flex_col().gap(px(SPACE_14_PX))
}

/// A widget's title row: an icon chip, the title and controls at the end.
fn widget_head(glyph: &'static str, title: impl Into<SharedString>, trailing: Vec<AnyElement>, p: &MandaraPalette) -> AnyElement {
    div()
        .row()
        .items_center()
        .gap(px(SPACE_10_PX))
        .child(div().size(px(DIM_30_PX)).flex_none().rounded(px(RADIUS_10_PX)).bg(p.primary_container.hsla()).row().items_center().justify_center().child(icon(glyph, ICON_15_PX, p.primary)))
        .child(div().flex_1().min_w(px(0.0)).truncate().text_start().text_size(px(TEXT_14_PX)).font_weight(NAV_STRONG).child(title.into()))
        .children(trailing)
        .into_any_element()
}

/// Two widgets side by side at their widths, or stacked when narrow.
fn bento_row(split: bool, items: [(AnyElement, f32); 2]) -> AnyElement {
    let mut row = div().row().gap(px(BENTO_GAP_PX)).when(!split, |el| el.flex_col());
    for (item, w) in items {
        row = row.child(div().when(split, |el| el.w(px(w))).flex_none().min_w(px(0.0)).row().flex_col().child(item));
    }
    row.into_any_element()
}

/// The icon of a quick setting.
fn quick_icon(path: &str) -> &'static str {
    match path {
        "/theme/mode" => "moon",
        "/bar/layout" => "window",
        "/night_light/enabled" => "sunset",
        "/motion/reduce_motion" => "waves",
        "/theme/adjustments/high_contrast" => "eye",
        _ => "sliders",
    }
}

/// Tab stops a dialog walk passes at most before giving up: far more than
/// any Studio page draws.
const TAB_STOPS_MAX: usize = 1024;

/// Steps focus with `step` (which says whether focus is now inside the
/// dialog) until it is, at most `limit` times. Tab stops are a ring, so
/// from the page under a dialog this lands on the dialog's first control
/// (its last with Shift), and from a dialog's control on the next one.
fn tab_within(limit: usize, mut step: impl FnMut() -> bool) -> bool {
    (0..limit).any(|_| step())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tab in a page dialog over a ring of tab stops: page controls
    /// (`false`) around the dialog's two buttons (`true`).
    #[test]
    fn tab_reaches_a_page_dialogs_buttons_and_never_the_page() {
        let ring = [false, false, true, true, false];
        let walk = |start: usize, back: bool, presses: usize| {
            let mut at = start;
            for _ in 0..presses {
                assert!(tab_within(TAB_STOPS_MAX, || {
                    at = if back { (at + ring.len() - 1) % ring.len() } else { (at + 1) % ring.len() };
                    ring[at]
                }));
            }
            at
        };
        // From the control under the scrim to the first button, the
        // second, and round to the first again.
        assert_eq!(walk(0, false, 1), 2);
        assert_eq!(walk(0, false, 2), 3);
        assert_eq!(walk(0, false, 3), 2);
        // Shift-Tab: the last button first, then wrapping inside.
        assert_eq!(walk(0, true, 1), 3);
        assert_eq!(walk(0, true, 2), 2);
        assert_eq!(walk(0, true, 3), 3);
        // A dialog with no tab stops is never left for the page: the
        // walk gives up, and the caller puts focus back.
        let mut steps = 0;
        assert!(!tab_within(TAB_STOPS_MAX, || {
            steps += 1;
            false
        }));
        assert_eq!(steps, TAB_STOPS_MAX);
    }

    /// The sidebar's per-page counts agree with the page: a setting of a
    /// plugin that is off is neither shown nor counted (#328).
    #[test]
    fn sidebar_counts_skip_rows_of_plugins_that_are_off() {
        let mut plugins = PluginRegistry::default();
        mandara_ui::plugins::register_builtin(&mut plugins);
        let mut cfg = ShellConfig::default();
        let query = "Switch on release";
        assert!(search_hits(query, &cfg, Some(&plugins)).get(&Section::WindowSwitcher).is_some_and(|&n| n > 0));
        mandara_plugins::lifecycle::set_enabled(&mut cfg, mandara_ui::plugins::window_switcher::ID, "Window switcher", false, None).unwrap();
        assert_eq!(search_hits(query, &cfg, Some(&plugins)).get(&Section::WindowSwitcher), None);
    }

    #[test]
    fn the_desktop_line_reads_from_the_theme_in_both_directions() {
        use mandara_i18n::{with_language, Lang};
        let line = || desktop_line("Mandara Corniche", t("Dark"), "Jay");
        assert_eq!(with_language(Some(Lang::En), line), "Mandara Corniche · Dark theme · Jay");
        assert_eq!(with_language(Some(Lang::Ar), line), "\u{2066}Mandara Corniche\u{2069} · الوضع: داكن · \u{200f}\u{200e}Jay");
    }

    fn page(plugin: &str, id: &str) -> StudioPage {
        StudioPage { plugin: plugin.to_string().into(), plugin_name: "Moon Phase".into(), id: id.to_string().into(), icon: "moon", title: "Sky".into() }
    }

    /// The keyboard walk reaches plugins' pages where the sidebar lists
    /// them (after Extend's own pages) and moves on from them in order.
    #[test]
    fn the_keyboard_walk_includes_plugin_pages_after_extend() {
        let pages = [page("moon-phase", "sky"), page("moon-phase", "stars")];
        let order = nav_stops(&pages);
        assert_eq!(order.len(), registry::nav_order().count() + pages.len());
        let last_extend = *NavGroup::Extend.sections().last().unwrap();
        let at = order.iter().position(|s| *s == NavStop::Section(last_extend)).unwrap();
        assert_eq!(order[at + 1], NavStop::Page("moon-phase".into(), "sky".into()));
        assert_eq!(order[at + 2], NavStop::Page("moon-phase".into(), "stars".into()));
        assert_eq!(order[at + 3], NavStop::Section(NavGroup::Mandara.sections()[0]), "then on to the next group");
        assert_eq!(nav_stops(&[]).iter().filter_map(|s| match s { NavStop::Section(s) => Some(*s), NavStop::Page(..) => None }).collect::<Vec<_>>(), registry::nav_order().collect::<Vec<_>>());
    }

    /// Plugin page rows are counted from where Studio is now: leaving the
    /// one page a collapsed Extend showed leaves no row behind, so the
    /// scroll target below it doesn't shift by a stale row.
    #[test]
    fn plugin_rows_follow_the_current_page_and_group() {
        let pages = [page("moon-phase", "sky"), page("moon-phase", "stars")];
        let on = ("moon-phase".to_string(), "stars".to_string());
        assert_eq!(plugin_rows(&pages, Some(&on), false, false), 1, "a collapsed group shows the page on screen");
        assert_eq!(plugin_rows(&pages, None, false, false), 0, "and nothing once you leave it");
        assert_eq!(plugin_rows(&pages, None, true, false), 2);
        assert_eq!(plugin_rows(&pages, Some(&on), true, true), 0, "never while searching");
    }

    /// The scroll target is counted as the sidebar draws: in the rail every
    /// group lists its rows whole (a collapsed Extend included, with its
    /// plugin pages), and so does a search.
    #[test]
    fn row_indices_follow_the_rail_and_search_like_the_sidebar() {
        let pages = [page("moon-phase", "sky"), page("moon-phase", "stars")];
        let extend_collapsed = |g: NavGroup| g == NavGroup::Extend;
        let last = *NavGroup::Mandara.sections().last().unwrap();
        let end = NavStop::Section(last);
        let now = |rail, searching| NavNow { section: Section::Home, plugin_page: None, rail, searching };
        // Every row the sidebar draws before the last page, as it draws them.
        let drawn = |rail: bool, searching: bool| {
            let mut rows = 3;
            for g in NavGroup::ALL {
                let open = group_open(extend_collapsed(g), rail, searching);
                rows += 1 + if open { g.sections().len() } else { 0 };
                if g == NavGroup::Extend {
                    rows += pages.iter().filter(|p| plugin_row_shown(p, None, open, searching)).count();
                }
            }
            rows - 1
        };
        for (rail, searching) in [(true, false), (false, false), (false, true)] {
            assert_eq!(nav_row(&end, &pages, &now(rail, searching), extend_collapsed), drawn(rail, searching), "rail {rail}, searching {searching}");
        }
        assert_eq!(nav_row(&end, &pages, &now(true, false), extend_collapsed), nav_row(&end, &pages, &now(false, false), extend_collapsed) + NavGroup::Extend.sections().len() + pages.len(), "the rail lists a collapsed Extend whole");
        let stars = NavStop::Page("moon-phase".into(), "stars".into());
        assert_eq!(nav_row(&stars, &pages, &now(true, false), extend_collapsed), nav_row(&NavStop::Page("moon-phase".into(), "sky".into()), &pages, &now(true, false), extend_collapsed) + 1);
    }

    /// Two plugin pages never share a row id, whatever `-` their ids hold.
    #[test]
    fn plugin_row_ids_are_unambiguous() {
        assert_ne!(plugin_row_id("a-b", "c"), plugin_row_id("a", "b-c"));
        assert_eq!(plugin_row_id("moon-phase", "sky"), plugin_row_id("moon-phase", "sky"));
    }

    /// A plugin page can't take the name of a page or group of Studio's:
    /// the plugins' list of reserved names covers the sidebar.
    #[test]
    fn plugin_pages_cannot_take_a_studio_page_name() {
        use mandara_plugins::extension::{RESERVED_PAGE_TITLES, check_page_title};
        for name in Section::ALL.iter().map(|s| s.title()).chain(NavGroup::ALL.iter().map(|g| g.title())) {
            assert!(RESERVED_PAGE_TITLES.contains(&name), "`{name}` must be reserved for Studio");
            assert!(check_page_title(&name.to_uppercase()).is_err());
        }
    }

    /// Every way to a Studio page leaves a plugin's page: the section is
    /// assigned only in `set_section` (which leaves it first), so a deep
    /// link can't leave a plugin page on screen under another page's name.
    #[test]
    fn the_section_changes_only_through_the_helper_that_leaves_plugin_pages() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![root.join("app.rs")];
        files.extend(std::fs::read_dir(root.join("app")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "rs")));
        // Spelled in two parts so this test doesn't find itself.
        let needle = [".section", " = "].concat();
        let mut assignments = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                if code.contains(&needle) {
                    assignments.push(format!("{}:{}", file.file_name().unwrap().to_string_lossy(), n + 1));
                }
            }
        }
        assert_eq!(assignments.len(), 1, "only set_section assigns the section: {assignments:?}");
        let app = std::fs::read_to_string(root.join("app.rs")).unwrap();
        let helper = &app[app.find("pub(crate) fn set_section").unwrap()..];
        let body = &helper[..helper.find("\n    }\n").unwrap()];
        assert!(body.contains("self.leave_plugin_page();") && body.contains(&format!("self{needle}section;")));
    }

    /// A text cut to its lines says so with "…": every clamp in Studio goes
    /// through `Bidi::clamp_text`, which adds it.
    #[test]
    fn text_cut_to_its_lines_always_ends_with_an_ellipsis() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let plain = text.lines().enumerate().filter(|(_, line)| line.contains(concat!(".line_", "clamp(")));
                    found.extend(plain.map(|(n, _)| format!("{}:{}", path.file_name().unwrap().to_string_lossy(), n + 1)));
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "clamped without an ellipsis: {found:?}");
    }
}
