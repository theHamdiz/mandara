//! Underlined page tabs with native activation and scoped arrow navigation.

use gpui::{AnyElement, ClickEvent, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::glass;
use mandara_ui::hstrip::HStrip;
use mandara_ui::icons::icon;

use crate::tokens::*;
use std::rc::Rc;

/// The active page tab has a two-pixel underline in every Studio page.
const TAB_UNDERLINE_PX: f32 = 2.0;
/// A tab's height and its icon's in Material.
const MATERIAL_TAB_H_PX: f32 = 48.0;
const MATERIAL_ICON_PX: f32 = 20.0;

/// How tall a tab is; the bar adds the hairline under it.
fn tab_h() -> f32 {
    mandara_ui::m3::or(DIM_36_PX, MATERIAL_TAB_H_PX)
}

/// Keys a bar's focus and scrolling beside its tabs, which are keyed by place.
const STATE_KEY: usize = usize::MAX;

/// The page whose tab bar has this element id, when third-party plugins may
/// add tabs to it ([`mandara_plugins::extension::STUDIO_TAB_PAGES`]).
fn plugin_page(id: &str) -> Option<&'static str> {
    match id {
        "themes-tabs" => Some("themes"),
        "bars-tabs" => Some("bars"),
        "desktop-tabs" => Some("desktop"),
        "wallpaper-tabs" => Some("wallpaper"),
        _ => None,
    }
}

/// The plugin tab chosen on each page: `(plugin id, tab id)`. Choosing a
/// built-in tab clears it; it is forgotten when the plugin's tab goes.
#[derive(Default)]
struct PluginTabChoice(std::collections::HashMap<&'static str, (String, String)>);
impl gpui::Global for PluginTabChoice {}

pub(super) fn choose_plugin_tab(page: &'static str, choice: Option<(String, String)>, cx: &mut gpui::App) {
    let map = &mut cx.default_global::<PluginTabChoice>().0;
    match choice {
        Some(c) => map.insert(page, c),
        None => map.remove(page),
    };
}

/// The plugin tab shown on `page`, if one is chosen and still offered.
/// A choice whose tab went (its plugin was disabled or removed) is
/// forgotten, so the page doesn't jump to it if the plugin comes back.
fn chosen_plugin_tab(page: &'static str, cx: &mut gpui::App) -> Option<(String, String)> {
    let chosen = cx.try_global::<PluginTabChoice>()?.0.get(page)?.clone();
    let offered = mandara_ui::plugins::external::studio_tabs(page, cx).iter().any(|(plugin, _, tab)| *plugin == chosen.0 && tab.id == chosen.1);
    if !offered {
        choose_plugin_tab(page, None, cx);
    }
    offered.then_some(chosen)
}

/// The chosen plugin tab's body for the tab bar `id`, drawn in place of the
/// page's own tab: an attribution line (it is a third-party plugin's
/// content) above the plugin's view. `None` when no plugin tab is chosen.
pub(super) fn plugin_body(id: &'static str, width: f32, p: &MandaraPalette, window: &mut Window, cx: &mut gpui::App) -> Option<AnyElement> {
    let page = plugin_page(id)?;
    let (plugin, tab) = chosen_plugin_tab(page, cx)?;
    let name = mandara_ui::plugins::external::studio_tabs(page, cx).into_iter().find(|(id, _, _)| *id == plugin).map(|(_, name, _)| name).unwrap_or_else(|| plugin.clone());
    let by = div()
        .row()
        .items_center()
        .gap(px(SPACE_6_PX))
        .text_size(px(TEXT_12_PX))
        .text_color(p.on_surface_variant.hsla())
        .child(icon("plug", ICON_12_PX, p.on_surface_variant))
        .child(mandara_i18n::tf("Added by the {plugin} plugin", &[("plugin", &name)]));
    let body = mandara_ui::plugins::external::studio_tab_view(&plugin, &tab, width, p, window, cx);
    Some(div().row().flex_col().gap(px(SPACE_14_PX)).child(by).child(body).into_any_element())
}

/// Supplies stable identity and display text without tying tabs to one page.
pub(super) trait PageTab: Copy + Eq + 'static {
    /// Stable element identifier, unique within the tab bar.
    fn slug(self) -> &'static str;
    /// Visible text, already translated into the current interface language.
    fn label(self) -> &'static str;
    /// Name in the shell's shared icon set.
    fn icon(self) -> &'static str;
}

