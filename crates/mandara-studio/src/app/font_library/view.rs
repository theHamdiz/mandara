//! How the font library looks: the toolbar, the list, the pane beside it
//! and the bar under it.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, ContentMask, Context, Entity, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ListSizingBehavior, ParentElement, Pixels, Render, Role, ScrollHandle, ScrollStrategy, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Toggled, UniformListScrollHandle, Window, canvas, div, point, prelude::FluentBuilder as _, px, size, uniform_list,
};
use mandara_core::ToGpui as _;
use mandara_i18n::{Lang, t, tf, tk, tn, tr};
use mandara_services::font_library::catalog::{FontFile, SourceMeta};
use mandara_services::font_library::preview::Look;
use mandara_services::font_library::{Category, Env, FamilyRef, JobState, Key, Sort, State, Work, source, store};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};
use mandara_ui::icons::icon;
use mandara_ui::scrollbar::ScrollbarState;
use mandara_ui::widgets::system::format_bytes;

use super::super::popover::{self, Anchor, Appear};
use super::super::store_page::{ButtonSize, Tone, pill};
use super::super::{compositor_page, contributors, grouped, keyboard};
use super::{FontLibrary, Menu, OpenMenu, Page, Pane, Part, Preview, Removal, installs};
use crate::tokens::*;

/// A row of the list, and the letters and height of its picture.
pub(super) const ROW_H_PX: f32 = DIM_76_PX;
pub(super) const PREVIEW_H_PX: f32 = DIM_34_PX;
const PREVIEW_PX: f32 = 23.0;
const PREVIEW_MAX_W_PX: f32 = DIM_420_PX;
/// From this width the pane sits beside the list.
const SPLIT_FROM_PX: f32 = 780.0;
/// From this width the toolbar's pictures have their names beside them.
const NAMES_FROM_PX: f32 = 960.0;
/// The fade over text that goes on below the pane's edge.
const PANE_FADE_PX: f32 = SPACE_24_PX;
const FADE_DOWN_DEG: f32 = 180.0;
/// About what fits one line of the details pane.
const FACT_LINE_CHARS: usize = 40;
/// The row the pointer rests on.
const ROW_GROUP: &str = "font-row";
const PANE_W_PX: f32 = DIM_320_PX;
/// The room Page Up / Down moves by before the list was laid out.
const PAGE_ROWS: usize = 6;
const MENU_W_PX: f32 = DIM_240_PX;
const MENU_ITEM_H_PX: f32 = DIM_32_PX;
const MENU_MAX_H_PX: f32 = DIM_320_PX;
/// Height of the toolbar's controls, the search field's.
pub(super) const CONTROL_PX: f32 = DIM_32_PX;
const CHECK_PX: f32 = DIM_18_PX;
const PROGRESS_H_PX: f32 = SPACE_4_PX;
const DAY: u64 = Duration::from_secs(24 * 60 * 60).as_secs();
/// Failures named in the bar; the others are counted.
const FAILURES_SHOWN: usize = 3;
/// Digits of a revision that tell it apart.
const REVISION_DIGITS: usize = 7;

pub(super) fn category_label(category: Category) -> &'static str {
    match category {
        Category::Sans => t("Sans serif"),
        Category::Serif => t("Serif"),
        Category::Display => t("Headlines"),
        Category::Handwriting => t("Handwriting"),
        Category::Monospace => t("Monospace"),
    }
}

fn sort_label(sort: Sort) -> &'static str {
    match sort {
        Sort::Name => t("Name"),
        Sort::Styles => t("Most styles"),
        Sort::Size => t("Smallest download"),
    }
}

fn weight_label(weight: u16) -> &'static str {
    match weight {
        0..=149 => t("Thin"),
        150..=249 => t("Extra light"),
        250..=349 => t("Light"),
        350..=449 => t("Regular"),
        450..=549 => t("Medium"),
        550..=649 => t("Semibold"),
        650..=749 => t("Bold"),
        750..=849 => t("Extra bold"),
        _ => t("Black"),
    }
}

/// Between the parts of a list: neutral in either reading direction.
const SEPARATOR: &str = " · ";

/// The scripts offered in the menu: the ones in everyday use, by the English
/// names the lists give them. The lists know some 130 more, mostly ancient
/// ones with a single font, which is named after its script and so found by
/// searching for it.
const SCRIPT_NAMES: [&str; 39] = [
    tk("Arabic"),
    tk("Latin"),
    tk("Cyrillic"),
    tk("Greek"),
    tk("Hebrew"),
    tk("Devanagari"),
    tk("Bangla"),
    tk("Gujarati"),
    tk("Gurmukhi"),
    tk("Kannada"),
    tk("Malayalam"),
    tk("Tamil"),
    tk("Telugu"),
    tk("Odia"),
    tk("Sinhala"),
    tk("Thai"),
    tk("Lao"),
    tk("Khmer"),
    tk("Myanmar"),
    tk("Tibetan"),
    tk("Georgian"),
    tk("Armenian"),
    tk("Ethiopic"),
    tk("Syriac"),
    tk("Thaana"),
    tk("Mongolian"),
    tk("Javanese"),
    tk("Balinese"),
    tk("Sundanese"),
    tk("Tifinagh"),
    tk("N’Ko"),
    tk("Cherokee"),
    tk("Simplified Han"),
    tk("Traditional Han"),
    tk("Japanese"),
    tk("Korean"),
    tk("Symbols"),
    tk("Mathematical Notation"),
    tk("Emoji"),
];

pub(super) fn known_script(name: &str) -> bool {
    SCRIPT_NAMES.contains(&name)
}

