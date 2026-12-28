//! Studio → Themes → Looks: a new Look made for you
//! (`mandara_config::look_maker`), over the gallery of the others.
//!
//! You answer friendly questions or set the style yourself; whatever you
//! leave open is drawn. The large preview and the ideas under it show the
//! result, and "New look" draws another one, without end.
//!
//! Nothing here is ever saved until you press Save. "Try it on" puts the
//! Look on your desktop as a trial: what you change follows on the desktop,
//! "Put back" returns to what you had, and choosing any other Look ends it.
//!
//! All that stays while another tab or page is open is the seed, the ones
//! before it and your answers; the drawn Looks, their palettes, the clock's
//! picture and its painter go ([`Maker::release`]).

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, img, prelude::FluentBuilder as _, px,
};
use mandara_config::components::ComponentPreset;
use mandara_config::desktop_widgets::WidgetKind;
use mandara_config::look_maker::{self as lm, Amount, Bar, Colors, Corners, Feel, Made, Mood, Place, Wishes};
use mandara_config::looks::LookVisualizer;
use mandara_config::{BarPosition, ShellConfig};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk, tr};
use mandara_theme::{Color, MandaraPalette, SchemeVariant};
use mandara_ui::backdrop::paint::FontNames;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::lock::paint::TextPainter;
use mandara_ui::state::update_config;

use super::choice::{self, ChoiceItem, WIDGET_CHOICE};
use super::compositor_page::{badge, button, chip};
use super::keyboard::{self, key_target, key_target_in};
use super::looks_page::{keep_setup, keeps, mock, thumbnail};
use super::themes_page::{HERO_SPLIT_MIN_W_PX, palette_strip, section_head, strip_colors};
use super::{StudioView, form, looks_yours};
use crate::latest::Latest;
use crate::tokens::*;

/// Looks to go back to.
const PAST_MAX: usize = 64;
/// How long your changes rest before they reach the desktop you try them on.
const FOLLOW: Duration = Duration::from_millis(150);
/// The large preview beside its words: its share of the row, and its shape.
const PREVIEW_SHARE: f32 = 0.6;
const PREVIEW_ASPECT: f32 = 0.6;
/// The height the mock's sizes are for.
const MOCK_H_PX: f32 = 150.0;
/// Pixels a logical one gets in the clock's picture.
const CLOCK_DENSITY: f32 = 2.0;
/// The ideas in one row.
const IDEA_GRID: CardGrid = CardGrid { min_w: 190.0, max_w: 380.0, gap: SPACE_12_PX };
const IDEAS_MAX: usize = 5;
/// The questions, one or two beside each other.
const QUESTION_GRID: CardGrid = CardGrid { min_w: 400.0, max_w: f32::MAX, gap: SPACE_18_PX };
const NAME_FIELD: &str = "look-maker-name";