/// The data-driven tabs of the Desktop and System groups' pages.
impl PageTab for &'static crate::registry::section_tabs::SectionTab {
    fn slug(self) -> &'static str {
        self.slug
    }
    fn label(self) -> &'static str {
        mandara_i18n::t(self.title)
    }
    fn icon(self) -> &'static str {
        self.icon
    }
}

/// The number beside a tab's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TabCount {
    pub n: usize,
    /// It asks for something (updates to install), in the warning colour.
    pub alert: bool,
}

impl TabCount {
    /// How many things the tab holds.
    pub(super) const fn of(n: usize) -> Self {
        Self { n, alert: false }
    }

    /// Things waiting for the person; nothing while there are none.
    pub(super) fn waiting(n: usize) -> Option<Self> {
        (n > 0).then_some(Self { n, alert: true })
    }
}

/// A tab as it is drawn: the page's own and a plugin's look the same.
struct Face {
    icon: &'static str,
    label: SharedString,
    count: Option<TabCount>,
    on: bool,
}

/// The chosen tab's glass stands a little inside the tab.
const TAB_GLASS_Y_PX: f32 = 4.0;
const TAB_GLASS_RADIUS_PX: f32 = (DIM_36_PX - 2.0 * TAB_GLASS_Y_PX) / 2.0;

/// A tab, named to assistive technology with its count, without its handlers.
/// `under` is the glass below all of them, held by the first: the strip
/// scrolls to its children by their place.
fn tab_element(id: &'static str, at: usize, face: Face, under: Option<glass::Under>, focus: &FocusHandle, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let on = face.on;
    let glassy = mandara_ui::style::glass_controls();
    let material = mandara_ui::m3::on();
    let ink = if material { p.primary } else { p.on_surface };
    div()
        .id((id, at))
        .role(gpui::Role::Tab)
        .aria_selected(on)
        .relative().flex_none().h(px(tab_h())).px(px(mandara_ui::m3::or(SPACE_10_PX, SPACE_16_PX)))
        .row().items_center().gap(px(mandara_ui::m3::or(SPACE_6_PX, SPACE_8_PX))).cursor_pointer().track_focus(focus).tab_index(0)
        .map(|el| if material { mandara_ui::m3::set(el, mandara_ui::m3::TITLE_SMALL) } else { el.text_size(px(TEXT_13_PX)) })
        // A fill would hide the chosen tab's glass: that one shows a ring.
        .map(|el| if on && glassy {
            super::keyboard::key_target(el.rounded(px(TAB_GLASS_RADIUS_PX)), p)
        } else {
            el.focus(|style| style.bg(p.surface_container_high.hsla()).text_color(p.on_surface.hsla()))
        })
        .when(on, |el| el.text_color(ink.hsla()))
        .when(on && !material, |el| el.font_weight(FontWeight::SEMIBOLD))
        .when(material, |el| el.hover(|style| style.bg(ink.with_alpha(mandara_ui::m3::HOVER).hsla())))
        .when(!on, |el| el.text_color(p.on_surface_variant.hsla()))
        .when(!on && !material, |el| el.hover(|style| style.text_color(p.on_surface.hsla())))
        .children(under)
        .child(icon(face.icon, mandara_ui::m3::or(ICON_14_PX, MATERIAL_ICON_PX), if on { p.primary } else { p.on_surface_variant }))
        .child(face.label)
        .children(face.count.map(|count| count_badge(count, on, p)))
        .when(on && glassy, |el| el.child(div().absolute().left_0().right_0().top(px(TAB_GLASS_Y_PX)).bottom(px(TAB_GLASS_Y_PX)).child(glass::Chosen(at))))
        // (Material's bar is as wide as the content, and slides: `under` draws it.)
        .when(on && material, |el| el.child(div().absolute().top_0().bottom_0().left(px(SPACE_16_PX)).right(px(SPACE_16_PX)).child(glass::Chosen(at))))
        .when(on && !glassy && !material, |el| el.child(div().absolute().bottom_0().left(px(SPACE_8_PX)).right(px(SPACE_8_PX)).h(px(TAB_UNDERLINE_PX)).rounded_full().bg(p.primary.hsla())))
}