/// The styles of a family in a line: "Regular · Bold · Italic".
fn styles(files: &[FontFile]) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut files: Vec<&FontFile> = files.iter().collect();
    files.sort_by_key(|f| (f.italic, f.weight));
    for file in files {
        // A variable file holds every weight; its axes are listed apart.
        let weight = if file.axes.is_empty() { weight_label(file.weight) } else { t("Variable") };
        let name = match file.italic {
            false => weight.to_string(),
            true if weight == t("Regular") => t("Italic").to_string(),
            true => tf("{weight} italic", &[("weight", &weight)]),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(SEPARATOR)
}

pub(super) fn count_styles(count: usize) -> String {
    tn("1 style", "{count} styles", count, &[("count", &count)])
}

fn count_families(count: usize) -> String {
    tn("1 family", "{count} families", count, &[("count", &count)])
}

/// The fonts that failed and why, a line each; the rest is counted.
fn failures(failed: &[(Arc<Key>, Arc<str>)]) -> String {
    let mut lines: Vec<String> = failed.iter().take(FAILURES_SHOWN).map(|(key, reason)| tf("{name}: {reason}", &[("name", &key.family), ("reason", &tr(reason))])).collect();
    if let more @ 1.. = failed.len().saturating_sub(FAILURES_SHOWN) {
        lines.push(tf("…and {count} more", &[("count", &more)]));
    }
    lines.join("\n")
}

/// "Weight 100–900 · Width 75–125".
fn axes(files: &[FontFile]) -> String {
    let mut out: Vec<String> = Vec::new();
    for axis in files.iter().flat_map(|f| &f.axes) {
        let name = match axis.tag.as_str() {
            "wght" => t("Weight"),
            "wdth" => t("Width"),
            "opsz" => t("Optical size"),
            "slnt" => t("Slant"),
            "ital" => t("Italic"),
            tag => tag,
        };
        // Isolated: the range reads left to right in Arabic too.
        let line = format!("{name} \u{2066}{}–{}\u{2069}", axis.min, axis.max);
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out.join(SEPARATOR)
}

fn updated(meta: &SourceMeta) -> String {
    match source::age(meta.fetched_at).as_secs() / DAY {
        0 => t("Updated today").into(),
        days => tn("Updated yesterday", "Updated {count} days ago", days as usize, &[("count", &days)]),
    }
}

/// Draws one part of the page.
type Draw = fn(&mut FontLibrary, &MandaraPalette, &mut Context<FontLibrary>) -> AnyElement;

/// A part of the page as a view of its own: what it drew is used again
/// until the page says it changed. A kept view can't be asked how high it
/// is, so it remembers what it needed the last time.
pub(super) struct Piece {
    page: Page,
    draw: Draw,
    /// In the language it was measured in; `None` before it is measured.
    height: Option<(Pixels, Lang)>,
}

impl Piece {
    pub(super) fn new(page: Page, draw: Draw, cx: &mut Context<Self>) -> Self {
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        Self { page, draw, height: None }
    }

    /// Has it drawn again, however high it is then.
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.height = None;
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn height(&self) -> Option<Pixels> {
        self.height.map(|(height, _)| height)
    }

    pub(super) fn forget_height(&mut self) {
        self.height = None;
    }

    fn measured(&mut self, height: Pixels, cx: &mut Context<Self>) {
        let before = self.height.replace((height, mandara_i18n::language()));
        // It was given the height of before (the fonts changed, say): the
        // next frame has it right.
        if before.is_some_and(|(before, _)| before != height) {
            let page = self.page.clone();
            cx.defer(move |cx| {
                let _ = page.update(cx, |_, cx| cx.notify());
            });
        }
    }
}

impl Render for Piece {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = mandara_core::frame_palette(window, cx);
        let drawn = self.page.upgrade().map(|page| page.update(cx, |page, cx| (self.draw)(page, &p, cx)));
        let me = cx.entity().downgrade();
        div().size_full().children(drawn).on_children_prepainted(move |bounds, _, cx| {
            if let Some(bounds) = bounds.first() {
                let _ = me.update(cx, |this, cx| this.measured(bounds.size.height, cx));
            }
        })
    }
}

/// `piece` as wide as the page and as high as it needs to be.
fn across(piece: &Entity<Piece>, cx: &App) -> AnyElement {
    match piece.read(cx).height {
        Some((height, lang)) if lang == mandara_i18n::language() => piece.clone().cached(StyleRefinement::default().w_full().flex_none().h(height)).into_any_element(),
        _ => div().w_full().flex_none().child(piece.clone()).into_any_element(),
    }
}

/// The list. A view of its own, so typing, the bar or the pane don't draw
/// it again.
pub(super) struct List(Page);

impl List {
    pub(super) fn new(page: Page, cx: &mut Context<Self>) -> Self {
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        Self(page)
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        super::drawing_tests::drew("list");
        let p = Rc::new(mandara_core::frame_palette(window, cx));
        let Some(page) = self.0.upgrade() else { return div().into_any_element() };
        let (count, scroll, focus) = {
            let page = page.read(cx);
            (page.shown.len(), page.scroll.clone(), page.focus.clone())
        };
        let bar = {
            let handle = scroll.0.borrow().base_handle.clone();
            mandara_ui::scrollbar::overlay_scrollbar(&handle, &mandara_ui::scrollbar::keyed_state("font-library"), &p)
        };
        let (rows, keys) = (page.downgrade(), page.downgrade());
        let palette = p.clone();
        let ring = p.primary;
        div()
            .id("font-library-list")
            .relative()
            .size_full()
            .clipped_card_surface(grouped::radius(), Fill(p.surface_container, None), Vec::new(), &p)
            .track_focus(&focus)
            .tab_index(0)
            .role(Role::ListBox)
            .aria_label(t("Fonts"))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(move |s| s.border_color(ring.hsla()))
            .on_key_down(move |event, window, cx| {
                let _ = keys.update(cx, |page, cx| page.list_key(event, page.focus.is_focused(window), cx));
            })
            .child(
                uniform_list("font-library-rows", count, move |range, window, cx| rows.update(cx, |page, cx| page.draw_rows(range, &palette, window, cx)).unwrap_or_default())
                    .size_full()
                    .with_sizing_behavior(ListSizingBehavior::Auto)
                    .track_scroll(&scroll),
            )
            .child(bar)
            .into_any_element()
    }
}

/// How far the fonts of the rows being installed are, over the ends of
/// those rows, which the list leaves free: progress then draws them alone.
/// Drawn with every frame of the page, after the list, so it moves with it.
pub(super) struct Steps(Page);

impl Steps {
    pub(super) fn new(page: Page) -> Self {
        Self(page)
    }
}

impl Render for Steps {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = mandara_core::frame_palette(window, cx);
        let page = self.0.clone();
        canvas(
            move |_, window, cx| {
                // The list was placed just before: these are its rows now.
                let Ok((mut ends, list, top)) = page.update(cx, |page, cx| {
                    let handle = page.scroll.0.borrow().base_handle.clone();
                    let ends: smallvec::SmallVec<[_; 4]> = page.stepping.iter().filter_map(|(at, family)| Some((*at, page.step(*at, *family, &p, cx)?))).collect();
                    (ends, handle.bounds(), handle.offset().y)
                }) else {
                    return Default::default();
                };
                let mask = ContentMask::rect(list);
                window.with_content_mask(Some(mask), |window| {
                    for (at, end) in &mut ends {
                        let row = point(list.origin.x, list.origin.y + top + px(ROW_H_PX) * *at as f32);
                        end.prepaint_as_root(row, size(list.size.width, px(ROW_H_PX)).into(), window, cx);
                    }
                });
                (ends, Some(mask))
            },
            |_, (mut ends, mask): (smallvec::SmallVec<[(usize, AnyElement); 4]>, _), window, cx| {
                window.with_content_mask(mask, |window| {
                    for (_, end) in &mut ends {
                        end.paint(window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

/// The words of the bar that stay while bytes arrive.
pub(super) struct BarTexts {
    lang: Lang,
    /// How many failed, and the first ones by name.
    failed: Option<[SharedString; 2]>,
    picked: Option<PickedTexts>,
}

struct PickedTexts {
    count: SharedString,
    size: Option<SharedString>,
    install: Option<SharedString>,
    remove: Option<SharedString>,
}

/// The words of the pane about one family.
pub(super) struct Facts {
    family: FamilyRef,
    lang: Lang,
    title: SharedString,
    /// Once its details are read.
    about: Vec<Fact>,
}

/// One fact: its name, and its lines.
struct Fact {
    name: &'static str,
    lines: Vec<FactLine>,
}

struct FactLine {
    text: SharedString,
    /// Latin that wraps (a copyright line, many designers) starts each line
    /// on its own side, in an Arabic page too.
    latin: bool,
}

impl Fact {
    fn new(name: &'static str, value: impl AsRef<str>) -> Self {
        let line = |line: &str| FactLine { text: line.to_owned().into(), latin: !mandara_ui::bidi::has_rtl(line) && line.chars().nth(FACT_LINE_CHARS).is_some() };
        Self { name, lines: value.as_ref().lines().map(line).collect() }
    }

    fn draw(&self, p: &MandaraPalette) -> AnyElement {
        let line = |line: &FactLine| div().w_full().text_size(px(TEXT_13_PX)).line_height(px(LEADING_19_PX)).when(line.latin, |el| el.text_left()).child(mandara_ui::bidi::paragraph(line.text.clone()));
        div()
            .w_full()
            .px(px(GROUP_ROW_PAD_X_PX))
            .py(px(SPACE_10_PX))
            .row()
            .flex_col()
            .cross_start()
            .gap(px(SPACE_3_PX))
            .child(div().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(self.name))
            .children(self.lines.iter().map(line))
            .into_any_element()
    }
}

/// Where the pane is scrolled to.
pub(super) fn pane_scroll() -> (ScrollHandle, Rc<ScrollbarState>) {
    mandara_ui::scrollbar::keyed("font-pane")
}

/// One line of the bar.
fn status_row(text: impl Into<SharedString>, detail: Option<SharedString>, tone: Option<mandara_theme::Color>, actions: Vec<AnyElement>, p: &MandaraPalette) -> AnyElement {
    div()
        .w_full()
        .min_h(px(DIM_48_PX))
        .px(px(GROUP_ROW_PAD_X_PX))
        .py(px(SPACE_8_PX))
        .row()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_8_PX))
        .font_features(mandara_ui::fonts::tabular_nums())
        .child(
            div()
                .flex_1()
                .min_w(px(DIM_180_PX))
                .row()
                .flex_col()
                .cross_start()
                .gap(px(SPACE_3_PX))
                .child(div().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).text_color(tone.unwrap_or(p.on_surface).hsla()).child(mandara_ui::bidi::paragraph(text.into())))
                .when_some(detail, |el, detail| el.child(div().text_size(px(TEXT_12_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(detail)))),
        )
        .children(actions)
        .into_any_element()
}

/// A button showing only a picture, named by its tooltip.
fn icon_button(id: impl Into<gpui::ElementId>, glyph: &'static str, label: impl Into<SharedString>, on: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let hover = p.on_surface.with_alpha(ALPHA_8);
    let el = div()
        .id(id)
        .flex_none()
        .size(px(CONTROL_PX))
        .rounded(px(RADIUS_10_PX))
        .row()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(on, |el| el.bg(p.primary.with_alpha(ALPHA_16).hsla()))
        .hover(move |s| s.bg(hover.hsla()))
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(compositor_page::tip(label, p))
        .child(icon(glyph, ICON_16_PX, if on { p.primary } else { p.on_surface_variant }));
    keyboard::key_target(el, p)
}

/// A control of the toolbar, or of the line under it.
fn tool(id: impl Into<gpui::ElementId>, on: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let hover = p.on_surface.with_alpha(ALPHA_8);
    let el = div()
        .id(id)
        .flex_none()
        .h(px(CONTROL_PX))
        .px(px(SPACE_12_PX))
        .rounded(px(RADIUS_10_PX))
        .border_1()
        .border_color(if on { p.primary.with_alpha(ALPHA_55) } else { p.on_surface.with_alpha(ALPHA_10) }.hsla())
        .when(on, |el| el.bg(p.primary.with_alpha(ALPHA_14).hsla()))
        .hover(move |s| s.bg(hover.hsla()))
        .row()
        .items_center()
        .gap(px(SPACE_6_PX))
        .cursor_pointer()
        .text_size(px(TEXT_12_5_PX))
        .text_color(if on { p.primary } else { p.on_surface }.hsla())
        .role(Role::Button);
    keyboard::key_target(el, p)
}

/// A button that removes fonts, once it is clicked a second time.
fn remove_button(id: &'static str, label: SharedString, sure: bool, size: ButtonSize, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let label = if sure { t("Click again to remove").into() } else { label };
    pill(id, Some("trash"), label.clone(), Tone::Glass, size, p).role(Role::Button).aria_label(label).when(sure, |el| el.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()))
}

/// A size inside a sentence: "3.8 MB" stays in that order in Arabic too.
fn size_text(bytes: u64) -> String {
    mandara_ui::bidi::ltr_isolate(&format_bytes(bytes))
}

/// What the end of a row says.
fn state_words(text: SharedString, color: gpui::Hsla) -> gpui::Div {
    div().flex_none().text_size(px(TEXT_12_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(color).child(text)
}

fn row_end() -> gpui::Div {
    div().flex_none().row().items_center().gap(px(SPACE_4_PX))
}

impl FontLibrary {
    fn split(&self) -> bool {
        self.width >= SPLIT_FROM_PX
    }

    // ---- toolbar ------------------------------------------------------

    pub(super) fn toolbar(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        super::drawing_tests::drew("toolbar");
        let asked = &self.asked;
        let script = asked.script.and_then(|code| self.scripts.iter().find(|(c, _)| *c == code)).map_or_else(|| t("All scripts").into(), |(_, name)| tr(name).into());
        let toggle = |id: &'static str, label: &'static str, on: bool| tool(id, on, p).child(label).aria_toggled(if on { Toggled::True } else { Toggled::False }).aria_label(label);
        // Its name beside the picture where there is room, else in the tooltip.
        let named = |id: &'static str, glyph: &'static str, name: &'static str, tip: &'static str, on: bool| {
            if self.width < NAMES_FROM_PX {
                return icon_button(id, glyph, tip, on, p);
            }
            tool(id, on, p).child(icon(glyph, ICON_14_PX, if on { p.primary } else { p.on_surface_variant })).child(name).aria_label(tip).tooltip(compositor_page::tip(tip, p))
        };
        div()
            .w_full()
            .flex_none()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_8_PX))
            // Narrow, the search has a line of its own over the choices.
            .child(div().flex_1().min_w(px(DIM_220_PX)).when(!self.split(), |el| el.flex_none().w_full()).h(px(CONTROL_PX)).row().items_center().child(div().flex_1().min_w(px(0.0)).child(self.search.clone())))
            .child(self.menu_button(Menu::Category, asked.category.map_or(t("All kinds"), category_label).into(), asked.category.is_some(), p, cx))
            .child(self.menu_button(Menu::Script, script, asked.script.is_some(), p, cx))
            .child(self.menu_button(Menu::Sort, sort_label(asked.sort).into(), false, p, cx))
            .child(toggle("font-variable", t("Variable"), asked.variable).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ask(|a| a.variable = !a.variable, cx))))
            .child(toggle("font-installed", t("Installed"), asked.installed).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ask(|a| a.installed = !a.installed, cx))))
            .child(named("font-files", "folder", t("From files"), t("Install fonts from files"), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_files(cx))))
            .child(named("font-sources", "globe", t("Sources"), t("Sources"), self.pane == Pane::Sources).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let pane = if this.pane == Pane::Sources { Pane::None } else { Pane::Sources };
                this.show_pane(pane, cx);
            })))
            .into_any_element()
    }

    fn menu_button(&self, menu: Menu, label: SharedString, set: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu.as_ref().is_some_and(|m| m.menu == menu && m.appear.is_open());
        let name = match menu {
            Menu::Category => t("Kind"),
            Menu::Script => t("Scripts"),
            Menu::Sort => t("Sort by"),
        };
        let accent = p.primary;
        let spoken = format!("{name}: {label}");
        let el = div()
            .id(("font-menu", menu as usize))
            .relative()
            .flex_none()
            .max_w(px(DIM_200_PX))
            .h(px(CONTROL_PX))
            .px(px(SPACE_12_PX))
            .rounded(px(RADIUS_10_PX))
            .border_1()
            .border_color(if open || set { p.primary.with_alpha(ALPHA_55) } else { p.on_surface.with_alpha(ALPHA_10) }.hsla())
            .hover(move |s| s.border_color(accent.with_alpha(ALPHA_55).hsla()))
            .row()
            .items_center()
            .gap(px(SPACE_6_PX))
            .cursor_pointer()
            .text_size(px(TEXT_12_5_PX))
            .text_color(if set { p.primary } else { p.on_surface }.hsla())
            .child(self.triggers[menu as usize].tracker())
            .child(div().min_w(px(0.0)).truncate().child(label))
            .child(icon("chevron-down", ICON_12_PX, p.on_surface_variant))
            .role(Role::Button)
            .aria_label(spoken)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.toggle_menu(menu, window, cx)));
        keyboard::key_target(el, p).into_any_element()
    }

    fn menu_len(&self, menu: Menu) -> usize {
        match menu {
            Menu::Category => Category::ALL.len() + 1,
            Menu::Script => self.scripts.len() + 1,
            Menu::Sort => Sort::ALL.len(),
        }
    }

    /// The label of item `at`, and whether it is the choice made.
    fn menu_item(&self, menu: Menu, at: usize) -> (SharedString, bool) {
        let before = at.checked_sub(1);
        match menu {
            Menu::Category => before.and_then(|i| Category::ALL.get(i)).map_or((t("All kinds").into(), self.asked.category.is_none()), |c| (category_label(*c).into(), self.asked.category == Some(*c))),
            Menu::Script => before.and_then(|i| self.scripts.get(i)).map_or((t("All scripts").into(), self.asked.script.is_none()), |(code, name)| (tr(name).into(), self.asked.script == Some(*code))),
            Menu::Sort => Sort::ALL.get(at).map_or(Default::default(), |s| (sort_label(*s).into(), self.asked.sort == *s)),
        }
    }

    fn toggle_menu(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.as_ref().is_some_and(|m| m.menu == menu && m.appear.is_open()) {
            self.close_menu(window, cx);
            return;
        }
        let cursor = (0..self.menu_len(menu)).find(|at| self.menu_item(menu, *at).1).unwrap_or(0);
        let mut appear = Appear::default();
        appear.open();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(cursor, ScrollStrategy::Center);
        self.menu = Some(OpenMenu { menu, appear, cursor, scroll, focus });
        self.changed(&[Part::Toolbar], cx);
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            menu.appear.close();
            if menu.focus.is_focused(window) {
                self.focus.focus(window, cx);
            }
        }
        self.changed(&[Part::Toolbar], cx);
    }

    fn choose(&mut self, menu: Menu, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let before = at.checked_sub(1);
        match menu {
            Menu::Category => self.ask(|a| a.category = before.and_then(|i| Category::ALL.get(i).copied()), cx),
            Menu::Script => {
                let script = before.and_then(|i| self.scripts.get(i)).map(|(code, _)| *code);
                // The pictures spell the script asked for.
                if script != self.asked.script {
                    self.release_rows(Some(window), cx);
                }
                self.ask(|a| a.script = script, cx);
            }
            Menu::Sort => self.ask(|a| a.sort = Sort::ALL.get(at).copied().unwrap_or_default(), cx),
        }
        self.close_menu(window, cx);
    }

    fn menu_layer(&mut self, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reduce = mandara_ui::state::config(cx).read(cx).get().motion.reduce_motion;
        let open = self.menu.as_mut()?;
        let Some(appear) = open.appear.frame(reduce, window) else {
            self.menu = None;
            return None;
        };
        let (menu, scroll, focus, cursor) = (open.menu, open.scroll.clone(), open.focus.clone(), open.cursor);
        let trigger = self.triggers[menu as usize].clone();
        let bounds = trigger.get()?;
        let count = self.menu_len(menu);
        let height = (count as f32 * MENU_ITEM_H_PX).min(MENU_MAX_H_PX);
        let anchor = Anchor::place(
            (f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height)),
            height + 2.0 * SPACE_6_PX,
            f32::from(window.viewport_size().height),
            mandara_i18n::language().is_rtl(),
        );
        let height = height.min((anchor.max_h - 2.0 * SPACE_6_PX).max(MENU_ITEM_H_PX));
        let palette = Rc::new(p.clone());
        let items = cx.processor(move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
            let p = &palette;
            range
                .map(|at| {
                    let (label, chosen) = this.menu_item(menu, at);
                    let hover = p.on_surface.with_alpha(ALPHA_6);
                    div()
                        .id(("font-menu-item", at))
                        .w_full()
                        .h(px(MENU_ITEM_H_PX))
                        .px(px(SPACE_10_PX))
                        .rounded(px(RADIUS_8_PX))
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .cursor_pointer()
                        .text_size(px(TEXT_13_PX))
                        .text_color(if chosen { p.primary } else { p.on_surface }.hsla())
                        .when(at == cursor, |el| el.bg(p.primary.with_alpha(ALPHA_14).hsla()))
                        .when(at != cursor, |el| el.hover(move |s| s.bg(hover.hsla())))
                        .child(div().flex_none().w(px(ICON_14_PX)).when(chosen, |el| el.child(icon("check", ICON_14_PX, p.primary))))
                        .child(div().flex_1().min_w(px(0.0)).truncate().text_start().child(label))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.choose(menu, at, window, cx)))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        let bar = {
            let handle = scroll.0.borrow().base_handle.clone();
            mandara_ui::scrollbar::overlay_scrollbar(&handle, &mandara_ui::scrollbar::keyed_state("font-menu"), p)
        };
        let panel = popover::surface(MENU_W_PX, p)
            .p(px(SPACE_6_PX))
            .track_focus(&focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let last = this.menu_len(menu) - 1;
                let next = match event.keystroke.key.as_str() {
                    "escape" => {
                        this.close_menu(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "enter" | "space" => {
                        this.choose(menu, cursor, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "down" => (cursor + 1).min(last),
                    "up" => cursor.saturating_sub(1),
                    "pagedown" => (cursor + PAGE_ROWS).min(last),
                    "pageup" => cursor.saturating_sub(PAGE_ROWS),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                if let Some(open) = &mut this.menu {
                    open.cursor = next;
                    open.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().relative().h(px(height)).child(uniform_list("font-menu-items", count, items).size_full().track_scroll(&scroll)).child(bar));
        let me = cx.entity().downgrade();
        Some(popover::layer("font-library-menu", anchor, appear, panel, move |window, cx| {
            // A press on the trigger toggles it itself.
            if !trigger.get().is_some_and(|b| b.contains(&window.mouse_position())) {
                let _ = me.update(cx, |this, cx| this.close_menu(window, cx));
            }
        }))
    }

    // ---- the list -----------------------------------------------------

    /// A key pressed in the list, or on a button of one of its rows (then
    /// the list isn't `focused`, and Enter and Space are the button's).
    pub(super) fn list_key(&mut self, event: &KeyDownEvent, focused: bool, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.alt || key.modifiers.platform || (key.modifiers.control && key.key != "a") {
            return;
        }
        let last = self.shown.len().saturating_sub(1);
        let page = match (f32::from(self.scroll.0.borrow().base_handle.bounds().size.height) / ROW_H_PX) as usize {
            0 => PAGE_ROWS,
            rows => rows,
        };
        if !listens(&key.key, focused) {
            return;
        }
        let next = match key.key.as_str() {
            "a" if key.modifiers.control => {
                self.select_shown(true, cx);
                cx.stop_propagation();
                return;
            }
            "enter" => {
                if let Some(&family) = self.shown.get(self.cursor) {
                    self.open(family, cx);
                }
                cx.stop_propagation();
                return;
            }
            "space" => {
                self.select(self.cursor, key.modifiers.shift, cx);
                cx.stop_propagation();
                return;
            }
            "escape" if self.pane != Pane::None => {
                self.show_pane(Pane::None, cx);
                cx.stop_propagation();
                return;
            }
            "down" => self.cursor + 1,
            "up" => self.cursor.saturating_sub(1),
            "pagedown" => self.cursor + page,
            "pageup" => self.cursor.saturating_sub(page),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        self.cursor = next.min(last);
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        self.changed(&[Part::List], cx);
        cx.stop_propagation();
    }

    fn draw_rows(&mut self, range: std::ops::Range<usize>, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let scale = window.scale_factor();
        let ink = {
            let c = mandara_core::settled_palette(cx).on_surface.hsla().to_rgb();
            [c.r, c.g, c.b].map(|v| (v * f32::from(u8::MAX)).round() as u8)
        };
        let look = Look { size: PREVIEW_PX * scale, height: (PREVIEW_H_PX * scale).round() as u32, max_width: (PREVIEW_MAX_W_PX * scale).round() as u32, ink };
        self.prepare(range.clone(), look, window, cx);
        let focused = self.focus.is_focused(window);
        self.stepping.clear();
        range.filter_map(|at| self.draw_row(at, *self.shown.get(at)?, focused, p, cx)).collect()
    }

    fn draw_row(&mut self, at: usize, family: FamilyRef, focused: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = installs::state(&self.row(family)?.key, cx);
        if matches!(state, Some(JobState::Running { .. })) {
            self.stepping.push((at, family));
        }
        let row = self.row(family)?;
        let picked = self.selected.contains(family);
        let open = self.pane == Pane::Family(family);
        let hover = p.on_surface.with_alpha(ALPHA_5);
        let check = div()
            .id(("font-check", at))
            .flex_none()
            .h_full()
            .pad_start(px(SPACE_16_PX))
            .pad_end(px(SPACE_14_PX))
            .row()
            .items_center()
            .cursor_pointer()
            .role(Role::CheckBox)
            .aria_toggled(if picked { Toggled::True } else { Toggled::False })
            .aria_label(row.name.clone())
            .child(
                div()
                    .size(px(CHECK_PX))
                    .rounded(px(RADIUS_5_PX))
                    .row()
                    .items_center()
                    .justify_center()
                    .when(picked, |el| el.bg(p.primary.hsla()).child(icon("check", ICON_12_PX, p.on_primary)))
                    .when(!picked, |el| el.border_1().border_color(p.on_surface.with_alpha(ALPHA_30).hsla())),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.cursor = at;
                this.select(at, event.modifiers().shift, cx);
            }));
        let words = div()
            .flex_1()
            .min_w(px(0.0))
            .row()
            .flex_col()
            .cross_start()
            .gap(px(SPACE_4_PX))
            .child(
                div()
                    .w_full()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(div().flex_none().max_w(px(DIM_240_PX)).truncate().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).child(row.name.clone()))
                    .child(div().flex_1().min_w(px(0.0)).truncate().text_start().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(row.about.clone())),
            )
            .child(self.picture(family, p));
        Some(
            div()
                .id(("font-row", at))
                .w_full()
                .h(px(ROW_H_PX))
                .relative()
                .group(ROW_GROUP)
                .row()
                .items_center()
                .pad_end(px(SPACE_16_PX))
                .gap(px(SPACE_12_PX))
                .cursor_pointer()
                // Between two rows only, and clear of the round corners.
                .when(at + 1 < self.shown.len(), |el| el.child(div().absolute().bottom_0().left(px(GROUP_ROW_PAD_X_PX)).right(px(GROUP_ROW_PAD_X_PX)).h(px(BORDER_1_PX)).bg(grouped::hairline(p))))
                // Inset, so it keeps clear of the list's round corners.
                .child(
                    div()
                        .absolute()
                        .inset(px(SPACE_4_PX))
                        .rounded(px(RADIUS_12_PX))
                        .when(open, |el| el.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                        .when(!open && focused && at == self.cursor, |el| el.bg(p.on_surface.with_alpha(ALPHA_6).hsla()))
                        .when(!open, |el| el.group_hover(ROW_GROUP, move |s| s.bg(hover.hsla()))),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cursor = at;
                    this.open(family, cx);
                }))
                .child(check)
                .child(words)
                .child(self.row_state(at, family, state, p, cx))
                .into_any_element(),
        )
    }

    /// The family in its own face.
    fn picture(&self, family: FamilyRef, p: &MandaraPalette) -> AnyElement {
        let slot = div().h(px(PREVIEW_H_PX)).max_w_full().overflow_hidden().row().items_center();
        match self.row(family).map(|r| &r.preview) {
            Some(Preview::Ready(image, w, h)) => slot.child(gpui::img(gpui::ImageSource::Render(image.clone())).flex_none().w(px(*w)).h(px(*h))),
            Some(Preview::None(why)) => slot.text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.with_alpha(ALPHA_70).hsla()).child(why.as_ref().map_or(t("No preview"), |_| t("The preview couldn't be loaded"))),
            Some(Preview::Wanted) | None => slot,
        }
        .into_any_element()
    }

    /// What the end of a row says or offers.
    fn row_state(&self, at: usize, family: FamilyRef, state: Option<JobState>, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let words = |text: SharedString, color: mandara_theme::Color| state_words(text, color.hsla());
        let end = row_end();
        match state {
            // Room for what [`Steps`] draws here, at its widest.
            Some(JobState::Running { total, removing, .. }) => end.child(state_words(installs::progress(&JobState::Running { done: total, total, removing }), gpui::transparent_black())).child(div().flex_none().size(px(CONTROL_PX))),
            Some(JobState::Failed(why)) => end
                .child(words(t("Failed").into(), p.urgent_coral))
                .child(icon_button(("font-retry", at), "refresh", format!("{} · {}", tr(&why), t("Retry")), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.act(family, |env, key, cx| installs::retry(env, Some(key), cx), cx);
                }))),
            Some(state) => self.cancellable(at, family, &state, p, cx),
            None if self.installed.contains(family) => end.gap(px(SPACE_6_PX)).child(icon("check", ICON_13_PX, p.success_emerald)).child(words(t("Installed").into(), p.on_surface_variant)),
            None => end.child(icon_button(("font-install", at), "download", t("Install"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.start_one(family, &Work::Install, cx);
            }))),
        }
        .into_any_element()
    }

    /// How far a job is, and the button to stop it.
    fn cancellable(&self, at: usize, family: FamilyRef, state: &JobState, p: &MandaraPalette, cx: &mut Context<Self>) -> gpui::Div {
        row_end().child(state_words(installs::progress(state), p.on_surface_variant.hsla())).child(icon_button(("font-cancel", at), "close", t("Cancel"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.act(family, |_, key, cx| installs::cancel(Some(key), cx), cx);
        })))
    }

    /// The end of a row being installed, as wide as the row.
    fn step(&self, at: usize, family: FamilyRef, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(test)]
        super::drawing_tests::drew("step");
        // Done, or not: the list is told in a moment.
        let state = installs::state(&self.row(family)?.key, cx).filter(|state| matches!(state, JobState::Running { .. }))?;
        Some(div().size_full().row().items_center().justify_end().pad_end(px(SPACE_16_PX)).child(self.cancellable(at, family, &state, p, cx)).into_any_element())
    }

    fn act(&mut self, family: FamilyRef, act: impl FnOnce(&Env, &Key, &App), cx: &mut Context<Self>) {
        if let Some(key) = self.key(family) {
            act(&self.env, &key, cx);
        }
        self.follow_jobs(cx);
        self.count_selected();
        self.changed(&[Part::List, Part::Pane, Part::Bar], cx);
    }

    /// Like [`Self::start`], leaving what is picked alone.
    pub(super) fn start_one(&mut self, family: FamilyRef, work: &Work, cx: &mut Context<Self>) {
        let picked = self.selected.clone();
        self.start(&[family], work, cx);
        self.selected = picked;
        self.selection_changed(cx);
    }

    fn start_picked(&mut self, work: &Work, cx: &mut Context<Self>) {
        let families: Vec<FamilyRef> = self.selected.iter().collect();
        self.start(&families, work, cx);
    }

    // ---- the bar ------------------------------------------------------

    /// The bar: what is picked, what is going on, what failed.
    pub(super) fn bar(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        super::drawing_tests::drew("bar");
        let lang = mandara_i18n::language();
        if self.bar_texts.as_ref().is_none_or(|texts| texts.lang != lang) {
            self.bar_texts = Some(self.write_bar(lang, cx));
        }
        let mut rows = Vec::new();
        for note in installs::notes(cx) {
            let id = note.id;
            let close = icon_button(("font-note", id), "close", t("Dismiss"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                installs::dismiss_note(id, cx);
                this.changed(&[Part::Bar], cx);
            }));
            let row = status_row(note.text.clone(), None, None, vec![close.into_any_element()], p);
            rows.push(if note.ok {
                row
            } else {
                // Amber text is too faint on light surfaces.
                let alert = div().flex_none().pad_start(px(GROUP_ROW_PAD_X_PX)).child(icon("alert", ICON_16_PX, p.warning_amber));
                div().w_full().row().items_center().child(alert).child(div().flex_1().min_w(px(0.0)).child(row)).into_any_element()
            });
        }
        let summary = installs::summary(cx);
        let texts = self.bar_texts.as_ref();
        if let Some([failed, names]) = texts.and_then(|texts| texts.failed.clone()) {
            let retry = pill("fonts-retry", Some("refresh"), t("Retry"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                installs::retry(&this.env, None, cx);
                this.jobs_changed(cx);
            }));
            let dismiss = pill("fonts-dismiss", None, t("Dismiss"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                installs::dismiss(cx);
                this.jobs_changed(cx);
            }));
            rows.push(status_row(failed, Some(names), Some(p.urgent_coral), vec![retry.into_any_element(), dismiss.into_any_element()], p));
        }
        if summary.active() {
            let done = if summary.bytes > 0 { summary.bytes_done as f32 / summary.bytes as f32 } else { summary.finished as f32 / summary.jobs.max(1) as f32 };
            let counts: [(&str, &dyn std::fmt::Display); 2] = [("done", &summary.finished), ("count", &summary.jobs)];
            // Only downloads have a size.
            let text = match () {
                () if summary.removing => format!("{} {}", t("Removing…"), tf("{done} of {total}", &[("done", &summary.finished), ("total", &summary.jobs)])),
                () if summary.bytes > 0 => tf("Installing: {done} of {count} done", &counts),
                () => tf("Working: {done} of {count} done", &counts),
            };
            let size = (summary.bytes > 0).then(|| tf("{done} of {total}", &[("done", &size_text(summary.bytes_done.min(summary.bytes))), ("total", &size_text(summary.bytes))]).into());
            let cancel = pill("fonts-cancel", None, t("Cancel all"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                installs::cancel(None, cx);
                this.jobs_changed(cx);
            }));
            let track = div()
                .w_full()
                .px(px(GROUP_ROW_PAD_X_PX))
                .pb(px(SPACE_10_PX))
                .child(div().w_full().h(px(PROGRESS_H_PX)).rounded_full().bg(p.on_surface.with_alpha(ALPHA_10).hsla()).row().child(div().h_full().rounded_full().bg(p.primary.hsla()).w(gpui::relative(done.clamp(0.0, 1.0)))));
            rows.push(div().row().flex_col().child(status_row(text, size, None, vec![cancel.into_any_element()], p)).child(track).into_any_element());
        }
        if let Some(picked) = texts.and_then(|texts| texts.picked.as_ref()) {
            let mut actions = Vec::new();
            if let Some(label) = &picked.install {
                actions.push(
                    pill("fonts-install", Some("download"), label.clone(), Tone::Primary, ButtonSize::Small, p)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_picked(&Work::Install, cx)))
                        .into_any_element(),
                );
            }
            if let Some(label) = &picked.remove {
                let sure = self.confirm.0 == Some(Removal::Picked);
                actions.push(
                    remove_button("fonts-remove", label.clone(), sure, ButtonSize::Small, p)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.confirmed(Removal::Picked, cx) {
                                this.start_picked(&Work::Remove, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            actions.push(pill("fonts-clear", None, t("Clear"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.select_shown(false, cx))).into_any_element());
            rows.push(status_row(picked.count.clone(), picked.size.clone(), None, actions, p));
        }
        if rows.is_empty() { div().into_any_element() } else { grouped::group(rows, false, p).flex_none().into_any_element() }
    }

    fn write_bar(&self, lang: Lang, cx: &App) -> BarTexts {
        let failed = installs::failed(cx);
        let failed = (!failed.is_empty()).then(|| [tf("Failed: {count}", &[("count", &failed.len())]).into(), failures(&failed).into()]);
        let picked = (!self.selected.is_empty()).then(|| {
            let super::Picked { installed, new, bytes } = self.picked;
            PickedTexts {
                count: tf("{count} selected", &[("count", &self.selected.len())]).into(),
                size: (new > 0).then(|| tf("{size} to download", &[("size", &size_text(bytes))]).into()),
                install: (new > 0).then(|| tf("Install {count}", &[("count", &new)]).into()),
                remove: (installed > 0).then(|| tf("Remove {count}", &[("count", &installed)]).into()),
            }
        });
        BarTexts { lang, failed, picked }
    }

    // ---- the pane -----------------------------------------------------

    pub(super) fn pane(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        super::drawing_tests::drew("pane");
        let (title, body): (SharedString, AnyElement) = match self.pane {
            Pane::None => return div().into_any_element(),
            Pane::Family(family) => self.family_pane(family, p, cx),
            Pane::Sources => (t("Sources").into(), self.sources_pane(p, cx)),
        };
        let scroll = pane_scroll();
        let head = div()
            .flex_none()
            .w_full()
            .pad_start(px(GROUP_ROW_PAD_X_PX))
            .pad_end(px(SPACE_8_PX))
            .min_h(px(DIM_52_PX))
            .py(px(SPACE_8_PX))
            .row()
            .items_center()
            .child(div().flex_1().min_w(px(0.0)).clamp_text(2).text_start().text_size(px(TEXT_15_PX)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(icon_button("font-pane-close", "close", t("Close"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_pane(Pane::None, cx))));
        let content = div().id("font-pane").size_full().overflow_y_scroll().track_scroll(&scroll.0).child(div().w_full().pb(px(SPACE_12_PX)).child(body));
        let stops = [p.surface_container.with_alpha(0.0), p.surface_container].map(|c| c.hsla());
        let fade = {
            let handle = scroll.0.clone();
            // How far it goes on is known once the content is placed.
            canvas(
                move |_, _, _| handle.max_offset().y + handle.offset().y > px(BORDER_1_PX),
                move |bounds, more, window, _| {
                    if more {
                        let corner = px(grouped::radius());
                        let fade = gpui::linear_gradient(FADE_DOWN_DEG, gpui::linear_color_stop(stops[0], 0.0), gpui::linear_color_stop(stops[1], 1.0));
                        window.paint_quad(gpui::fill(bounds, fade).corner_radii(gpui::Corners { bottom_left: corner, bottom_right: corner, ..Default::default() }));
                    }
                },
            )
            .absolute()
            .bottom_0()
            .left(px(BORDER_1_PX))
            .right(px(BORDER_1_PX))
            .h(px(PANE_FADE_PX))
        };
        div()
            .size_full()
            .min_h(px(0.0))
            .clipped_card_surface(grouped::radius(), Fill(p.surface_container, None), Vec::new(), p)
            .track_focus(&self.pane_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.show_pane(Pane::None, cx);
                    cx.stop_propagation();
                }
            }))
            .row()
            .flex_col()
            .child(head)
            .child(div().h(px(BORDER_1_PX)).w_full().flex_none().bg(grouped::hairline(p)))
            .child(div().relative().flex_1().min_h(px(0.0)).child(mandara_ui::scrollbar::with_scrollbar(content, &scroll.0, &scroll.1, p).size_full()).child(fade))
            .into_any_element()
    }

    fn lines(rows: Vec<AnyElement>, p: &MandaraPalette) -> gpui::Div {
        let line = grouped::hairline(p);
        let mut body = div().w_full().row().flex_col();
        for (i, row) in rows.into_iter().enumerate() {
            body = body.when(i > 0, |el| el.child(div().w_full().pad_start(px(GROUP_ROW_PAD_X_PX)).child(div().h(px(BORDER_1_PX)).w_full().bg(line)))).child(row);
        }
        body
    }

    fn family_pane(&mut self, family: FamilyRef, p: &MandaraPalette, cx: &mut Context<Self>) -> (SharedString, AnyElement) {
        let lang = mandara_i18n::language();
        if self.facts.as_ref().is_none_or(|facts| (facts.family, facts.lang) != (family, lang)) {
            self.facts = Some(self.write_facts(family, lang));
        }
        let state = self.key(family).and_then(|key| installs::state(&key, cx));
        let button = |id: &'static str, glyph, label: SharedString, tone| pill(id, Some(glyph), label, tone, ButtonSize::Large, p).w_full().font_features(mandara_ui::fonts::tabular_nums());
        let action = match &state {
            Some(JobState::Failed(_)) => button("font-pane-retry", "refresh", t("Retry").into(), Tone::Primary).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.act(family, |env, key, cx| installs::retry(env, Some(key), cx), cx))),
            Some(state) => {
                let label = format!("{} · {}", installs::progress(state), t("Cancel"));
                button("font-pane-cancel", "close", label.into(), Tone::Glass).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.act(family, |_, key, cx| installs::cancel(Some(key), cx), cx)))
            }
            None if self.installed.contains(family) => {
                let sure = self.confirm.0 == Some(Removal::Family(family));
                remove_button("font-pane-remove", t("Remove").into(), sure, ButtonSize::Large, p).w_full().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.confirmed(Removal::Family(family), cx) {
                        this.start_one(family, &Work::Remove, cx);
                    }
                }))
            }
            None => button("font-pane-install", "download", t("Install").into(), Tone::Primary).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_one(family, &Work::Install, cx))),
        };
        let mut rows = vec![div().w_full().p(px(GROUP_ROW_PAD_X_PX)).row().flex_col().gap(px(SPACE_14_PX)).child(self.picture(family, p)).child(action).into_any_element()];
        if let Some(JobState::Failed(why)) = &state {
            rows.push(Fact::new(t("Failed"), tr(why)).draw(p));
        }
        if let Some(receipt) = self.receipt(family) {
            let used: Vec<String> = mandara_ui::font_library::uses(mandara_ui::state::config(cx).read(cx).get(), &receipt.names).into_iter().map(tr).collect();
            if !used.is_empty() {
                rows.push(Fact::new(t("In use"), used.join(SEPARATOR)).draw(p));
            }
        }
        let title = self.facts.as_ref().map(|facts| {
            rows.extend(facts.about.iter().map(|fact| fact.draw(p)));
            facts.title.clone()
        });
        if let Some((_, detail)) = self.detail.as_ref().filter(|(of, detail)| *of == family && detail.homepage.starts_with("https://")) {
            let detail = detail.clone();
            let open = pill("font-homepage", Some("external"), t("Website"), Tone::Glass, ButtonSize::Small, p).on_click(move |_, _, _| contributors::open_url(detail.homepage.clone()));
            rows.push(div().w_full().p(px(GROUP_ROW_PAD_X_PX)).row().child(open).into_any_element());
        }
        (title.unwrap_or_default(), Self::lines(rows, p).into_any_element())
    }

    /// What is known of `family`, in words. Its details are read once and
    /// shown for as long as the pane is open, so these are written once too.
    fn write_facts(&self, family: FamilyRef, lang: Lang) -> Facts {
        #[cfg(test)]
        super::drawing_tests::drew("facts written");
        let title = self.library.family(family).map(|f| f.name.to_owned().into()).unwrap_or_default();
        let mut about = Vec::new();
        let known = self.detail.as_ref().filter(|(of, _)| *of == family).zip(self.sources.get(family.catalog()));
        let Some(((_, detail), meta)) = known else { return Facts { family, lang, title, about } };
        if !detail.designer.is_empty() {
            about.push(Fact::new(t("Designer"), &detail.designer));
        }
        let license = match (detail.license.as_str(), detail.copyright.as_str()) {
            ("", "") => t("The source names none").to_string(),
            (license, "") => license.into(),
            ("", copyright) => copyright.into(),
            (license, copyright) => format!("{license}\n{copyright}"),
        };
        about.push(Fact::new(t("License"), license));
        // An installed file's own style isn't on its receipt.
        if meta.fetched_at > 0 {
            about.push(Fact::new(t("Styles"), styles(&detail.files)));
            let axes = axes(&detail.files);
            if !axes.is_empty() {
                about.push(Fact::new(t("Variable axes"), axes));
            }
        }
        if let (Some(catalog), Some(f)) = (self.library.catalogs().get(family.catalog()), self.library.family(family)) {
            let scripts: Vec<String> = f.scripts.iter().filter_map(|i| catalog.script(i)).filter(|(_, name, _)| known_script(name)).map(|(_, name, _)| tr(name)).collect();
            if !scripts.is_empty() {
                about.push(Fact::new(t("Scripts"), scripts.join(SEPARATOR)));
            }
        }
        about.push(Fact::new(t("Size"), size_text(detail.size())));
        let mut from = meta.name.clone();
        if from.is_empty() {
            from.clone_from(&meta.id);
        }
        if meta.id == store::FROM_FILES {
            from = t("Your own files").into();
        } else if !meta.curated {
            from.push_str(" · ");
            from.push_str(t("Not checked by Mandara"));
        }
        about.push(Fact::new(t("Source"), from));
        let rev = detail.rev.as_deref().unwrap_or(&meta.rev);
        if !rev.is_empty() {
            about.push(Fact::new(t("Version"), rev.chars().take(REVISION_DIGITS).collect::<String>()));
        }
        Facts { family, lang, title, about }
    }

    fn sources_pane(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::new();
        let online = self.online(cx);
        let entry = |title: SharedString, caption: String, trailing: Option<AnyElement>| {
            div()
                .w_full()
                .px(px(GROUP_ROW_PAD_X_PX))
                .py(px(SPACE_12_PX))
                .row()
                .items_center()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .row()
                        .flex_col()
                        .cross_start()
                        .gap(px(SPACE_3_PX))
                        .child(div().w_full().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).child(mandara_ui::bidi::paragraph(title)))
                        .child(div().w_full().text_size(px(TEXT_12_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(caption))),
                )
                .children(trailing)
                .into_any_element()
        };
        let switch = keyboard::switch("fonts-online", t("Browse online"), online, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_online(!online, cx)));
        rows.push(entry(t("Browse online").into(), places().into(), Some(switch.into_any_element())));
        for (i, meta) in self.sources.iter().enumerate().filter(|(_, m)| m.curated) {
            let count = self.library.catalogs().get(i).map_or(0, |c| c.len());
            let revision: String = meta.index_revision.chars().take(REVISION_DIGITS).collect();
            rows.push(entry(meta.name.clone().into(), format!("{} · {} · {revision}", count_families(count), updated(meta)), None));
        }
        for (n, address) in self.env.added.clone().into_iter().enumerate() {
            let id = source::added_id(&address);
            let known = self.sources.iter().position(|m| m.id == id);
            let title = known.map_or_else(|| address.clone(), |i| self.sources[i].name.clone());
            let state = known.map_or_else(|| t("Not fetched yet").to_string(), |i| format!("{} · {}", count_families(self.library.catalogs().get(i).map_or(0, |c| c.len())), updated(&self.sources[i])));
            let remove = icon_button(("font-source-remove", n), "trash", t("Remove"), false, p).on_click(cx.listener({
                let address = address.clone();
                move |this, _: &ClickEvent, _, cx| this.remove_source(&address, cx)
            }));
            let mut about = format!("{}\n{state}", t("Not checked by Mandara"));
            if title != address {
                about.push('\n');
                about.push_str(&address);
            }
            rows.push(entry(title.into(), about, Some(remove.into_any_element())));
        }
        let field = self
            .address
            .get_or_insert_with(|| Self::address_field(String::new(), cx))
            .clone();
        let busy = self.busy(cx);
        let enter = cx.listener(|_, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "enter" {
                // Once the field has taken the text in.
                let me = cx.entity();
                cx.defer(move |cx| me.update(cx, |this, cx| this.add_typed_source(cx)));
            }
        });
        let add = pill("font-source-add", Some("plus"), t("Add"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_typed_source(cx)));
        rows.push(
            div()
                .w_full()
                .p(px(GROUP_ROW_PAD_X_PX))
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .child(div().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).text_start().child(t("Add a font index")))
                .child(div().text_size(px(TEXT_12_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Its fonts are checked against the index, but nobody at Mandara has looked at them. Add only addresses you trust."))))
                .child(div().row().items_center().gap(px(SPACE_8_PX)).child(div().flex_1().min_w(px(0.0)).capture_key_down(enter).child(field)).child(add))
                .into_any_element(),
        );
        let refresh = if busy {
            pill("font-lists-stop", Some("close"), t("Stop"), Tone::Glass, ButtonSize::Large, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_fetching(cx)))
        } else {
            pill("font-lists-refresh", Some("refresh"), t("Fetch the newest font lists"), Tone::Glass, ButtonSize::Large, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fetch(true, cx)))
        };
        rows.push(div().w_full().p(px(GROUP_ROW_PAD_X_PX)).child(refresh.w_full()).into_any_element());
        Self::lines(rows, p).into_any_element()
    }

    // ---- the page -----------------------------------------------------

    /// What is said above the list: the offer to go online, an error, an
    /// old list, or that it is being fetched.
    pub(super) fn notices(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        super::drawing_tests::drew("notices");
        let mut rows = Vec::new();
        let fetching = self.busy(cx);
        if !self.online(cx) {
            let agree = pill("fonts-agree", None, t("Browse online"), Tone::Primary, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.set_online(true, cx)));
            rows.push(status_row(t("Browse free fonts from Google Fonts and Noto"), Some(places().into()), None, vec![agree.into_any_element()], p));
        }
        if let Some(error) = &self.error {
            let retry = pill("fonts-again", Some("refresh"), t("Retry"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fetch(false, cx)));
            let close = icon_button("fonts-error-close", "close", t("Dismiss"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.error = None;
                this.changed(&[Part::Notices], cx);
            }));
            let mut actions = Vec::new();
            if self.state == State::Missing && !fetching && self.online(cx) {
                actions.push(retry.into_any_element());
            }
            actions.push(close.into_any_element());
            rows.push(status_row(error.clone(), None, Some(p.urgent_coral), actions, p));
        }
        if self.stopped && self.state == State::Missing && self.online(cx) {
            let again = pill("fonts-fetch", Some("download"), t("Fetch"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fetch(false, cx)));
            rows.push(status_row(t("The font lists haven't been fetched yet"), None, None, vec![again.into_any_element()], p));
        }
        if fetching {
            let stop = pill("fonts-stop", None, t("Stop"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_fetching(cx)));
            rows.push(status_row(t("Fetching the font lists…"), None, None, vec![stop.into_any_element()], p));
        } else if self.state == State::Stale {
            let refresh = pill("fonts-stale", Some("refresh"), t("Refresh"), Tone::Glass, ButtonSize::Small, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fetch(true, cx)));
            rows.push(status_row(t("The font list is more than a month old"), None, None, vec![refresh.into_any_element()], p));
        }
        grouped::group(rows, false, p).flex_none().into_any_element()
    }

    /// Whether [`Self::notices`] has anything to say.
    fn has_notices(&self, cx: &App) -> bool {
        !self.online(cx) || self.error.is_some() || self.stopped && self.state == State::Missing || self.busy(cx) || self.state == State::Stale
    }

    pub(super) fn count_line(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        super::drawing_tests::drew("count");
        let all = tool("fonts-all", false, p).child(t("Select all")).aria_label(t("Select all")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.select_shown(true, cx)));
        div()
            .size_full()
            .row()
            .items_center()
            .justify_between()
            .child(div().text_size(px(TEXT_12_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(p.on_surface_variant.hsla()).child(count_families(self.shown.len())))
            .when(!self.shown.is_empty(), |el| el.child(all))
            .into_any_element()
    }
}