type PaletteKey = ([u8; 4], SchemeVariant, bool);
/// What the clock's picture depends on: the Look, the preview's size, the
/// fonts and the language.
type ClockKey = (Box<Made>, (u32, u32), FontNames, &'static str);

/// The clock as the desktop paints it, and where it sits (logical px).
struct ClockPicture {
    image: Arc<RenderImage>,
    at: (f32, f32, f32, f32),
}

/// The Look on show and the ideas beside it.
struct Drawn {
    seed: u64,
    wishes: Wishes,
    made: Made,
    ideas: Vec<(u64, Made)>,
}

#[derive(Default)]
pub(super) struct Maker {
    /// 0: none drawn yet.
    seed: u64,
    past: VecDeque<u64>,
    wishes: Wishes,
    /// The style controls instead of the questions.
    style: bool,
    /// What was last said over the Looks is about this one (it was saved, or
    /// something went wrong).
    told: bool,
    /// The name last suggested in the field, which another one may replace.
    suggested: String,
    drawn: Option<Rc<Drawn>>,
    palettes: Vec<(PaletteKey, MandaraPalette)>,
    clock: Option<ClockPicture>,
    clock_jobs: Latest<ClockKey>,
    painter: Option<TextPainter>,
    /// The change on its way to the desktop (replaced, so cancelled, by the next).
    follow: Option<Task<()>>,
}

impl Maker {
    /// Lets go of everything drawn (another tab or page, or a hidden window).
    pub(super) fn release(&mut self, cx: &mut App) {
        self.drawn = None;
        self.palettes = Vec::new();
        self.painter = None;
        self.clock_jobs.abort();
        if let Some(old) = self.clock.take() {
            cx.drop_image(old.image, None);
        }
        if !self.suggested.is_empty() {
            self.suggested.clear();
            form::discard(NAME_FIELD, cx);
        }
    }

    /// The Look on show, the ones before it kept to go back to.
    fn go(&mut self, seed: u64) {
        if self.seed != 0 && self.seed != seed {
            if self.past.len() == PAST_MAX {
                self.past.pop_front();
            }
            self.past.push_back(self.seed);
        }
        self.seed = seed;
        self.told = false;
    }

    fn drawn(&mut self) -> Rc<Drawn> {
        if self.seed == 0 {
            self.seed = fresh_seed();
        }
        match &self.drawn {
            Some(d) if d.seed == self.seed && d.wishes == self.wishes => d.clone(),
            _ => {
                let ideas = (0..IDEAS_MAX as u64).map(|n| lm::variation(self.seed, n)).map(|seed| (seed, lm::make(seed, &self.wishes))).collect();
                let d = Rc::new(Drawn { seed: self.seed, wishes: self.wishes, made: lm::make(self.seed, &self.wishes), ideas });
                self.drawn = Some(d.clone());
                d
            }
        }
    }

    /// The palette of `made`, the last few kept.
    fn palette(&mut self, made: &Made) -> MandaraPalette {
        let color = made.def.seed_color();
        let key = (color.to_rgba8(), made.def.variant, made.def.dark);
        if let Some(i) = self.palettes.iter().position(|(k, _)| *k == key) {
            // The most recent last.
            let found = self.palettes.remove(i);
            self.palettes.push(found);
        } else {
            if self.palettes.len() > 2 * IDEAS_MAX {
                self.palettes.remove(0);
            }
            self.palettes.push((key, mandara_theme::material::palette_from_seed(color, made.def.variant, made.def.dark)));
        }
        self.palettes[self.palettes.len() - 1].1.clone()
    }
}

/// A seed (never 0) unlike the last.
fn fresh_seed() -> u64 {
    mandara_ui::plugins::wallpaper_generator::model::fresh_seed().max(1)
}

fn question(label: String, control: AnyElement, p: &MandaraPalette) -> AnyElement {
    div()
        .row()
        .flex_col()
        .cross_start()
        .gap(px(SPACE_8_PX))
        .child(div().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).text_color(p.on_surface.hsla()).child(mandara_ui::bidi::paragraph(label)))
        .child(control)
        .into_any_element()
}

/// What a control does to your wishes.
type Wish = Rc<dyn Fn(&mut Wishes)>;

fn wish(f: impl Fn(&mut Wishes) + 'static) -> Wish {
    Rc::new(f)
}

pub(super) fn bar_name(bar: Bar) -> String {
    match bar {
        Bar::Plain(layout) => tr(layout.display_name()),
        Bar::Style(style) => super::designer::preset_name(style).map_or_else(String::new, tr),
    }
}

fn visualizer_name(v: LookVisualizer) -> &'static str {
    match v {
        LookVisualizer::None => tk("None"),
        LookVisualizer::Wave => tk("Glowing wave"),
        LookVisualizer::Mirrored => tk("Mirrored bars"),
        LookVisualizer::Framed => tk("Framed bars"),
    }
}

/// Paints the clock of `key` where it sits on the preview.
fn paint_clock((made, size, fonts, _): &ClockKey, palette: &MandaraPalette, text: &mut TextPainter) -> Option<(image::RgbaImage, (u32, u32))> {
    let mut clock = made.def.widgets().into_iter().find(|w| matches!(w.kind, WidgetKind::Clock(_)))?;
    if mandara_i18n::language().is_rtl() {
        clock.place.anchor = clock.place.anchor.mirrored();
        clock.place.x = -clock.place.x;
    }
    text.set_fallbacks(&fonts.arabic, &fonts.fallbacks);
    let picture = mandara_ui::backdrop::widgets::gallery::placed(&clock, *size, keeps(&made.def).scaled(size.1 as f32 / MOCK_H_PX), fonts, palette, text);
    text.release_glyphs();
    picture
}

impl StudioView {
    /// Themes → Looks: a new one, then the gallery.
    pub(super) fn looks_tab(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let display = mandara_ui::fonts::fonts(cx).display.clone();
        let maker = self.look_maker_section(cfg, p, display.clone(), window, cx);
        let gallery = self.looks_gallery(cfg, p, display, cx);
        div().row().flex_col().gap(px(PAGE_SECTION_GAP_PX)).child(maker).child(gallery).into_any_element()
    }

    /// Changes your wishes, on the desktop too while you try the Look on.
    fn look_wish(&mut self, change: impl FnOnce(&mut Wishes), cx: &mut Context<Self>) {
        let before = self.look_maker.wishes;
        change(&mut self.look_maker.wishes);
        if self.look_maker.wishes != before {
            self.look_maker.told = false;
            self.look_follow(cx);
            cx.notify();
        }
    }