/// The counter beside a tab's name: even digits in a quiet pill, wide enough
/// for one that a second digit doesn't move much.
fn count_badge(count: TabCount, on: bool, p: &MandaraPalette) -> gpui::Div {
    let ink = match (count.alert, on) {
        (true, _) => p.warning_amber,
        (false, true) => p.on_surface,
        (false, false) => p.on_surface_variant,
    };
    div()
        .flex_none()
        .min_w(px(DIM_18_PX))
        .h(px(DIM_18_PX))
        .px(px(SPACE_5_PX))
        .rounded_full()
        .row()
        .items_center()
        .justify_center()
        .bg(ink.with_alpha(ALPHA_12).hsla())
        .text_color(ink.hsla())
        .text_size(px(TEXT_11_PX))
        .font_weight(FontWeight::MEDIUM)
        .font_features(mandara_ui::fonts::tabular_nums())
        .child(count.n.to_string())
}

/// How the user chose a tab. Arrow / Home / End only move selection and keep
/// focus on the tab bar; click, Enter and Space may run open side effects
/// (for example focusing an editor inside the tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabActivation {
    /// Keyboard arrows, Home or End: switch the tab; leave focus on the bar.
    Navigate,
    /// Click, Enter or Space: switch and run the tab's open side effects.
    Activate,
}

/// Resolves horizontal arrows in reading order, wrapping at either end.
/// Home and End select array endpoints; activation and unrelated keys stay
/// with GPUI. A nonempty list requires `at < count`.
fn arrow_target(at: usize, count: usize, key: &str, rtl: bool) -> Option<usize> {
    if count == 0 { return None; }
    match key {
        "left" | "right" => {
            let forward = (key == "right") != rtl;
            Some(if forward { (at + 1) % count } else { (at + count - 1) % count })
        }
        "home" => Some(0), "end" => Some(count - 1), _ => None,
    }
}

struct TabState {
    strip: HStrip,
    focus: Vec<FocusHandle>,
    last_focus: Option<usize>,
    last_selection: Option<&'static str>,
    /// The plugin's tab open in place of the page's own, `(plugin, tab)`.
    last_plugin: Option<(String, String)>,
    /// The window's width and the strip's scroll range when the selection was
    /// last brought into view.
    last_room: (Pixels, Pixels),
}

impl TabState {
    /// Returns a reveal target only when the selection or its room
    /// changes (a window often opens at another size than it ends up with).
    /// Repeated renders leave manual scrolling alone, even if selection is
    /// outside the viewport.
    ///
    /// `plugin` is the plugin's tab open instead of `current`, with its place
    /// in the strip.
    fn selected_target<T: PageTab>(&mut self, tabs: &[T], current: T, plugin: Option<(usize, &(String, String))>, room: (Pixels, Pixels)) -> Option<usize> {
        let chosen = plugin.map(|(_, choice)| choice);
        if self.last_selection == Some(current.slug()) && self.last_plugin.as_ref() == chosen && self.last_room == room { return None; }
        self.last_selection = Some(current.slug());
        self.last_plugin = chosen.cloned();
        self.last_room = room;
        plugin.map(|(at, _)| at).or_else(|| tabs.iter().position(|tab| *tab == current))
    }
}

/// Renders focusable tabs with arrow selection and scrolling to the focused tab.
/// Keep `id` stable and distinct from other tab bars in the window so their
/// focus and scroll state remain separate. `select` owns the page transition
/// and receives [`TabActivation`] so open side effects (focusing an editor)
/// run only on click, Enter or Space — never on arrow navigation.
/// A guarded frame callback retries scrolling after the initial layout,
/// without retaining the view or scheduling frames after state settles.
pub(super) fn bar<V: 'static, T: PageTab>(
    id: &'static str,
    tabs: &[T],
    current: T,
    p: &MandaraPalette,
    select: fn(&mut V, T, TabActivation, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    bar_with_counts(id, tabs, current, |_| None, p, select, window, cx)
}