/// Whether the list acts on `key`: a button in a row, `focused` instead of
/// the list, has Enter and Space to itself.
fn listens(key: &str, focused: bool) -> bool {
    focused || !matches!(key, "enter" | "space")
}

/// Where everything comes from, and who sees that you ask.
fn places() -> &'static str {
    t("The lists and the font files come from GitHub and jsDelivr, previews from Google Fonts. These services see your internet address. Nothing is contacted until you turn this on, or press a button that needs it, such as Install or Add. A source you add is contacted at its own address.")
}

impl FontLibrary {
    /// The list, or why there is nothing in it.
    fn list_area(&self, p: &MandaraPalette, cx: &mut Context<Self>) -> gpui::Div {
        let area = div().relative().flex_1().min_w(px(0.0)).h_full();
        if !self.shown.is_empty() {
            let steps = (!self.stepping.is_empty() || installs::summary(cx).running > 0).then(|| self.views.steps.clone());
            return area.child(self.views.list.clone().cached(StyleRefinement::default().size_full())).children(steps);
        }
        let (title, caption) = if self.loading || self.fetching.is_some() {
            (t("Loading…"), "")
        } else if self.library.is_empty() {
            (t("No fonts here yet"), t("Browse online, or install fonts from your own files."))
        } else {
            (t("No fonts match"), t("Try another word, or fewer filters."))
        };
        // In the list's place, it has its keys.
        let keys = cx.listener(|page, event: &KeyDownEvent, window, cx| page.list_key(event, page.focus.is_focused(window), cx));
        area.child(div().w_full().track_focus(&self.focus).on_key_down(keys).child(grouped::group(vec![grouped::empty(title, caption, p)], false, p)))
    }