    fn look_go(&mut self, seed: u64, cx: &mut Context<Self>) {
        self.look_maker.go(seed);
        self.look_follow(cx);
        cx.notify();
    }

    fn look_back(&mut self, cx: &mut Context<Self>) {
        if let Some(seed) = self.look_maker.past.pop_back() {
            self.look_maker.seed = seed;
            self.look_maker.told = false;
            self.look_follow(cx);
            cx.notify();
        }
    }

    /// While a Look is tried on, the desktop follows what you change here
    /// once it rests.
    fn look_follow(&mut self, cx: &mut Context<Self>) {
        if lm::trying(mandara_ui::state::config(cx).read(cx).get()).is_none() {
            return;
        }
        let timer = cx.background_executor().timer(FOLLOW);
        self.look_maker.follow = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                // Put back, saved or another one chosen meanwhile.
                if lm::trying(mandara_ui::state::config(cx).read(cx).get()).is_some() {
                    this.look_try_on(cx);
                }
            });
        }));
    }

    /// Puts the Look on your desktop, saved nowhere.
    fn look_try_on(&mut self, cx: &mut Context<Self>) {
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        if lm::trying(&cfg).is_none() && !keep_setup(&cfg, cx) {
            return;
        }
        let drawn = self.look_maker.drawn();
        let look = drawn.made.look(&form::value(NAME_FIELD, cx), cfg.looks.keep_components, &looks_yours::today());
        match lm::try_on(&look, &cfg) {
            Ok(next) => update_config(cx, move |c| *c = next),
            Err(err) => {
                self.look_maker.told = true;
                looks_yours::say(format!("{err:#}"), true, cx);
            }
        }
        cx.notify();
    }

    fn look_put_back(&mut self, cx: &mut Context<Self>) {
        self.look_maker.follow = None;
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        match lm::put_back(&cfg) {
            Ok(next) => update_config(cx, move |c| *c = next),
            Err(err) => {
                self.look_maker.told = true;
                looks_yours::say(format!("{err:#}"), true, cx);
            }
        }
        cx.notify();
    }

    /// Saves the Look as one of yours: the one your desktop tries on as it
    /// is now, or the one on show.
    fn look_save(&mut self, cx: &mut Context<Self>) {
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        let typed = form::value(NAME_FIELD, cx);
        let drawn = self.look_maker.drawn();
        looks_yours::hush(cx);
        self.look_maker.told = true;
        if lm::trying(&cfg).is_some() {
            // A change still on its way goes along.
            if self.look_maker.follow.take().is_some_and(|task| !task.is_ready()) {
                self.look_try_on(cx);
            }
            Self::looks_save_new((!typed.is_empty()).then_some(typed), cx);
        } else {
            let name = looks_yours::free_name(if typed.is_empty() { &drawn.made.name } else { &typed }, cx);
            Self::looks_save_made(drawn.made.look(&name, cfg.looks.keep_components, &looks_yours::today()), cx);
        }
        cx.notify();
    }

    /// The clock's picture for the preview `size` (logical px), painted in
    /// the background; the last one stays until the new one is in.
    fn look_clock(&mut self, made: &Made, palette: &MandaraPalette, size: (f32, f32), cfg: &ShellConfig, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &cfg.typography;
        let mut fonts = FontNames::new(made.def.ui_font, made.def.display_font, &t.arabic_font, &t.mono_font);
        fonts.fallbacks = t.fallback_fonts.clone();
        let pixels = ((size.0 * CLOCK_DENSITY) as u32, (size.1 * CLOCK_DENSITY) as u32);
        let key = made.def.clock.map(|_| (Box::new(made.clone()), pixels, fonts, mandara_i18n::language().code()));
        let none = key.is_none();
        self.look_maker.clock_jobs.set(key);
        if none {
            if let Some(old) = self.look_maker.clock.take() {
                cx.drop_image(old.image, None);
            }
            return None;
        }
        if let Some(request) = self.look_maker.clock_jobs.begin() {
            let (key, palette) = (request.key.clone(), palette.clone());
            let mut painter = self.look_maker.painter.take().unwrap_or_default();
            let job = cx.background_executor().spawn(async move {
                let picture = paint_clock(&key, &palette, &mut painter);
                (picture, painter)
            });
            cx.spawn(async move |this, cx| {
                let (picture, painter) = job.await;
                let _ = this.update(cx, |this, cx| {
                    // Released meanwhile: the painter goes too.
                    if !this.look_maker.clock_jobs.finish(request) {
                        if this.look_maker.clock_jobs.desired().is_some() {
                            this.look_maker.painter = Some(painter);
                            cx.notify();
                        }
                        return;
                    }
                    this.look_maker.painter = Some(painter);
                    let new = picture.map(|(picture, (x, y))| {
                        let (w, h) = picture.dimensions();
                        let at = (x as f32, y as f32, w as f32, h as f32);
                        ClockPicture { at: (at.0 / CLOCK_DENSITY, at.1 / CLOCK_DENSITY, at.2 / CLOCK_DENSITY, at.3 / CLOCK_DENSITY), image: mandara_ui::backdrop::widgets::render_image(picture) }
                    });
                    if let Some(old) = std::mem::replace(&mut this.look_maker.clock, new) {
                        cx.drop_image(old.image, None);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let clock = self.look_maker.clock.as_ref()?;
        let (x, y, w, h) = clock.at;
        Some(img(clock.image.clone()).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).into_any_element())
    }

    fn look_maker_section(&mut self, cfg: &ShellConfig, p: &MandaraPalette, display: SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Your wallpaper's colour comes once it has been read.
        if self.look_maker.wishes.colors == Some(Colors::Wallpaper) {
            let lead = cfg.wallpaper.path.clone().and_then(|path| self.wallpaper_assets(&path, cx).1.first().copied());
            self.look_wish(|w| w.wallpaper = lead.map(|c| (c.chroma(), c.hue())), cx);
        }
        let drawn = self.look_maker.drawn();
        let trying = lm::trying(cfg).is_some();
        let head = section_head(
            t("Make a new look"),
            t("Answer a few questions or set the style yourself; the rest is a surprise. There is always another one, and nothing is saved until you press Save."),
            Vec::new(),
            display,
            p,
        );
        let stage = self.look_stage(cfg, &drawn, trying, p, window, cx);
        let ideas = self.look_ideas(cfg, &drawn, p, cx);
        let controls = self.look_controls(cfg, &drawn, p, cx);
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_14_PX))
            .child(head)
            .child(
                div()
                    .rounded(px(RADIUS_26_PX))
                    .bg(p.surface_container.hsla())
                    .when(trying, |el| el.border_2().border_color(p.primary.hsla()).m(px(-2.0)))
                    .p(px(SPACE_16_PX))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_20_PX))
                    .child(stage)
                    .child(ideas)
                    .child(div().h(px(1.0)).w_full().bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
                    .child(controls),
            )
            .into_any_element()
    }

    /// The large preview, and beside (or under) it the Look's name, what it
    /// is made of, and what you can do with it.
    fn look_stage(&mut self, cfg: &ShellConfig, drawn: &Drawn, trying: bool, p: &MandaraPalette, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let made = &drawn.made;
        let split = self.page.column_w >= HERO_SPLIT_MIN_W_PX;
        let inner_w = self.page.column_w - 2.0 * SPACE_16_PX;
        let w = if split { ((inner_w - SPACE_20_PX) * PREVIEW_SHARE).floor() } else { inner_w };
        let h = (w * PREVIEW_ASPECT).floor();
        let palette = self.look_maker.palette(made);
        let clock = self.look_clock(made, &palette, (w, h), cfg, cx);
        let preview = div().w(px(w)).h(px(h)).flex_none().child(mock(&made.def, &palette, cfg, h / MOCK_H_PX, clock));
        // A name of your own stays; a suggested one gives way to the next.
        let field = form::input(NAME_FIELD, tk("Name"), false, cx);
        if self.look_maker.suggested != made.name {
            let typed = form::value(NAME_FIELD, cx);
            if typed.is_empty() || typed == self.look_maker.suggested {
                form::fill(NAME_FIELD, &made.name, cx);
            }
            self.look_maker.suggested.clone_from(&made.name);
        }
        let mut parts = vec![(bar_name(made.bar), "window")];
        if let Some((face, _)) = made.def.clock {
            parts.push((tr(mandara_ui::desktop_plugins::face_label(face)), "clock"));
        }
        if !cfg.looks.keep_components {
            parts.push((tr(super::component_designs::preset_name(made.def.components)), "grid"));
        }
        if let Some(motion) = made.def.motion {
            parts.push((tr(motion.name()), "equalizer"));
        }
        let key = |el: gpui::Stateful<gpui::Div>, filled: bool| key_target_in(el, if filled { p.on_primary } else { p.primary }).role(gpui::Role::Button);
        let has_past = !self.look_maker.past.is_empty();
        let new = key(button("look-maker-new", "dice", t("New look"), true, p), true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_go(fresh_seed(), cx)));
        let back = has_past.then(|| key(button("look-maker-back", "undo", t("Previous"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_back(cx))));
        let wear = if trying {
            key(button("look-maker-put-back", "close", t("Put back"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_put_back(cx)))
        } else {
            key(button("look-maker-try", "eye", t("Try it on"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_try_on(cx)))
        };
        let save = key(button("look-maker-save", "check", t("Save"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_save(cx)));
        let told = self.look_maker.told.then(|| looks_yours::said(cx)).flatten();
        let saved = told.as_ref().is_some_and(|(_, error)| !error);
        let (mark, tone) = if trying {
            (t("Trying it on"), p.primary)
        } else if saved {
            (t("Saved"), p.success_emerald)
        } else {
            (t("Not saved"), p.tertiary)
        };
        let tint = if told.as_ref().is_some_and(|(_, error)| *error) { p.urgent_coral } else { p.on_surface_variant };
        let status = if let Some((text, _)) = told { text } else if trying { t("On your desktop now, not saved. Changes here follow on the desktop.").to_string() } else { t("Only a preview: your desktop stays as it is.").to_string() };
        let column = || div().w_full().row().flex_col().cross_start().gap(px(SPACE_10_PX));
        let about = column()
            .child(badge(mark, tone))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_start()
                    .font_family(SharedString::from(made.def.display_font))
                    .text_size(px(TEXT_26_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(made.name.clone()),
            )
            .child(palette_strip(&strip_colors(&palette), DIM_22_PX, RADIUS_9_PX))
            .child(div().min_h(px(2.0 * DIM_22_PX + SPACE_6_PX)).row().flex_wrap().content_start().items_start().gap(px(SPACE_6_PX)).children(parts.into_iter().filter(|(name, _)| !name.is_empty()).map(|(name, glyph)| {
                badge("", p.secondary).gap(px(SPACE_4_PX)).child(icon(glyph, ICON_11_PX, p.secondary)).child(name)
            })));
        // Two lines are kept for the badges and the status, so the buttons
        // stay under the pointer from one Look to the next.
        let actions = column()
            .child(
                div()
                    .min_h(px(2.0 * LEADING_17_PX))
                    .row()
                    .items_end()
                    .text_size(px(TEXT_12_PX))
                    .line_height(px(LEADING_17_PX))
                    .text_color(tint.hsla())
                    .child(mandara_ui::bidi::paragraph(status)),
            )
            .child(div().row().flex_wrap().gap(px(SPACE_8_PX)).child(new).child(wear).children(back))
            .child(div().w_full().row().items_center().gap(px(SPACE_8_PX)).child(div().flex_1().min_w(px(0.0)).child(field)).child(save));
        let info = div().flex_1().min_w(px(0.0)).row().flex_col().justify_between().gap(px(SPACE_8_PX)).px(px(SPACE_6_PX)).child(about).child(actions);
        div().row().when(!split, |el| el.flex_col()).gap(px(SPACE_20_PX)).child(preview).child(info).into_any_element()
    }

    /// Others the same wishes give; a click brings one to the front.
    fn look_ideas(&mut self, cfg: &ShellConfig, drawn: &Drawn, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let fit = super::grid::fit(self.page.column_w - 2.0 * SPACE_16_PX, IDEA_GRID).at_most(IDEAS_MAX);
        let cards: Vec<AnyElement> = drawn
            .ideas
            .iter()
            .take(if fit.cols == 1 { 2 } else { fit.cols })
            .enumerate()
            .map(|(i, (seed, made))| {
                let palette = self.look_maker.palette(made);
                let seed = *seed;
                key_target(div().id(("look-idea", i)), p)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(made.name.clone()))
                    .flex_1()
                    .rounded(px(RADIUS_18_PX))
                    .p(px(SPACE_6_PX))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                    .child(thumbnail(&made.def, &palette, cfg))
                    .child(div().px(px(SPACE_4_PX)).truncate().text_start().text_size(px(TEXT_12_5_PX)).child(made.name.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_go(seed, cx)))
                    .into_any_element()
            })
            .collect();
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(div().px(px(SPACE_6_PX)).text_size(px(TEXT_13_5_PX)).font_weight(FontWeight::SEMIBOLD).child(t("More ideas")))
            .child(fit.render(cards))
            .into_any_element()
    }

    /// The questions or the style controls, and starting over.
    fn look_controls(&mut self, cfg: &ShellConfig, drawn: &Drawn, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let style = self.look_maker.style;
        let inner_w = self.page.column_w - 2.0 * SPACE_16_PX;
        let tab = |id: &'static str, label: &'static str, on: bool, this: &Context<Self>| {
            ChoiceItem::new(id, label, style == on, this.listener(move |this, _: &ClickEvent, _, cx| {
                this.look_maker.style = on;
                cx.notify();
            }))
        };
        let tabs = vec![tab("look-maker-questions", t("Questions"), false, cx), tab("look-maker-style", t("Style"), true, cx)];
        let tabs = choice::segmented(choice::Room::under(inner_w), &choice::SETTING_CHOICE, tabs, p);
        let changed = Wishes { wallpaper: None, ..self.look_maker.wishes } != Wishes::default();
        let reset = changed.then(|| {
            key_target(chip("look-maker-reset", t("Start over"), false, p), p).child(icon("undo", ICON_12_PX, p.primary)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_wish(|w| *w = Wishes::default(), cx)))
        });
        let fit = super::grid::fit(inner_w, QUESTION_GRID).at_most(2);
        let body = if style { self.look_style(cfg, drawn, fit, inner_w, p, cx) } else { vec![fit.render(self.look_questions(cfg, fit.card_w, p, cx))] };
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_18_PX))
            .child(div().row().flex_wrap().items_center().justify_between().gap(px(SPACE_10_PX)).child(tabs).children(reset))
            .children(body)
            .into_any_element()
    }

    /// One choice: each option with what it does to your wishes.
    fn look_choice(&self, id: &'static str, label: &'static str, options: Vec<(String, bool, Wish)>, width: f32, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let items = options
            .into_iter()
            .enumerate()
            .map(|(i, (name, active, apply))| {
                ChoiceItem::new((id, i), name, active, cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let apply = apply.clone();
                    this.look_wish(move |w| apply(w), cx);
                }))
            })
            .collect();
        question(tr(label), choice::segmented(choice::Room::under(width), &WIDGET_CHOICE, items, p), p)
    }

    fn look_questions(&self, cfg: &ShellConfig, width: f32, p: &MandaraPalette, cx: &Context<Self>) -> Vec<AnyElement> {
        let w = &self.look_maker.wishes;
        /// "Surprise me", then the answers.
        fn answers<T: Copy + PartialEq + 'static>(now: Option<T>, all: &[(T, &'static str)], set: fn(&mut Wishes, Option<T>)) -> Vec<(String, bool, Wish)> {
            let open = (t("Surprise me").to_string(), now.is_none(), wish(move |w| set(w, None)));
            std::iter::once(open).chain(all.iter().map(|&(v, name)| (tr(name), now == Some(v), wish(move |w| set(w, Some(v)))))).collect()
        }
        let mut colors = vec![
            (Colors::Wallpaper, tk("Like my wallpaper")),
            (Colors::Blues, tk("Sea blues")),
            (Colors::Greens, tk("Garden greens")),
            (Colors::Golds, tk("Sand and gold")),
            (Colors::Reds, tk("Warm reds")),
            (Colors::Purples, tk("Evening purples")),
            (Colors::Grays, tk("Quiet grays")),
        ];
        if cfg.wallpaper.path.is_none() {
            colors.remove(0);
        }
        let moods = [
            (Mood::Calm, tk("Calm")),
            (Mood::Lively, tk("Lively")),
            (Mood::Focused, tk("Focused")),
            (Mood::Elegant, tk("Elegant")),
            (Mood::Playful, tk("Playful")),
            (Mood::Retro, tk("Retro")),
        ];
        let places = [(Place::Top, tk("At the top")), (Place::Bottom, tk("At the bottom")), (Place::Side, tk("Along a side")), (Place::Hidden, tk("Out of sight"))];
        let amounts = [(Amount::Nothing, tk("Only my wallpaper")), (Amount::Clock, tk("A clock")), (Amount::Few, tk("A few things")), (Amount::Everything, tk("Everything"))];
        let corners = [(Corners::Sharp, tk("Sharp")), (Corners::Soft, tk("Soft")), (Corners::Round, tk("Round"))];
        let feels = [(Feel::Gentle, tk("Gently")), (Feel::Quick, tk("Quickly")), (Feel::Bouncy, tk("With a bounce"))];
        vec![
            self.look_choice("look-mood", tk("How should your desktop feel?"), answers(w.mood, &moods, |w, v| w.mood = v), width, p, cx),
            self.look_choice("look-colors", tk("Which colors do you like?"), answers(w.colors, &colors, Wishes::answer_colors), width, p, cx),
            self.look_choice("look-dark", tk("Light or dark?"), answers(w.dark, &[(false, tk("Light")), (true, tk("Dark"))], |w, v| w.dark = v), width, p, cx),
            self.look_choice("look-place", tk("Where should the bar be?"), answers(w.place, &places, Wishes::answer_place), width, p, cx),
            self.look_choice("look-amount", tk("What should your desktop show?"), answers(w.amount, &amounts, Wishes::answer_amount), width, p, cx),
            self.look_choice("look-corners", tk("Which shapes do you like?"), answers(w.corners, &corners, Wishes::answer_corners), width, p, cx),
            self.look_choice("look-feel", tk("How should things move?"), answers(w.feel, &feels, Wishes::answer_feel), width, p, cx),
        ]
    }

    /// The style controls, side by side as `fit` has it; the two long
    /// choices (bar and clock) get all of `inner_w`.
    fn look_style(&self, cfg: &ShellConfig, drawn: &Drawn, fit: super::grid::GridFit, inner_w: f32, p: &MandaraPalette, cx: &Context<Self>) -> Vec<AnyElement> {
        let width = fit.card_w;
        let own = &self.look_maker.wishes.own;
        let made = &drawn.made;
        /// "Automatic", then the values.
        fn values<T: Copy + PartialEq + 'static>(now: Option<T>, all: impl IntoIterator<Item = (T, String)>, set: fn(&mut Wishes, Option<T>)) -> Vec<(String, bool, Wish)> {
            let open = (t("Automatic").to_string(), now.is_none(), wish(move |w| set(w, None)));
            std::iter::once(open).chain(all.into_iter().map(|(v, name)| (name, now == Some(v), wish(move |w| set(w, Some(v)))))).collect()
        }
        let (_, chroma, hue) = made.def.seed;
        let degrees = |v: f32| format!("{v:.0}°");
        let percent = |v: f32| super::compositor_page::percent(v / lm::CHROMA_MAX);
        let color = vec![
            self.look_slider("look-hue", tk("Hue"), own.hue.is_some(), hue, (0.0, lm::HUE_MAX, 1.0), degrees, |w, v| w.own.hue = v, Some(made.def.seed_color()), width, p, cx),
            self.look_slider("look-chroma", tk("Color strength"), own.chroma.is_some(), chroma, (0.0, lm::CHROMA_MAX, 0.002), percent, |w, v| w.own.chroma = v, None, width, p, cx),
            self.look_slider("look-radius", tk("Corner roundness"), own.radius.is_some(), made.def.radius_scale, (0.0, lm::RADIUS_MAX, 0.05), |v| format!("{v:.2}×"), |w, v| w.own.radius = v, None, width, p, cx),
            self.look_choice("look-scheme", tk("Color scheme"), values(own.variant, SchemeVariant::ALL.map(|v| (v, tr(v.display_name()))), |w, v| w.own.variant = v), width, p, cx),
        ];
        let bar = self.look_choice("look-bar", tk("Bar"), values(own.bar, Bar::ALL.map(|b| (b, bar_name(b))), |w, v| w.own.bar = v), inner_w, p, cx);
        let mut rows = Vec::new();
        // A bar style brings its own edge.
        if matches!(made.bar, Bar::Plain(_)) {
            rows.push(self.look_choice("look-edge", tk("Position"), values(own.position, BarPosition::ALL.map(|b| (b, tr(b.display_name()))), |w, v| w.own.position = v), width, p, cx));
        }
        if !cfg.looks.keep_components {
            let designs = ComponentPreset::ALL.map(|c| (c, tr(super::component_designs::preset_name(c))));
            rows.push(self.look_choice("look-components", tk("Components"), values(own.components, designs, |w, v| w.own.components = v), width, p, cx));
        }
        let motions = mandara_config::motion::Preset::ALL.map(|m| (m, tr(m.name())));
        rows.push(self.look_choice("look-motion", tk("Motion"), values(own.motion, motions, |w, v| w.own.motion = v), width, p, cx));
        rows.push(self.look_choice("look-font", tk("Display font"), values(own.display_font, lm::DISPLAY_FONTS.map(|f| (f, f.to_string())), |w, v| w.own.display_font = v), width, p, cx));
        let faces = std::iter::once((None, t("None").to_string())).chain(lm::clock_faces().map(|f| (Some(f), tr(mandara_ui::desktop_plugins::face_label(f)))));
        let clock = self.look_choice("look-clock", tk("Clock"), values(own.clock, faces, |w, v| w.own.clock = v), inner_w, p, cx);
        let visualizers = [LookVisualizer::None, LookVisualizer::Wave, LookVisualizer::Mirrored, LookVisualizer::Framed].map(|v| (v, tr(visualizer_name(v))));
        rows.push(self.look_choice("look-visualizer", tk("Visualizer"), values(own.visualizer, visualizers, |w, v| w.own.visualizer = v), width, p, cx));
        rows.push(question(t("On the desktop").to_string(), self.look_cards(made, p, cx), p));
        vec![fit.render(color), bar, fit.render(rows), clock]
    }

    /// The cards the Look brings, each with its switch.
    fn look_cards(&self, made: &Made, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        type Set = fn(&mut Wishes, bool);
        let cards: [(&'static str, &'static str, bool, Set); 3] = [
            ("look-music", tk("Now playing"), made.def.now_playing.is_some(), |w, on| w.own.music = Some(on)),
            ("look-calendar", tk("Calendar"), made.def.calendar.is_some(), |w, on| w.own.calendar = Some(on)),
            ("look-monitor", tk("System monitor"), made.def.monitor.is_some(), |w, on| w.own.monitor = Some(on)),
        ];
        div()
            .row()
            .flex_wrap()
            .gap(px(SPACE_18_PX))
            .children(cards.map(|(id, label, on, set)| {
                let label = tr(label);
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(keyboard::switch(id, label.clone(), on, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_wish(|w| set(w, !on), cx))))
                    .child(div().text_size(px(TEXT_12_5_PX)).text_color(p.on_surface_variant.hsla()).child(label))
            }))
            .into_any_element()
    }

    /// A slider over one of the Look's values, and a way back to the drawn
    /// one once you set it.
    #[expect(clippy::too_many_arguments, reason = "a slider's range, its text, what it sets and where it is drawn")]
    fn look_slider(&self, id: &'static str, label: &'static str, set: bool, value: f32, range: (f32, f32, f32), text: fn(f32) -> String, apply: fn(&mut Wishes, Option<f32>), color: Option<Color>, width: f32, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let (min, max, step) = range;
        let steps = (f64::from(min), f64::from(max), f64::from(step));
        let snapped = move |f: f32| keyboard::snap(f64::from(min + (max - min) * f), steps) as f32;
        let shown = mandara_ui::slider_model::held(&ElementId::Name(id.into())).map_or(value, snapped);
        let rtl = mandara_i18n::language().is_rtl();
        let view = cx.entity().downgrade();
        let slider = keyboard::key_row(div().id(SharedString::from(format!("{id}-keys"))), p)
            .flex_1()
            .min_w(px(0.0))
            .rounded(px(RADIUS_9_PX))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                if let Some(next) = keyboard::slider_key(&e.keystroke.key, rtl, f64::from(value), steps) {
                    cx.stop_propagation();
                    this.look_wish(|w| apply(w, Some(next as f32)), cx);
                }
            }))
            .child(mandara_ui::kit::slider_with_label(id, ((value - min) / (max - min)).clamp(0.0, 1.0), p, move |f| text(snapped(f)).into(), move |f, window, cx| {
                let _ = view.update(cx, |this, cx| this.look_wish(|w| apply(w, Some(snapped(f))), cx));
                mandara_ui::slider_model::next_frame(window)
            }));
        let auto = set.then(|| {
            key_target(chip(SharedString::from(format!("{id}-auto")), t("Automatic"), false, p), p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_wish(|w| apply(w, None), cx)))
        });
        let control = div()
            .w(px(width))
            .min_h(px(DIM_34_PX))
            .row()
            .items_center()
            .gap(px(SPACE_12_PX))
            .children(color.map(|c| div().size(px(DIM_22_PX)).flex_none().rounded_full().bg(c.hsla())))
            .child(slider)
            .child(div().w(px(DIM_44_PX)).flex_none().text_end().text_size(px(TEXT_12_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(p.on_surface_variant.hsla()).child(text(shown)))
            .children(auto);
        question(tr(label), control.into_any_element(), p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn you_can_go_back_a_bounded_way() {
        let mut m = Maker::default();
        let first = m.drawn().seed;
        assert_ne!(first, 0);
        assert!(m.past.is_empty());
        for seed in 1..=(PAST_MAX as u64 + 10) {
            m.go(seed);
        }
        assert_eq!(m.past.len(), PAST_MAX);
        m.go(m.seed);
        assert_eq!(m.past.back(), Some(&(PAST_MAX as u64 + 9)), "the same one again is no step");
    }

    #[test]
    fn a_look_is_drawn_once_until_something_changes() {
        let mut m = Maker::default();
        let first = m.drawn();
        assert!(Rc::ptr_eq(&first, &m.drawn()));
        m.wishes.dark = Some(!first.made.def.dark);
        let second = m.drawn();
        assert_eq!((second.seed, second.made.bar), (first.seed, first.made.bar));
        assert_ne!(second.made.def.dark, first.made.def.dark);
        for (seed, made) in &second.ideas {
            m.go(*seed);
            assert_eq!(m.drawn().made, *made, "an idea is what a click brings");
            m.palette(made);
        }
        assert!(m.palettes.len() <= 2 * IDEAS_MAX + 1);
    }

    #[test]
    fn every_bar_has_a_name() {
        for bar in Bar::ALL {
            assert!(!bar_name(bar).is_empty(), "{bar:?}");
        }
    }
}