/// [`bar`] with a counter badge beside the tabs `count` has a number for.
/// Give it only numbers already at hand: it is asked on every frame, and a
/// tab must not load its content to be counted.
pub(super) fn bar_with_counts<V: 'static, T: PageTab>(
    id: &'static str,
    tabs: &[T],
    current: T,
    count: impl Fn(T) -> Option<TabCount>,
    p: &MandaraPalette,
    select: fn(&mut V, T, TabActivation, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    // Plugin tabs follow the page's own and share its keyboard navigation.
    let page = plugin_page(id);
    let plugin_tabs = page.map(|page| mandara_ui::plugins::external::studio_tabs(page, cx)).unwrap_or_default();
    let total = tabs.len() + plugin_tabs.len();
    let plugin_chosen = page.and_then(|page| chosen_plugin_tab(page, cx));
    let plugin_place = plugin_chosen.as_ref().and_then(|choice| {
        let at = plugin_tabs.iter().position(|(plugin, _, tab)| *plugin == choice.0 && tab.id == choice.1)?;
        Some((tabs.len() + at, choice))
    });
    let state = window.use_keyed_state((id, STATE_KEY), cx, |_, _| TabState { strip: HStrip::new(), focus: Vec::new(), last_focus: None, last_selection: None, last_plugin: None, last_room: Default::default() });
    let (strip, focus, reveal, focused) = state.update(cx, |state, cx| {
        state.focus.resize_with(total, || cx.focus_handle().tab_index(0).tab_stop(true));
        let mut reveal = state.selected_target(tabs, current, plugin_place, (window.viewport_size().width, state.strip.scroll.max_offset().x));
        let focused = state.focus.iter().position(|handle| handle.is_focused(window));
        if focused != state.last_focus {
            if focused.is_some() { reveal = focused; }
            state.last_focus = focused;
        }
        if let Some(index) = reveal { state.strip.reveal(index); }
        (state.strip.clone(), state.focus.clone(), reveal, focused)
    });
    if let Some(index) = reveal {
        let state = state.downgrade();
        let view = cx.entity().downgrade();
        let plugin = plugin_chosen.clone();
        // The first prepaint initializes the scroll viewport. Retry once after
        // that layout, provided navigation has not moved to another tab.
        window.on_next_frame(move |_, cx| {
            let Some(state) = state.upgrade() else { return; };
            {
                let state = state.read(cx);
                if state.last_selection != Some(current.slug()) || state.last_plugin != plugin || state.last_focus != focused { return; }
                state.strip.reveal(index);
            }
            let _ = view.update(cx, |_, cx| cx.notify());
        });
    }
    let mut row = strip.row(id).border_b_1().border_color(if mandara_ui::m3::on() { mandara_ui::m3::Roles::of(p).outline_variant } else { p.outline.with_alpha(ALPHA_35) }.hsla());
    let choices: Rc<[T]> = Rc::from(tabs);
    let plugin_choices: Rc<[(String, String)]> = plugin_tabs.iter().map(|(plugin, _, tab)| (plugin.clone(), tab.id.clone())).collect();
    // Selects tab `at` of all of them: the page's own first, then plugins'.
    let pick = {
        let (choices, plugin_choices) = (choices.clone(), plugin_choices.clone());
        let strip = strip.clone();
        Rc::new(move |view: &mut V, at: usize, how: TabActivation, window: &mut Window, cx: &mut Context<V>| match choices.get(at) {
            // The click that ends a drag along the tabs chooses none.
            _ if strip.dragged() => {}
            Some(&tab) => {
                if let Some(page) = page {
                    choose_plugin_tab(page, None, cx);
                }
                select(view, tab, how, window, cx);
            }
            None => {
                if let (Some(page), Some(choice)) = (page, plugin_choices.get(at - choices.len())) {
                    choose_plugin_tab(page, Some(choice.clone()), cx);
                    cx.notify();
                }
            }
        })
    };
    // ← → (in reading order), Home and End move between all the tabs.
    let arrows = move |at: usize, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<V>| -> Option<usize> {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.shift { return None; }
        let next = arrow_target(at, total, &event.keystroke.key, mandara_i18n::language().is_rtl())?;
        if next > at { for _ in at..next { window.focus_next(cx); } }
        else { for _ in next..at { window.focus_prev(cx); } }
        Some(next)
    };
    let (mut under, over) = match mandara_ui::m3::on() {
        true => (Some(glass::underline(glass::mark_id(id), p.primary.hsla(), px(mandara_ui::m3::BAR))), None),
        false => glass::mark(|| glass::mark_id(id), Some(TAB_GLASS_RADIUS_PX), || glass::mark_fill(p)).unzip(),
    };
    for (at, &tab) in tabs.iter().enumerate() {
        let on = tab == current && plugin_chosen.is_none();
        let (pick, pick_key) = (pick.clone(), pick.clone());
        let face = Face { icon: tab.icon(), label: tab.label().into(), count: count(tab), on };
        row = row.child(tab_element(id, at, face, under.take(), &focus[at], p)
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| pick(view, at, TabActivation::Activate, window, cx)))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                let (next, how) = match event.keystroke.key.as_str() {
                    "enter" | "space" => (Some(at), TabActivation::Activate),
                    _ => (arrows(at, event, window, cx), TabActivation::Navigate),
                };
                let Some(next) = next else { return };
                pick_key(view, next, how, window, cx);
                cx.stop_propagation();
            })));
    }
    // Tabs third-party plugins add, after the page's own (Enter or Space
    // chooses one, like a click).
    for (k, (plugin, _, tab)) in plugin_tabs.into_iter().enumerate() {
        let at = choices.len() + k;
        let on = plugin_chosen.as_ref().is_some_and(|(p, t)| *p == plugin && *t == tab.id);
        let icon_name = mandara_ui::icons::ICON_NAMES.iter().find(|x| **x == tab.icon).copied().unwrap_or("plug");
        let (pick, pick_key) = (pick.clone(), pick.clone());
        let face = Face { icon: icon_name, label: tab.title.clone().into(), count: None, on };
        row = row.child(tab_element(id, at, face, under.take(), &focus[at], p)
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| pick(view, at, TabActivation::Activate, window, cx)))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                let (next, how) = match event.keystroke.key.as_str() {
                    "enter" | "space" => (Some(at), TabActivation::Activate),
                    _ => (arrows(at, event, window, cx), TabActivation::Navigate),
                };
                if let Some(next) = next {
                    pick_key(view, next, how, window, cx);
                    cx.stop_propagation();
                }
            })));
    }
    row = row.children(over);
    strip.with_chevrons(id, row, tab_h() + 1.0, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_and_changed_selection_are_revealed_without_resetting_manual_scroll() {
        use crate::registry::bars::BarsTab;
        let tabs = BarsTab::ALL;
        let mut state = TabState { strip: HStrip::new(), focus: Vec::new(), last_focus: None, last_selection: None, last_plugin: None, last_room: Default::default() };
        assert_eq!(state.selected_target(&tabs, BarsTab::Edges, None, (px(800.0), px(90.0))), Some(7));
        assert_eq!(state.selected_target(&tabs, BarsTab::Edges, None, (px(800.0), px(90.0))), None);
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, None, (px(800.0), px(90.0))), Some(0));
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, None, (px(800.0), px(90.0))), None);
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, None, (px(480.0), px(90.0))), Some(0), "a window that changed its width shows the tab again");
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, None, (px(480.0), px(410.0))), Some(0), "and once more when the tabs were laid out for it");
        let weather = ("weather".to_owned(), "maps".to_owned());
        let plugin = Some((9, &weather));
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, plugin, (px(480.0), px(410.0))), Some(9), "a plugin's tab opened");
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, plugin, (px(480.0), px(410.0))), None);
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, plugin, (px(700.0), px(190.0))), Some(9), "it stays in view when the window changes, not the tab behind it");
        assert_eq!(state.selected_target(&tabs, BarsTab::Items, None, (px(700.0), px(190.0))), Some(0), "back to the page's own tab");
    }

    #[test]
    fn arrow_navigation_wraps_in_reading_order_without_handling_activation() {
        assert_eq!(arrow_target(0, 5, "left", false), Some(4));
        assert_eq!(arrow_target(4, 5, "right", false), Some(0));
        assert_eq!(arrow_target(0, 5, "right", true), Some(4));
        assert_eq!(arrow_target(4, 5, "left", true), Some(0));
        assert_eq!(arrow_target(2, 5, "home", true), Some(0));
        assert_eq!(arrow_target(2, 5, "end", false), Some(4));
        for key in ["enter", "space", "tab", "up", "escape"] { assert_eq!(arrow_target(0, 5, key, false), None); }
        assert_eq!(arrow_target(0, 0, "left", false), None);
    }

    #[test]
    fn activate_and_navigate_are_distinct_selection_paths() {
        assert_ne!(TabActivation::Activate, TabActivation::Navigate);
    }
}