    /// The keys stay with the page: where the list makes room for the pane
    /// they go to the pane, and back to the list when that is closed.
    fn follow_focus(&self, listed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = match self.pane {
            Pane::None => (&self.pane_focus, &self.focus),
            _ if !listed => (&self.focus, &self.pane_focus),
            _ => return,
        };
        if from.contains_focused(window, cx) {
            to.focus(window, cx);
        }
    }
}

impl Render for FontLibrary {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        super::drawing_tests::drew("page");
        let p = mandara_core::frame_palette(window, cx);
        let open = self.pane != Pane::None;
        let listed = !open || self.split();
        self.follow_focus(listed, window, cx);
        let menu = self.menu_layer(&p, window, cx);
        let pane = open.then(|| {
            let place = StyleRefinement::default().min_h(px(0.0)).h_full();
            self.views.pane.clone().cached(if self.split() { place.flex_none().w(px(PANE_W_PX)) } else { place.flex_1() })
        });
        // As wide as the list, whose card the pane lines up with.
        let counted = (listed && !self.library.is_empty()).then(|| {
            let beside = open.then(|| div().flex_none().w(px(PANE_W_PX)));
            let count = self.views.count.clone().cached(StyleRefinement::default().flex_1().min_w(px(0.0)).h(px(CONTROL_PX)));
            div().w_full().flex_none().row().gap(px(SPACE_16_PX)).child(count).children(beside)
        });
        let list = listed.then(|| self.list_area(&p, cx));
        let body = div().w_full().flex_1().min_h(px(0.0)).row().flex_col().gap(px(SPACE_8_PX)).children(counted).child(div().w_full().flex_1().min_h(px(0.0)).row().gap(px(SPACE_16_PX)).children(list).children(pane));
        div()
            .size_full()
            .min_h(px(0.0))
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(across(&self.views.toolbar, cx))
            .children(self.has_notices(cx).then(|| across(&self.views.notices, cx)))
            .child(body)
            .child(across(&self.views.bar, cx))
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_services::font_library::catalog::Axis;

    /// Enter on a row's own button must not open the family under the
    /// list's cursor as well.
    #[test]
    fn a_button_in_a_row_has_enter_and_space_to_itself() {
        assert!(!listens("enter", false) && !listens("space", false));
        assert!(listens("enter", true) && listens("space", true));
        assert!(listens("down", false) && listens("escape", false));
    }

    #[test]
    fn failures_beyond_the_first_are_counted() {
        let failed = |n: usize| (0..n).map(|i| (Arc::new(Key { source: "s".into(), family: format!("F{i}") }), Arc::from("why"))).collect::<Vec<_>>();
        assert_eq!(failures(&failed(3)), "F0: why\nF1: why\nF2: why");
        assert_eq!(failures(&failed(5)), "F0: why\nF1: why\nF2: why\n…and 2 more");
    }

    /// What an earlier Studio left is listed once, and shown in the
    /// language of the moment.
    #[test]
    fn why_a_font_was_left_follows_the_language() {
        const WHY: &str = "Studio was closed before this was done";
        let failed = [(Arc::new(Key { source: "s".into(), family: "F".into() }), Arc::from(WHY))];
        assert!(failures(&failed).contains(WHY));
        let arabic = mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || failures(&failed));
        assert!(!arabic.contains(WHY) && mandara_ui::bidi::has_rtl(&arabic), "{arabic}");
    }

    #[test]
    fn the_scripts_offered_have_names_in_arabic() {
        for name in SCRIPT_NAMES {
            assert!(mandara_ui::bidi::has_rtl(&mandara_i18n::tr_in(mandara_i18n::Lang::Ar, name)), "{name}");
        }
        assert!(known_script("Arabic") && !known_script("Kharoshthi"));
    }

    #[test]
    fn styles_and_axes_are_named_once() {
        let file = |weight, italic| FontFile { weight, italic, ..FontFile::default() };
        assert_eq!(styles(&[file(700, true), file(700, false), file(400, true), file(400, false), file(400, false)]), "Regular · Bold · Italic · Bold italic");
        let axis = |tag: &str, min, max| Axis { tag: tag.into(), min, max };
        let variable = FontFile { axes: vec![axis("wght", 100.0, 900.0), axis("SOFT", 0.0, 1.0)], ..file(400, false) };
        let italic = FontFile { italic: true, ..variable.clone() };
        assert_eq!(styles(&[variable.clone(), italic.clone()]), "Variable · Variable italic");
        assert_eq!(axes(&[variable, italic]), "Weight \u{2066}100–900\u{2069} · SOFT \u{2066}0–1\u{2069}");
    }
}
