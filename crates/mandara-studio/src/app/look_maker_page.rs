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
//! before it and your answers; the drawn Looks, their palettes, the desktops'
//! pictures and their painter go ([`Maker::release`]).

use mandara_ui::components::glass::Lit as _;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    RenderImage, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Task, UniformListScrollHandle, Window, div, img,
    prelude::FluentBuilder as _, px, relative, uniform_list,
};
use mandara_config::components::ComponentPreset;
use mandara_config::desktop_cards;
use mandara_config::desktop::DesignLanguage;
use mandara_config::desktop_widgets::{DesktopWidget, WidgetKind};
use mandara_config::look_maker::{self as lm, Amount, Art, Bar, Colors, Corners, Feel, Fill, Made, Mood, Place, Wishes, YourBar, Zones};
use mandara_config::looks::{LookDef, LookVisualizer, aside};
use mandara_config::{BarPosition, ShellConfig};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk, tr};
use mandara_theme::{Color, MandaraPalette, SchemeVariant};
use mandara_ui::backdrop::paint::FontNames;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::lock::paint::TextPainter;
use mandara_ui::slider_model;
use mandara_ui::state::update_config;

use super::choice::{self, ChoiceItem};
use super::compositor_page::{button, chip, tip};
use super::grouped;
use super::keyboard::{self, key_target, key_target_in};
use super::language_page;
use super::looks_page::{keep_setup, keeps, mock, your_zones};
use super::looks_yours::Kept;
use super::popover::{self, Anchor, Appear, TriggerBounds};
use super::themes_page::{HERO_SPLIT_MIN_W_PX, palette_strip, section_head, strip_colors};
use super::{StudioView, form, looks_yours};
use crate::latest::Latest;
use crate::tokens::*;

/// Looks to go back to.
const PAST_MAX: usize = 64;
/// How long your changes rest before they reach the desktop you try them on.
const FOLLOW: Duration = Duration::from_millis(150);
/// The preview's share of the row beside the settings, and its shape.
const PREVIEW_SHARE: f32 = 0.56;
const PREVIEW_ASPECT: f32 = 0.6;
/// The height the mock's sizes are for.
const MOCK_H_PX: f32 = 150.0;
/// Pixels a logical one gets in a desktop's picture.
const PICTURE_DENSITY: f32 = 2.0;
/// The edge round it all while you try a Look on; it takes no room.
const TRYING_EDGE_PX: f32 = 2.0;
/// The ideas in one row: beside the settings, and on a narrow page.
const IDEAS_BESIDE: usize = 3;
const IDEA_GRID: CardGrid = CardGrid { min_w: 170.0, max_w: 380.0, gap: SPACE_10_PX };
const IDEAS_ACROSS: usize = 5;
/// Beside the longer style controls there is room for two rows.
const IDEAS_MAX: usize = 2 * IDEAS_BESIDE;
/// The width a mock at its own size is drawn for.
const MOCK_W_PX: f32 = 240.0;
/// A setting's row, and a picture to choose from.
const ROW_H_PX: f32 = 40.0;
const TILE_W_PX: f32 = 42.0;
const TILE_H_PX: f32 = 32.0;
const SWATCH_PX: f32 = 22.0;
/// The little screen in a picture, and the bar on it.
const SCREEN_W_PX: f32 = 26.0;
const SCREEN_H_PX: f32 = 18.0;
const SCREEN_BAR_PX: f32 = 4.0;
/// The menus' width and rows.
const MENU_W_PX: f32 = 224.0;
const MENU_ITEM_H_PX: f32 = 32.0;
const MENU_MAX_H_PX: f32 = 340.0;
const MENU_PAGE: usize = 8;
const MENU_VALUE_MAX_W_PX: f32 = 190.0;
/// A slider's track and knob, and the pieces a rainbow is drawn in.
const TRACK_H_PX: f32 = 8.0;
const KNOB_PX: f32 = 18.0;
const KNOB_EDGE_PX: f32 = 3.0;
const RAINBOW: usize = 12;
/// The lightness and strength colors are shown at.
const SHOWN_L: f32 = 0.7;
const SHOWN_C: f32 = 0.14;
const NAME_FIELD: &str = "look-maker-name";

type PaletteKey = ([u8; 4], SchemeVariant, bool);
/// What a desktop's picture depends on: the Look, your own widgets where it
/// leaves them, the preview's size, the fonts and the language.
#[derive(Clone)]
struct PictureKey {
    made: Arc<Made>,
    /// What the desktop is made of with it on.
    worn: DesignLanguage,
    yours: Option<Arc<[DesktopWidget]>>,
    size: (u32, u32),
    fonts: FontNames,
    language: &'static str,
}

impl PartialEq for PictureKey {
    fn eq(&self, other: &Self) -> bool {
        // A Look is drawn once until something changes ([`Maker::drawn`]).
        let same = match (&self.yours, &other.yours) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same && Arc::ptr_eq(&self.made, &other.made) && self.size == other.size && self.worn == other.worn && self.language == other.language && self.fonts == other.fonts
    }
}

/// A Look's widgets as the desktop paints them, and where they sit (logical
/// px).
struct Picture {
    image: Arc<RenderImage>,
    at: (f32, f32, f32, f32),
}

/// One of the previews: the large one, or an idea.
#[derive(Default)]
struct Slot {
    jobs: Latest<PictureKey>,
    picture: Option<Picture>,
}

/// What you have where the Look is to leave it: the previews show it.
struct Yours {
    bar: YourBar,
    items: Zones,
    widgets: Arc<[DesktopWidget]>,
}

impl Yours {
    fn of(cfg: &ShellConfig) -> Self {
        Self { bar: YourBar::of(cfg), items: your_zones(cfg.bar()), widgets: Self::in_sight(cfg).into() }
    }

    /// The widgets on your desktop, unless they are hidden.
    fn in_sight(cfg: &ShellConfig) -> &[DesktopWidget] {
        if cfg.desktop.widgets.hidden { &[] } else { &cfg.desktop.widgets.items }
    }

    /// Up to date with `cfg`. The same widgets stay the same, so nothing is
    /// painted again for them.
    fn refresh(&mut self, cfg: &ShellConfig) {
        (self.bar, self.items) = (YourBar::of(cfg), your_zones(cfg.bar()));
        if *self.widgets != *Self::in_sight(cfg) {
            self.widgets = Self::in_sight(cfg).into();
        }
    }
}

/// The Look on show and the ideas beside it.
struct Drawn {
    seed: u64,
    wishes: Wishes,
    made: Arc<Made>,
    ideas: Vec<(u64, Arc<Made>)>,
}

#[derive(Default)]
pub(super) struct Maker {
    /// 0: none drawn yet.
    seed: u64,
    past: VecDeque<u64>,
    wishes: Wishes,
    /// While something of yours is to stay.
    yours: Option<Yours>,
    /// The style controls instead of the questions.
    style: bool,
    /// What was last said over the Looks is about this one (it was saved, or
    /// something went wrong).
    told: bool,
    /// This one is being saved: pressing Save again makes no second copy.
    saving: Option<u64>,
    /// How many were asked for: each its number.
    saves: u64,
    /// The Look of yours this one was saved as: Save renames it now.
    saved: Option<String>,
    /// The name last suggested in the field, which another one may replace,
    /// and what it was suggested for.
    suggested: String,
    named: Option<(String, u64, u64)>,
    /// Another name was asked for (0: the Look's own), and how many Looks
    /// were saved from here (their names are taken).
    roll: u64,
    kept: u64,
    /// The open menu, and where each menu's button is.
    menu: Option<Menu>,
    triggers: Vec<(&'static str, TriggerBounds)>,
    drawn: Option<Rc<Drawn>>,
    palettes: Vec<(PaletteKey, MandaraPalette)>,
    /// The large preview's desktop, then the ideas'.
    slots: [Slot; 1 + IDEAS_MAX],
    /// One picture is painted at a time, the large one first: whose turn it
    /// is counts up when all are let go of.
    painting: Option<u64>,
    turn: u64,
    painter: Option<TextPainter>,
    /// The change on its way to the desktop (replaced, so cancelled, by the next).
    follow: Option<Task<()>>,
}

/// What a menu offers: each option with what it does to your wishes.
type Options = Rc<[(SharedString, bool, Wish)]>;

struct Menu {
    id: &'static str,
    options: Options,
    cursor: usize,
    appear: Appear,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// What had the keyboard before.
    back: Option<FocusHandle>,
}

impl Maker {
    /// Lets go of everything drawn (another tab or page, or a hidden window).
    pub(super) fn release(&mut self, cx: &mut App) {
        self.drawn = None;
        self.palettes = Vec::new();
        self.painter = None;
        self.menu = None;
        self.triggers = Vec::new();
        self.named = None;
        self.yours = None;
        self.painting = None;
        self.turn += 1;
        for slot in &mut self.slots {
            slot.jobs.abort();
            if let Some(old) = slot.picture.take() {
                cx.drop_image(old.image, None);
            }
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
        self.roll = 0;
        self.changed();
    }

    /// The Look on show is another one now: nothing was said of it yet, and
    /// it is saved nowhere.
    fn changed(&mut self) {
        self.told = false;
        self.saving = None;
        if self.saved.take().is_some() {
            self.kept += 1;
        }
    }

    /// The Look on show is being saved: the number of this save.
    fn save_begins(&mut self) -> u64 {
        self.saves += 1;
        self.saving = Some(self.saves);
        self.saves
    }

    /// The save numbered `save` wrote the Look `id` of yours. Nothing to
    /// note when another one is on show by now.
    pub(super) fn kept_as(&mut self, save: u64, id: &str) {
        if self.saving == Some(save) {
            self.saving = None;
            self.saved = Some(id.to_owned());
        }
    }

    fn trigger(&mut self, id: &'static str) -> TriggerBounds {
        if let Some((_, bounds)) = self.triggers.iter().find(|(k, _)| *k == id) {
            return bounds.clone();
        }
        let bounds = TriggerBounds::default();
        self.triggers.push((id, bounds.clone()));
        bounds
    }

    fn drawn(&mut self) -> Rc<Drawn> {
        if self.seed == 0 {
            self.seed = fresh_seed();
        }
        match &self.drawn {
            Some(d) if d.seed == self.seed && d.wishes == self.wishes => d.clone(),
            _ => {
                let ideas = (0..IDEAS_MAX as u64).map(|n| lm::variation(self.seed, n)).map(|seed| (seed, Arc::new(lm::make(seed, &self.wishes)))).collect();
                let d = Rc::new(Drawn { seed: self.seed, wishes: self.wishes, made: Arc::new(lm::make(self.seed, &self.wishes)), ideas });
                self.drawn = Some(d.clone());
                d
            }
        }
    }

    /// The widgets you have, where `made` leaves them.
    fn your_widgets(&self, made: &Made) -> Option<&[DesktopWidget]> {
        self.yours.as_ref().filter(|_| made.kept.widgets).map(|y| &*y.widgets)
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

/// What an art direction is called.
fn art_name(art: Art) -> &'static str {
    match art {
        Art::LiquidGlass => tk("Liquid glass"),
        Art::Aurora => tk("Aurora"),
        Art::Comic => tk("Comic book"),
        Art::Editorial => tk("Magazine"),
        Art::Bauhaus => tk("Bauhaus"),
        Art::Swiss => tk("Swiss poster"),
        Art::Deco => tk("Art deco"),
        Art::Botanical => tk("Botanical"),
        Art::Zen => tk("Zen"),
        Art::Terminal => tk("Terminal"),
        Art::Scrapbook => tk("Scrapbook"),
        Art::Windows => tk("Retro windows"),
        Art::Synthwave => tk("Synthwave"),
        Art::Observatory => tk("Observatory"),
        Art::Blueprint => tk("Blueprint"),
        Art::Seaside => tk("Seaside"),
        Art::Neon => tk("Neon"),
        Art::Paper => tk("Paper"),
        Art::Monolith => tk("Monolith"),
        Art::Mashrabiya => tk("Mashrabiya"),
        Art::Skyline => tk("Skyline"),
        Art::CutPaper => tk("Cut paper"),
        Art::Porcelain => tk("Porcelain"),
        Art::Desert => tk("Desert"),
        Art::Tonal => tk("Bold tonal"),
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

/// Paints the desktop of `key`, all but its cards.
fn paint_desktop(key: &PictureKey, palette: &MandaraPalette, text: &mut TextPainter) -> Option<(image::RgbaImage, (u32, u32))> {
    let mut widgets = key.yours.as_deref().unwrap_or(&key.made.widgets).to_vec();
    // (Yours are where you read them already.)
    if key.yours.is_none() && mandara_i18n::language().is_rtl() {
        for w in &mut widgets {
            w.place.anchor = w.place.anchor.mirrored();
            w.place.x = -w.place.x;
        }
    }
    let language = key.worn;
    let widgets: Vec<_> = widgets.into_iter().filter(|w| w.enabled).map(|w| w.in_language(language)).collect();
    text.set_fallbacks(&key.fonts.arabic, &key.fonts.fallbacks);
    let safe = keeps(&key.made.def).scaled(key.size.1 as f32 / MOCK_H_PX);
    let picture = mandara_ui::backdrop::widgets::gallery::desktop(&widgets, language == DesignLanguage::Material, key.size, safe, &key.fonts, palette, text);
    text.release_glyphs();
    picture
}

/// `made` for the mock, without what its picture shows already. `yours`: the
/// widgets you have, where they stay.
fn cards_only(made: &Made, yours: Option<&[DesktopWidget]>) -> LookDef {
    let mut def = made.def;
    (def.monitor, def.decoration) = (None, None);
    let calendar = |widgets: &[DesktopWidget]| widgets.iter().find(|w| w.enabled && matches!(&w.kind, WidgetKind::Card(c) if c.card == desktop_cards::CALENDAR)).map(|w| w.place.anchor);
    def.calendar = match yours {
        Some(yours) => calendar(yours),
        None => def.calendar.filter(|_| calendar(&made.widgets).is_some()),
    };
    def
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
            self.look_maker.changed();
            self.look_follow(cx);
            cx.notify();
        }
    }

    /// Keeps what you have up to date where the Look leaves it, and tells
    /// the Look of your bar.
    fn look_yours(&mut self, cfg: &ShellConfig, cx: &mut Context<Self>) {
        let maker = &mut self.look_maker;
        let kept = maker.wishes.kept();
        if !kept.any() {
            maker.yours = None;
            return;
        }
        // The desktop shows the one you are trying on until it follows.
        let on_show = lm::trying(cfg).is_none() || cfg.looks.kept == kept;
        match &mut maker.yours {
            Some(yours) if on_show => yours.refresh(cfg),
            Some(_) => {}
            None if on_show => maker.yours = Some(Yours::of(cfg)),
            None => maker.yours = Some(lm::put_back(cfg).as_ref().map_or_else(|_| Yours::of(cfg), Yours::of)),
        }
        if let Some(bar) = maker.yours.as_ref().filter(|_| kept.bars).map(|y| y.bar) {
            self.look_wish(|w| w.your_bar = Some(bar), cx);
        }
    }

    /// Leaves your bars, your widgets or both as they are, or not.
    fn look_leave(&mut self, bars: bool, widgets: bool, cx: &mut Context<Self>) {
        // Read again, from before the one you are trying on.
        self.look_maker.yours = None;
        let bar = YourBar::of(mandara_ui::state::config(cx).read(cx).get());
        self.look_wish(|w| (w.your_bar, w.your_widgets) = (bars.then(|| w.your_bar.unwrap_or(bar)), widgets), cx);
    }

    fn look_go(&mut self, seed: u64, cx: &mut Context<Self>) {
        self.look_maker.go(seed);
        self.look_follow(cx);
        cx.notify();
    }

    fn look_back(&mut self, cx: &mut Context<Self>) {
        if let Some(seed) = self.look_maker.past.pop_back() {
            self.look_maker.seed = seed;
            self.look_maker.roll = 0;
            self.look_maker.changed();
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
        let mut cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        if lm::trying(&cfg).is_none() {
            match keep_setup(&cfg, cx) {
                Kept::Failed => return,
                // What you changed on a built-in Look is one of yours now:
                // that is the one you go back to.
                Kept::As(id) => Arc::make_mut(&mut cfg).looks.active = id,
                Kept::Nothing => {}
            }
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
    /// is now, or the one on show. Saved already, it gets the name in the
    /// field.
    fn look_save(&mut self, cx: &mut Context<Self>) {
        let typed = form::value(NAME_FIELD, cx);
        if let Some(id) = self.look_maker.saved.clone().filter(|id| looks_yours::name_of(id, cx).is_some()) {
            if !typed.is_empty() {
                self.look_maker.told = true;
                self.look_maker.suggested.clone_from(&typed);
                Self::looks_rename_to(id, typed, cx);
            }
            return;
        }
        let failed = looks_yours::said(cx).is_some_and(|(_, error)| error);
        if self.look_maker.saving.is_some() && !failed {
            return;
        }
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        let drawn = self.look_maker.drawn();
        looks_yours::hush(cx);
        self.look_maker.told = true;
        let save = self.look_maker.save_begins();
        let name = looks_yours::free_name(if typed.is_empty() { &drawn.made.name } else { &typed }, cx);
        // The next Look brings a name of its own again.
        self.look_maker.suggested.clone_from(&name);
        form::fill(NAME_FIELD, &name, cx);
        if lm::trying(&cfg).is_some() {
            // A change still on its way goes along.
            if self.look_maker.follow.take().is_some_and(|task| !task.is_ready()) {
                self.look_try_on(cx);
            }
            Self::looks_save_new(Some((name, save)), cx);
        } else {
            Self::looks_save_made(drawn.made.look(&name, cfg.looks.keep_components, &looks_yours::today()), save, cx);
        }
        cx.notify();
    }

    /// Another name for the Look on show.
    fn look_another_name(&mut self, cx: &mut Context<Self>) {
        self.look_maker.roll = fresh_seed();
        self.look_maker.suggested = form::value(NAME_FIELD, cx);
        cx.notify();
    }

    /// Keeps the name field up to date: a name of your own stays, a
    /// suggested one gives way to the next.
    fn look_suggest(&mut self, made: &Made, cx: &mut Context<Self>) {
        let maker = &self.look_maker;
        let now = (made.name.clone(), maker.roll, maker.kept);
        if maker.named.as_ref() == Some(&now) {
            return;
        }
        let roll = if maker.roll == 0 { maker.seed } else { maker.roll };
        let name = made.another_name(roll, &looks_yours::names(cx));
        let typed = form::value(NAME_FIELD, cx);
        if typed.is_empty() || typed == self.look_maker.suggested {
            form::fill(NAME_FIELD, &name, cx);
        }
        self.look_maker.suggested = name;
        self.look_maker.named = Some(now);
    }

    /// The picture of `made`'s desktop for the preview `slot` of `size`
    /// (logical px), painted in the background; the last one stays until the
    /// new one is in.
    fn look_desktop(&mut self, slot: usize, made: &Arc<Made>, palette: &MandaraPalette, size: (f32, f32), cfg: &ShellConfig, cx: &mut Context<Self>) -> AnyElement {
        let t = &cfg.typography;
        let mut fonts = FontNames::new(made.def.ui_font, made.def.display_font, &t.arabic_font, &t.mono_font);
        fonts.fallbacks = t.fallback_fonts.clone();
        let pixels = ((size.0 * PICTURE_DENSITY) as u32, (size.1 * PICTURE_DENSITY) as u32);
        let maker = &mut self.look_maker;
        let yours = maker.yours.as_ref().filter(|_| made.kept.widgets).map(|y| y.widgets.clone());
        maker.slots[slot].jobs.set(Some(PictureKey { made: made.clone(), worn: made.worn(cfg.looks.keep_components), yours, size: pixels, fonts, language: mandara_i18n::language().code() }));
        let request = if maker.painting.is_none() { maker.slots[slot].jobs.begin() } else { None };
        if let Some(request) = request {
            let turn = maker.turn;
            maker.painting = Some(turn);
            let (key, palette) = (request.key.clone(), palette.clone());
            let mut painter = maker.painter.take().unwrap_or_default();
            let job = cx.background_executor().spawn(async move {
                let picture = paint_desktop(&key, &palette, &mut painter);
                (picture, painter)
            });
            cx.spawn(async move |this, cx| {
                let (picture, painter) = job.await;
                let _ = this.update(cx, |this, cx| {
                    let maker = &mut this.look_maker;
                    // Released meanwhile: the painter goes too.
                    if maker.painting != Some(turn) {
                        return;
                    }
                    maker.painting = None;
                    maker.painter = Some(painter);
                    if maker.slots[slot].jobs.finish(request) {
                        let new = picture.map(|(picture, (x, y))| {
                            let (w, h) = picture.dimensions();
                            let at = (x as f32, y as f32, w as f32, h as f32);
                            Picture { at: (at.0 / PICTURE_DENSITY, at.1 / PICTURE_DENSITY, at.2 / PICTURE_DENSITY, at.3 / PICTURE_DENSITY), image: mandara_ui::backdrop::widgets::render_image(picture) }
                        });
                        if let Some(old) = std::mem::replace(&mut maker.slots[slot].picture, new) {
                            cx.drop_image(old.image, None);
                        }
                    }
                    // And the next one's turn.
                    cx.notify();
                });
            })
            .detach();
        }
        let Some(picture) = &self.look_maker.slots[slot].picture else { return div().into_any_element() };
        let (x, y, w, h) = picture.at;
        img(picture.image.clone()).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).into_any_element()
    }

    fn look_maker_section(&mut self, cfg: &ShellConfig, p: &MandaraPalette, display: SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        Self::looks_type_name(window, cx);
        // Your wallpaper's colour comes once it has been read.
        if self.look_maker.wishes.colors == Some(Colors::Wallpaper) {
            let lead = super::themes_page::wallpaper_now(cfg).and_then(|path| self.wallpaper_assets(&path, cx).1.first().copied());
            self.look_wish(|w| w.wallpaper = lead.map(|c| (c.chroma(), c.hue())), cx);
        }
        self.look_yours(cfg, cx);
        let drawn = self.look_maker.drawn();
        let trying = lm::trying(cfg).is_some();
        let head = section_head(
            t("Make a new look"),
            t("Answer a few questions or set the style yourself; the rest is a surprise. There is always another one, and nothing is saved until you press Save."),
            Vec::new(),
            display,
            p,
        );
        let column_w = self.page.column_w - 2.0 * SPACE_16_PX;
        let split = self.page.column_w >= HERO_SPLIT_MIN_W_PX;
        let w = if split { ((column_w - 2.0 * SPACE_20_PX) * PREVIEW_SHARE).floor() } else { column_w };
        let stage = self.look_stage(cfg, &drawn, trying, w, p, cx);
        let ideas = self.look_ideas(cfg, &drawn, w, split, p, cx);
        let controls = self.look_controls(cfg, &drawn, p, cx);
        let menu = self.look_menu_layer(p, window, cx);
        let line = grouped::hairline(p);
        let left = div().w(px(w)).flex_none().row().flex_col().gap(px(SPACE_18_PX)).child(stage);
        let body = div().row().map(|el| {
            if split {
                el.items_stretch()
                    .gap(px(SPACE_20_PX))
                    .child(left.child(ideas))
                    .child(div().w(px(BORDER_1_PX)).flex_none().bg(line))
                    .child(div().flex_1().min_w(px(0.0)).child(controls))
            } else {
                el.flex_col().gap(px(SPACE_20_PX)).child(left).child(controls).child(ideas)
            }
        });
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_14_PX))
            .child(head)
            .child(
                div()
                    .rounded(px(RADIUS_26_PX))
                    .bg(p.surface_container.hsla())
                    .when(trying, |el| el.border(px(TRYING_EDGE_PX)).border_color(p.primary.hsla()).m(px(-TRYING_EDGE_PX)))
                    .p(px(SPACE_16_PX))
                    .child(body),
            )
            .children(menu)
            .into_any_element()
    }

    /// The large preview, and under it what you can do with the Look: another
    /// one, trying it on, and saving it under a name.
    fn look_stage(&mut self, cfg: &ShellConfig, drawn: &Drawn, trying: bool, w: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let made = &drawn.made;
        let h = (w * PREVIEW_ASPECT).floor();
        let palette = self.look_maker.palette(made);
        let desktop = self.look_desktop(0, made, &palette, (w, h), cfg, cx);
        let items = self.look_maker.yours.as_ref().filter(|_| made.kept.bars).map_or(&made.items, |y| &y.items);
        let preview = div().w_full().h(px(h)).flex_none().child(mock(&cards_only(made, self.look_maker.your_widgets(made)), made.worn(cfg.looks.keep_components), &palette, cfg, h / MOCK_H_PX, Some(desktop), Some(items)));
        let field = form::input(NAME_FIELD, tk("Name"), false, cx);
        self.look_suggest(made, cx);
        let typed = form::value(NAME_FIELD, cx);
        let name = self.look_maker.saved.clone().and_then(|id| looks_yours::name_of(&id, cx));
        if name.is_none() && self.look_maker.saved.is_some() {
            // Deleted meanwhile: it can be saved again.
            self.look_maker.changed();
        }
        let told = self.look_maker.told.then(|| looks_yours::said(cx)).flatten();
        let failed = told.as_ref().is_some_and(|(_, error)| *error);

        let key = |el: gpui::Stateful<gpui::Div>, filled: bool| key_target_in(el, if filled { p.on_primary } else { p.primary }).role(gpui::Role::Button);
        let new = key(button("look-maker-new", "dice", t("New look"), true, p), true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_go(fresh_seed(), cx)));
        let back = (!self.look_maker.past.is_empty()).then(|| glyph_button("look-maker-back", "undo", t("Previous"), p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_back(cx))));
        let wear = if trying {
            key(button("look-maker-put-back", "close", t("Put back"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_put_back(cx)))
        } else {
            key(button("look-maker-try", "eye", t("Try it on"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_try_on(cx)))
        };
        let save = match &name {
            Some(name) if *name == typed || typed.is_empty() => button("look-maker-saved", "check", t("Saved"), false, p).opacity(ALPHA_55).cursor_default(),
            Some(_) => key(button("look-maker-rename", "pencil", t("Rename"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_save(cx))),
            None => key(button("look-maker-save", "check", t("Save"), false, p), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_save(cx))),
        };
        let another = glyph_button("look-maker-name-dice", "refresh", t("Another name"), p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_another_name(cx)));

        let (mark, tone) = if trying {
            (t("Trying it on"), p.primary)
        } else if name.is_some() {
            (t("Saved"), p.success_emerald)
        } else {
            (t("Not saved"), p.on_surface_variant)
        };
        let note = match told {
            Some((text, _)) => text,
            None if trying && cfg.desktop.widgets.aside.iter().any(|a| a.look == aside::SHARED && !a.widgets.is_empty()) => {
                t("On your desktop now, not saved. Your own desktop widgets are set aside and come back with your setup.").to_string()
            }
            None if trying => t("On your desktop now, not saved. Changes here follow on the desktop.").to_string(),
            None => t("Only a preview: your desktop stays as it is.").to_string(),
        };
        let line = || div().w_full().row().items_center().gap(px(SPACE_8_PX));
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(preview)
            .child(
                line()
                    .child(grouped::status(mark, tone, p))
                    .child(div().flex_1())
                    .child(div().w(px(DIM_120_PX)).flex_none().child(palette_strip(&strip_colors(&palette), DIM_10_PX, DIM_5_PX))),
            )
            .child(line().child(new).children(back).child(div().flex_1()).child(wear))
            .child(line().child(div().flex_1().min_w(px(0.0)).child(field)).child(another).child(save))
            // Last, so a longer note never moves the buttons.
            .child(
                div()
                    .w_full()
                    .text_size(px(TEXT_12_PX))
                    .line_height(px(LEADING_17_PX))
                    .text_color(if failed { p.urgent_coral } else { p.on_surface_variant }.hsla())
                    .child(mandara_ui::bidi::paragraph(note)),
            )
            .into_any_element()
    }

    /// Others the same wishes give; a click brings one to the front.
    fn look_ideas(&mut self, cfg: &ShellConfig, drawn: &Drawn, w: f32, beside: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let across = if beside { IDEAS_BESIDE } else { super::grid::fit(w, IDEA_GRID).at_most(IDEAS_ACROSS).cols.max(2) };
        let count = if beside && self.look_maker.style { IDEAS_MAX } else { across };
        let each = (w - (across - 1) as f32 * IDEA_GRID.gap) / across as f32;
        let mut cards = Vec::with_capacity(count);
        for (i, (seed, made)) in drawn.ideas.iter().take(count).enumerate() {
            let palette = self.look_maker.palette(made);
            let seed = *seed;
            let k = (each / MOCK_W_PX).min(1.0);
            let desktop = self.look_desktop(1 + i, made, &palette, (each, MOCK_H_PX * k), cfg, cx);
            cards.push(
                key_target(div().id(("look-idea", i)), p)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(made.name.clone()))
                    .w(px(each))
                    .flex_none()
                    .rounded(px(RADIUS_14_PX))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .cursor_pointer()
                    .hover(|s| s.opacity(ALPHA_88))
                    .child(mock(&cards_only(made, self.look_maker.your_widgets(made)), made.worn(cfg.looks.keep_components), &palette, cfg, k, Some(desktop), None))
                    .child(div().w_full().px(px(SPACE_4_PX)).truncate().text_start().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(made.name.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_go(seed, cx))),
            );
        }
        let mut rows = Vec::with_capacity(count.div_ceil(across));
        while !cards.is_empty() {
            let rest = cards.split_off(across.min(cards.len()));
            rows.push(div().row().gap(px(IDEA_GRID.gap)).children(std::mem::replace(&mut cards, rest)));
        }
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(div().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).child(mandara_ui::bidi::paragraph(t("More ideas"))))
            .children(rows)
            .into_any_element()
    }

    /// The questions or the style controls, and starting over.
    fn look_controls(&mut self, cfg: &ShellConfig, drawn: &Drawn, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let style = self.look_maker.style;
        let tab = |id: &'static str, label: &'static str, on: bool, this: &Context<Self>| {
            ChoiceItem::new(id, label, style == on, this.listener(move |this, _: &ClickEvent, window, cx| {
                this.look_maker.style = on;
                this.look_menu_close(window, cx);
                cx.notify();
            }))
        };
        let tabs = vec![tab("look-maker-questions", t("Questions"), false, cx), tab("look-maker-style", t("Style"), true, cx)];
        let tabs = choice::segmented(choice::Room::under(self.page.column_w), &choice::SETTING_CHOICE, tabs, p);
        let changed = Wishes { wallpaper: None, ..self.look_maker.wishes } != Wishes::default();
        let reset = changed.then(|| {
            key_target(chip("look-maker-reset", t("Start over"), false, p), p).child(icon("undo", ICON_12_PX, p.primary)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_wish(|w| *w = Wishes::default(), cx)))
        });
        let groups = if style { self.look_style(cfg, drawn, p, cx) } else { self.look_questions(cfg, p, cx) };
        let line = grouped::hairline(p);
        let mut body = div().w_full().row().flex_col();
        for (i, rows) in groups.into_iter().enumerate() {
            if i > 0 {
                body = body.child(div().w_full().h(px(BORDER_1_PX)).my(px(SPACE_6_PX)).bg(line));
            }
            body = body.children(rows);
        }
        div()
            .w_full()
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(div().min_h(px(DIM_34_PX)).row().flex_wrap().items_center().justify_between().gap(px(SPACE_10_PX)).child(tabs).children(reset))
            .child(body)
            .into_any_element()
    }

    /// A choice made from pictures: the label and the current answer over
    /// them.
    fn look_tiles(&self, id: &'static str, label: &'static str, round: bool, tiles: Vec<(Choice, AnyElement)>, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let answer = tiles.iter().find(|((_, on, _), _)| *on).map(|((name, ..), _)| name.clone()).unwrap_or_default();
        let hover = p.on_surface.with_alpha(ALPHA_6);
        let tiles = tiles.into_iter().enumerate().map(|(i, ((name, on, apply), art))| {
            let el = div()
                .id((id, i))
                .flex_none()
                .h(px(TILE_H_PX))
                .w(px(if round { TILE_H_PX } else { TILE_W_PX }))
                .map(|el| if round { el.rounded_full() } else { el.rounded(px(RADIUS_9_PX)) })
                .border_2()
                .border_color(if on { p.primary } else { p.primary.with_alpha(0.0) }.hsla())
                .when(!round, |el| el.bg(if on { p.primary.with_alpha(ALPHA_12) } else { p.on_surface.with_alpha(ALPHA_5) }.hsla()))
                .when(!on, |el| el.hover(move |s| s.bg(hover.hsla())))
                .row()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(name.clone())
                .tooltip(tip(name, p))
                .child(art)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let apply = apply.clone();
                    this.look_wish(move |w| apply(w), cx);
                }));
            key_target(el, p)
        });
        div()
            .w_full()
            .py(px(SPACE_9_PX))
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .w_full()
                    .row()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(row_label(tr(label)))
                    .child(div().flex_none().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(answer)),
            )
            .child(div().row().flex_wrap().gap(px(SPACE_6_PX)).children(tiles))
            .into_any_element()
    }

    /// A choice made from a menu. `shown` is what the Look has, `set` tells
    /// that you chose it.
    fn look_menu(&mut self, id: &'static str, label: &'static str, options: Vec<Choice>, shown: SharedString, set: bool, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let open = self.look_maker.menu.as_ref().is_some_and(|m| m.id == id && m.appear.is_open());
        let options: Options = options.into();
        let hover = p.on_surface.with_alpha(ALPHA_8);
        let spoken = format!("{}: {shown}", tr(label));
        let el = div()
            .id(id)
            .relative()
            .flex_none()
            .max_w(px(MENU_VALUE_MAX_W_PX))
            .h(px(DIM_28_PX))
            .px(px(SPACE_10_PX))
            .rounded(px(RADIUS_8_PX))
            .bg(p.on_surface.with_alpha(if open { ALPHA_10 } else { ALPHA_5 }).hsla())
            .hover(move |s| s.bg(hover.hsla()))
            .lit_button(DIM_28_PX)
            .row()
            .items_center()
            .gap(px(SPACE_6_PX))
            .cursor_pointer()
            .text_size(px(TEXT_12_5_PX))
            .text_color(if set { p.on_surface } else { p.on_surface_variant }.hsla())
            .child(self.look_maker.trigger(id).tracker())
            .child(div().min_w(px(0.0)).truncate().child(shown))
            .child(icon("chevron-down", ICON_11_PX, p.on_surface_variant))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(spoken))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.look_menu_toggle(id, options.clone(), window, cx)));
        setting_row(tr(label), key_target(el, p))
    }

    fn look_menu_toggle(&mut self, id: &'static str, options: Options, window: &mut Window, cx: &mut Context<Self>) {
        if self.look_maker.menu.as_ref().is_some_and(|m| m.id == id && m.appear.is_open()) {
            self.look_menu_close(window, cx);
            return;
        }
        let cursor = options.iter().position(|(_, on, _)| *on).unwrap_or(0);
        let mut appear = Appear::default();
        appear.open();
        let back = window.focused(cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(cursor, ScrollStrategy::Center);
        self.look_maker.menu = Some(Menu { id, options, cursor, appear, scroll, focus, back });
        cx.notify();
    }

    fn look_menu_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.look_maker.menu {
            menu.appear.close();
            if menu.focus.is_focused(window)
                && let Some(back) = menu.back.take()
            {
                back.focus(window, cx);
            }
            cx.notify();
        }
    }

    fn look_menu_choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let apply = self.look_maker.menu.as_ref().and_then(|m| m.options.get(at)).map(|(.., apply)| apply.clone());
        if let Some(apply) = apply {
            self.look_wish(move |w| apply(w), cx);
        }
        self.look_menu_close(window, cx);
    }

    /// The open menu, over everything.
    fn look_menu_layer(&mut self, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reduce = mandara_ui::state::config(cx).read(cx).get().motion.reduce_motion;
        let menu = self.look_maker.menu.as_mut()?;
        let Some(appear) = menu.appear.frame(reduce, window) else {
            self.look_maker.menu = None;
            return None;
        };
        let (id, options, scroll, focus, cursor) = (menu.id, menu.options.clone(), menu.scroll.clone(), menu.focus.clone(), menu.cursor);
        let trigger = self.look_maker.trigger(id);
        let bounds = trigger.get()?;
        let pad = 2.0 * SPACE_6_PX;
        let count = options.len();
        let height = (count as f32 * MENU_ITEM_H_PX).min(MENU_MAX_H_PX);
        let (x, w) = (f32::from(bounds.origin.x), f32::from(bounds.size.width));
        let rtl = mandara_i18n::language().is_rtl();
        // Against the end of its button, where the values are.
        let x = if rtl { x + MENU_W_PX - w } else { x + w - MENU_W_PX };
        let anchor = Anchor::place((x, f32::from(bounds.origin.y), w, f32::from(bounds.size.height)), height + pad, f32::from(window.viewport_size().height), rtl);
        let height = height.min((anchor.max_h - pad).max(MENU_ITEM_H_PX));
        let palette = p.clone();
        let items = cx.processor(move |_: &mut Self, range: std::ops::Range<usize>, _, cx| {
            let p = &palette;
            range
                .filter_map(|at| options.get(at).map(|(label, on, _)| (at, label.clone(), *on)))
                .map(|(at, label, on)| {
                    let hover = p.on_surface.with_alpha(ALPHA_6);
                    div()
                        .id(("look-menu-item", at))
                        .w_full()
                        .h(px(MENU_ITEM_H_PX))
                        .px(px(SPACE_10_PX))
                        .rounded(px(RADIUS_8_PX))
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .cursor_pointer()
                        .text_size(px(TEXT_13_PX))
                        .text_color(if on { p.primary } else { p.on_surface }.hsla())
                        .when(at == cursor, |el| el.bg(p.primary.with_alpha(ALPHA_14).hsla()))
                        .when(at != cursor, |el| el.hover(move |s| s.bg(hover.hsla())))
                        .child(div().flex_none().w(px(ICON_14_PX)).when(on, |el| el.child(icon("check", ICON_14_PX, p.primary))))
                        .child(div().flex_1().min_w(px(0.0)).truncate().text_start().child(label))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.look_menu_choose(at, window, cx)))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        let bar = {
            let handle = scroll.0.borrow().base_handle.clone();
            mandara_ui::scrollbar::overlay_scrollbar(&handle, &mandara_ui::scrollbar::keyed_state("look-menu"), p)
        };
        let panel = popover::surface(MENU_W_PX, p)
            .p(px(SPACE_6_PX))
            .track_focus(&focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let next = match event.keystroke.key.as_str() {
                    "escape" | "tab" => {
                        this.look_menu_close(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "enter" | "space" => {
                        this.look_menu_choose(cursor, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "down" => cursor + 1,
                    "up" => cursor.saturating_sub(1),
                    "pagedown" => cursor + MENU_PAGE,
                    "pageup" => cursor.saturating_sub(MENU_PAGE),
                    "home" => 0,
                    "end" => count,
                    _ => return,
                }
                .min(count.saturating_sub(1));
                if let Some(menu) = &mut this.look_maker.menu {
                    menu.cursor = next;
                    menu.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().relative().h(px(height)).child(uniform_list("look-menu-items", count, items).size_full().track_scroll(&scroll)).child(bar));
        let me = cx.entity().downgrade();
        Some(popover::layer("look-menu", anchor, appear, panel, move |window, cx| {
            // A press on its button toggles it itself.
            if !trigger.get().is_some_and(|b| b.contains(&window.mouse_position())) {
                let _ = me.update(cx, |this, cx| this.look_menu_close(window, cx));
            }
        }))
    }

    fn look_questions(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &Context<Self>) -> Vec<Vec<AnyElement>> {
        let w = self.look_maker.wishes;
        /// "Surprise me", then the answers.
        fn answers<T: Copy + PartialEq + 'static>(now: Option<T>, all: &[(T, &'static str)], set: fn(&mut Wishes, Option<T>)) -> Vec<Choice> {
            let open = (t("Surprise me").into(), now.is_none(), wish(move |w| set(w, None)));
            std::iter::once(open).chain(all.iter().map(|&(v, name)| (tr(name).into(), now == Some(v), wish(move |w| set(w, Some(v)))))).collect()
        }
        fn pictured(choices: Vec<Choice>, art: Vec<AnyElement>, p: &MandaraPalette) -> Vec<(Choice, AnyElement)> {
            let ink = if choices.first().is_some_and(|(_, on, _)| *on) { p.primary } else { p.on_surface_variant };
            choices.into_iter().zip(std::iter::once(icon("dice", ICON_15_PX, ink).into_any_element()).chain(art)).collect()
        }
        let moods = [
            (Mood::Calm, tk("Calm")),
            (Mood::Lively, tk("Lively")),
            (Mood::Focused, tk("Focused")),
            (Mood::Elegant, tk("Elegant")),
            (Mood::Playful, tk("Playful")),
            (Mood::Retro, tk("Retro")),
        ];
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
        let color_art = colors.iter().map(|&(c, _)| color_art(c, p)).collect();
        let places = [(Place::Top, tk("At the top")), (Place::Bottom, tk("At the bottom")), (Place::Side, tk("Along a side")), (Place::Hidden, tk("Out of sight"))];
        let place_art = vec![screen(Some(BarPosition::Top), p), screen(Some(BarPosition::Bottom), p), screen(Some(BarPosition::Left), p), screen(None, p)];
        let amounts = [(Amount::Nothing, tk("Only my wallpaper")), (Amount::Clock, tk("A clock")), (Amount::Few, tk("A few things")), (Amount::Everything, tk("Everything"))];
        let amount_art = (0..amounts.len()).map(|n| desk_art(n, p)).collect();
        let corners = [(Corners::Sharp, tk("Sharp")), (Corners::Soft, tk("Soft")), (Corners::Round, tk("Round"))];
        let corner_art = [0.0, SPACE_6_PX, ICON_15_PX].map(|r| corner_art(r, p)).into();
        let languages = DesignLanguage::ALL.map(|l| (l, language_page::name(l)));
        let feels = [(Feel::Gentle, tk("Gently")), (Feel::Quick, tk("Quickly")), (Feel::Bouncy, tk("With a bounce"))];
        let chosen = |choices: &[Choice]| choices.iter().find(|(_, on, _)| *on).map(|(name, ..)| name.clone()).unwrap_or_default();
        let mood = answers(w.mood, &moods, Wishes::answer_mood);
        let arts = answers(w.own.art, &Art::ALL.map(|a| (a, art_name(a))), |w, v| w.own.art = v);
        let feel = answers(w.feel, &feels, Wishes::answer_feel);
        let language = answers(w.language, &languages, |w, v| w.language = v);
        let (mood_now, language_now, art_now, feel_now) = (chosen(&mood), chosen(&language), chosen(&arts), chosen(&feel));
        let light_art = vec![icon("sun", ICON_15_PX, p.on_surface_variant).into_any_element(), icon("moon", ICON_15_PX, p.on_surface_variant).into_any_element()];
        let mut parts = vec![self.look_parts(p, cx)];
        if w.your_bar.is_none() {
            parts.push(self.look_tiles("look-place", tk("Where should the bar be?"), false, pictured(answers(w.place, &places, Wishes::answer_place), place_art, p), p, cx));
        }
        if !w.your_widgets {
            parts.push(self.look_tiles("look-amount", tk("What should your desktop show?"), false, pictured(answers(w.amount, &amounts, Wishes::answer_amount), amount_art, p), p, cx));
        }
        parts.push(self.look_tiles("look-corners", tk("Which corners do you like?"), false, pictured(answers(w.corners, &corners, Wishes::answer_corners), corner_art, p), p, cx));
        vec![
            vec![
                self.look_menu("look-mood", tk("How should your desktop feel?"), mood, mood_now, w.mood.is_some(), p, cx),
                self.look_menu("look-language", tk("Which design language?"), language, language_now, w.language.is_some(), p, cx),
                self.look_menu("look-art-question", tk("Which art style do you like?"), arts, art_now, w.own.art.is_some(), p, cx),
                self.look_menu("look-feel", tk("How should things move?"), feel, feel_now, w.feel.is_some(), p, cx),
            ],
            vec![
                self.look_tiles("look-colors", tk("Which colors do you like?"), true, pictured(answers(w.colors, &colors, Wishes::answer_colors), color_art, p), p, cx),
                self.look_tiles("look-dark", tk("Light or dark?"), false, pictured(answers(w.dark, &[(false, tk("Light")), (true, tk("Dark"))], |w, v| w.dark = v), light_art, p), p, cx),
            ],
            parts,
        ]
    }

    /// What the Look brings along; what it doesn't stays as you have it.
    fn look_parts(&self, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let w = self.look_maker.wishes;
        let (bars, widgets) = (w.your_bar.is_none(), !w.your_widgets);
        // They stand beside its widgets, and go with them.
        let shapes = widgets && w.own.ornament != Some(false);
        let stays = match (bars, widgets) {
            (true, true) => "",
            (false, true) => t("Your bars stay"),
            (true, false) => t("Your widgets stay"),
            (false, false) => t("Your bars and widgets stay"),
        };
        type Turn = fn(&mut StudioView, bool, &mut Context<StudioView>);
        let parts: [(&'static str, &'static str, bool, bool, Turn); 3] = [
            ("look-part-bars", tk("Bars"), bars, true, |this, on, cx| this.look_leave(!on, this.look_maker.wishes.your_widgets, cx)),
            ("look-part-widgets", tk("Desktop widgets"), widgets, true, |this, on, cx| this.look_leave(this.look_maker.wishes.your_bar.is_some(), !on, cx)),
            ("look-part-shapes", tk("Drawn shapes"), shapes, widgets, |this, on, cx| this.look_wish(|w| w.own.ornament = if on { None } else { Some(false) }, cx)),
        ];
        let chips = parts.map(|(id, name, on, open, turn)| {
            let name = tr(name);
            let el = keyboard::switch_role(chip(id, name.clone(), on, p), name, on);
            if open {
                key_target(el, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| turn(this, !on, cx)))
            } else {
                el.opacity(ALPHA_55).cursor_default()
            }
        });
        div()
            .w_full()
            .py(px(SPACE_9_PX))
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .w_full()
                    .row()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(row_label(tr(tk("What should it bring?"))))
                    .child(div().flex_none().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(stays)),
            )
            .child(div().row().flex_wrap().gap(px(SPACE_6_PX)).children(chips))
            .into_any_element()
    }

    /// The style controls, in groups: the color, the shapes, the bar and the
    /// desktop.
    fn look_style(&mut self, cfg: &ShellConfig, drawn: &Drawn, p: &MandaraPalette, cx: &Context<Self>) -> Vec<Vec<AnyElement>> {
        let w = self.look_maker.wishes;
        let own = w.own;
        let made = &drawn.made;
        let def = &made.def;
        /// "Automatic", then the values.
        fn values<T: Copy + PartialEq + 'static>(now: Option<T>, all: impl IntoIterator<Item = (T, String)>, set: fn(&mut Wishes, Option<T>)) -> Vec<Choice> {
            let open = (t("Automatic").into(), now.is_none(), wish(move |w| set(w, None)));
            std::iter::once(open).chain(all.into_iter().map(|(v, name)| (name.into(), now == Some(v), wish(move |w| set(w, Some(v)))))).collect()
        }
        let (_, chroma, hue) = def.seed;
        let color = def.seed_color();
        let percent = |v: f32| super::compositor_page::percent(v / lm::CHROMA_MAX);
        let rainbow = (0..=RAINBOW).map(|n| Color::oklch(SHOWN_L, SHOWN_C, lm::HUE_MAX * n as f32 / RAINBOW as f32)).collect();
        let strength = vec![Color::oklch(SHOWN_L, 0.0, hue), Color::oklch(SHOWN_L, lm::CHROMA_MAX, hue)];
        let schemes = values(own.variant, SchemeVariant::ALL.map(|v| (v, tr(v.display_name()))), |w, v| w.own.variant = v);
        let arts = values(own.art, Art::ALL.map(|a| (a, tr(art_name(a)))), |w, v| w.own.art = v);
        let languages = values(w.language, DesignLanguage::ALL.map(|l| (l, tr(language_page::name(l)))), |w, v| w.language = v);
        let colors = vec![
            self.look_menu("look-made-of", tk("Design language"), languages, tr(language_page::name(made.worn(cfg.looks.keep_components))).into(), w.language.is_some(), p, cx),
            self.look_menu("look-art", tk("Art style"), arts, tr(art_name(made.art)).into(), own.art.is_some(), p, cx),
            self.look_slider("look-hue", tk("Hue"), own.hue.is_some(), hue, (0.0, lm::HUE_MAX, 1.0), |v| format!("{v:.0}°"), |w, v| w.own.hue = v, rainbow, color, p, cx),
            self.look_slider("look-chroma", tk("Color strength"), own.chroma.is_some(), chroma, (0.0, lm::CHROMA_MAX, 0.002), percent, |w, v| w.own.chroma = v, strength, color, p, cx),
            self.look_menu("look-scheme", tk("Color scheme"), schemes, tr(def.variant.display_name()).into(), own.variant.is_some(), p, cx),
        ];

        let mut shapes = vec![self.look_slider("look-radius", tk("Corner roundness"), own.radius.is_some(), def.radius_scale, (0.0, lm::RADIUS_MAX, 0.05), |v| format!("{v:.2}×"), |w, v| w.own.radius = v, Vec::new(), p.primary, p, cx)];
        if !cfg.looks.keep_components {
            let designs = ComponentPreset::ALL.map(|c| (c, tr(super::component_designs::preset_name(c))));
            shapes.push(self.look_menu("look-components", tk("Components"), values(own.components, designs, |w, v| w.own.components = v), tr(super::component_designs::preset_name(def.components)).into(), own.components.is_some(), p, cx));
        }
        let fonts = values(own.display_font, lm::DISPLAY_FONTS.map(|f| (f, f.to_string())), |w, v| w.own.display_font = v);
        shapes.push(self.look_menu("look-font", tk("Display font"), fonts, def.display_font.into(), own.display_font.is_some(), p, cx));
        let motions = mandara_config::motion::Preset::ALL.map(|m| (m, tr(m.name())));
        let motion = def.motion.map(|m| tr(m.name())).unwrap_or_default();
        shapes.push(self.look_menu("look-motion", tk("Motion"), values(own.motion, motions, |w, v| w.own.motion = v), motion.into(), own.motion.is_some(), p, cx));

        let mut bar = vec![self.look_menu("look-bar", tk("Bar"), values(own.bar, Bar::ALL.map(|b| (b, bar_name(b))), |w, v| w.own.bar = v), bar_name(made.bar).into(), own.bar.is_some(), p, cx)];
        // A bar style brings its own edge.
        if matches!(made.bar, Bar::Plain(_)) {
            let edges = values(own.position, BarPosition::ALL.map(|b| (b, tr(b.display_name()))), |w, v| w.own.position = v);
            bar.push(self.look_menu("look-edge", tk("Position"), edges, tr(def.position().display_name()).into(), own.position.is_some(), p, cx));
        }

        let fills = [(Fill::Few, tr(tk("A few items"))), (Fill::Some, tr(tk("Some items"))), (Fill::Many, tr(tk("Many items")))];
        let count = made.items.iter().map(Vec::len).sum::<usize>();
        let fill = fills.iter().find(|(v, _)| own.fill == Some(*v)).map_or_else(|| tf("{n} items", &[("n", &count)]), |(_, name)| name.clone()).into();
        bar.push(self.look_menu("look-fill", tk("Bar items"), values(own.fill, fills, |w, v| w.own.fill = v), fill, own.fill.is_some(), p, cx));
        let label = t("Other items");
        let shuffle = key_target_in(glyph_button("look-items-dice", "dice", label, p), p.primary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.look_wish(|w| w.own.items = fresh_seed(), cx)));
        bar.push(setting_row(label.to_string(), shuffle));

        let face = |f| tr(mandara_ui::desktop_plugins::face_label(f));
        let faces = std::iter::once((None, t("None").to_string())).chain(lm::clock_faces().map(|f| (Some(f), face(f))));
        let clock = def.clock.map_or_else(|| t("None").to_string(), |(f, _)| face(f));
        let visualizers = [LookVisualizer::None, LookVisualizer::Wave, LookVisualizer::Mirrored, LookVisualizer::Framed].map(|v| (v, tr(visualizer_name(v))));
        let mut desk = vec![
            self.look_menu("look-clock", tk("Clock"), values(own.clock, faces, |w, v| w.own.clock = v), clock.into(), own.clock.is_some(), p, cx),
            self.look_menu("look-visualizer", tk("Visualizer"), values(own.visualizer, visualizers, |w, v| w.own.visualizer = v), tr(visualizer_name(def.visualizer)).into(), own.visualizer.is_some(), p, cx),
        ];
        desk.extend(self.look_cards(made, p, cx));
        // What stays as you have it has nothing to set.
        if w.your_bar.is_some() {
            bar.clear();
        }
        if w.your_widgets {
            desk.clear();
        }
        let mut groups = vec![colors, shapes, vec![self.look_parts(p, cx)], bar, desk];
        groups.retain(|rows| !rows.is_empty());
        groups
    }

    /// The cards it brings, each with its switch.
    fn look_cards(&self, made: &Made, p: &MandaraPalette, cx: &Context<Self>) -> [AnyElement; 3] {
        type Set = fn(&mut Wishes, bool);
        let cards: [(&'static str, &'static str, bool, Set); 3] = [
            ("look-music", tk("Now playing"), made.def.now_playing.is_some(), |w, on| w.own.music = Some(on)),
            ("look-calendar", tk("Calendar"), made.def.calendar.is_some(), |w, on| w.own.calendar = Some(on)),
            ("look-monitor", tk("System monitor"), made.def.monitor.is_some(), |w, on| w.own.monitor = Some(on)),
        ];
        cards.map(|(id, label, on, set)| {
            let label = tr(label);
            setting_row(label.clone(), keyboard::switch(id, label, on, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_wish(|w| set(w, !on), cx))))
        })
    }

    /// A slider over one of the Look's values: its track runs through
    /// `stops` (none: it fills up), its knob is `color`. Once you set it, a
    /// button gives it back to chance.
    #[expect(clippy::too_many_arguments, reason = "a slider's range, its text, what it sets and its colors")]
    fn look_slider(&self, id: &'static str, label: &'static str, set: bool, value: f32, range: (f32, f32, f32), text: fn(f32) -> String, apply: fn(&mut Wishes, Option<f32>), stops: Vec<Color>, color: Color, p: &MandaraPalette, cx: &Context<Self>) -> AnyElement {
        let (min, max, step) = range;
        let steps = (f64::from(min), f64::from(max), f64::from(step));
        let snapped = move |f: f32| keyboard::snap(f64::from(min + (max - min) * f), steps) as f32;
        let shown = slider_model::held(&ElementId::Name(id.into())).map_or(value, snapped);
        let at = ((shown - min) / (max - min)).clamp(0.0, 1.0);
        let rtl = mandara_i18n::language().is_rtl();
        let view = cx.entity().downgrade();
        let fill = stops.is_empty();
        let track = div().absolute().left_0().right_0().top(px((KNOB_PX - TRACK_H_PX) / 2.0)).h(px(TRACK_H_PX)).rounded_full().overflow_hidden().row().map(|el| {
            if fill {
                el.bg(p.on_surface.with_alpha(ALPHA_10).hsla()).child(div().h_full().w(relative(at)).bg(color.hsla()))
            } else {
                el.children(stops.windows(2).map(|pair| div().flex_1().h_full().bg(mandara_core::oklab_gradient(if rtl { TO_LEFT_DEG } else { TO_RIGHT_DEG }, pair[0], pair[1]))))
            }
        });
        let knob = div()
            .absolute()
            .top_0()
            .size(px(KNOB_PX))
            .rounded_full()
            .border(px(KNOB_EDGE_PX))
            .border_color(gpui::white())
            .bg(color.hsla())
            .shadow_sm()
            .map(|el| if rtl { el.right(relative(at)).mr(px(-KNOB_PX * at)) } else { el.left(relative(at)).ml(px(-KNOB_PX * at)) });
        let slider = slider_model::bind(div().id(id).relative().h(px(KNOB_PX)).w_full().cursor_pointer().child(track).child(knob), id.into(), KNOB_TRACK, move |f, window, cx| {
            let _ = view.update(cx, |this, cx| this.look_wish(|w| apply(w, Some(snapped(f))), cx));
            slider_model::next_frame(window)
        });
        let slider = keyboard::key_row(div().id(SharedString::from(format!("{id}-keys"))), p)
            .flex_1()
            .min_w(px(0.0))
            .rounded(px(RADIUS_9_PX))
            .aria_label(SharedString::from(format!("{}: {}", tr(label), text(shown))))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                if let Some(next) = keyboard::slider_key(&e.keystroke.key, rtl, f64::from(value), steps) {
                    cx.stop_propagation();
                    this.look_wish(|w| apply(w, Some(next as f32)), cx);
                }
            }))
            .child(slider);
        let auto = set.then(|| glyph_button(id_auto(id), "undo", t("Automatic"), p).size(px(DIM_22_PX)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.look_wish(|w| apply(w, None), cx))));
        div()
            .w_full()
            .min_h(px(ROW_H_PX))
            .py(px(SPACE_4_PX))
            .row()
            .items_center()
            .gap(px(SPACE_10_PX))
            .child(div().w(px(DIM_120_PX)).flex_none().text_size(px(TEXT_13_PX)).child(mandara_ui::bidi::paragraph(tr(label))))
            .child(slider)
            .child(div().w(px(DIM_40_PX)).flex_none().text_end().text_size(px(TEXT_12_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(if set { p.on_surface } else { p.on_surface_variant }.hsla()).child(text(shown)))
            .child(div().w(px(DIM_22_PX)).flex_none().children(auto))
            .into_any_element()
    }
}

/// An option: its name, whether it is the one, and what it does.
type Choice = (SharedString, bool, Wish);

/// Where the slider's values sit: under the middle of its knob.
const KNOB_TRACK: slider_model::Track = slider_model::Track { start_inset: KNOB_PX / 2.0, end_inset: KNOB_PX / 2.0 };
const TO_RIGHT_DEG: f32 = 90.0;
const TO_LEFT_DEG: f32 = 270.0;

fn id_auto(id: &str) -> SharedString {
    format!("{id}-auto").into()
}

/// A round button with only a symbol; its name shows on hover.
fn glyph_button(id: impl Into<SharedString>, glyph: &'static str, name: &'static str, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let hover = p.on_surface.with_alpha(ALPHA_10);
    let el = div()
        .id(id.into())
        .size(px(DIM_34_PX))
        .flex_none()
        .rounded_full()
        .row()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover.hsla()))
        .lit_button(DIM_34_PX)
        .role(gpui::Role::Button)
        .aria_label(name)
        .tooltip(tip(name, p))
        .child(icon(glyph, ICON_14_PX, p.on_surface_variant));
    key_target(el, p)
}

fn row_label(label: String) -> gpui::Div {
    div().flex_1().min_w(px(0.0)).text_size(px(TEXT_13_PX)).child(mandara_ui::bidi::paragraph(label))
}

/// A setting: its name, and its control at the end.
fn setting_row(label: String, control: impl IntoElement) -> AnyElement {
    div().w_full().min_h(px(ROW_H_PX)).py(px(SPACE_4_PX)).row().items_center().gap(px(SPACE_12_PX)).child(row_label(label)).child(control).into_any_element()
}

/// A little screen with its bar along `edge`.
fn screen_with(edge: Option<BarPosition>, p: &MandaraPalette) -> gpui::Div {
    let bar = edge.map(|edge| {
        let bar = div().absolute().bg(p.primary.hsla());
        match edge {
            BarPosition::Top => bar.top_0().left_0().right_0().h(px(SCREEN_BAR_PX)),
            BarPosition::Bottom => bar.bottom_0().left_0().right_0().h(px(SCREEN_BAR_PX)),
            BarPosition::Left => bar.left_0().top_0().bottom_0().w(px(SCREEN_BAR_PX)),
            BarPosition::Right => bar.right_0().top_0().bottom_0().w(px(SCREEN_BAR_PX)),
        }
    });
    div()
        .relative()
        .w(px(SCREEN_W_PX))
        .h(px(SCREEN_H_PX))
        .rounded(px(SPACE_4_PX))
        .overflow_hidden()
        .border_1()
        .border_color(p.on_surface_variant.with_alpha(ALPHA_55).hsla())
        .children(bar)
}

fn screen(edge: Option<BarPosition>, p: &MandaraPalette) -> AnyElement {
    screen_with(edge, p).into_any_element()
}

/// A little desktop: empty, with a clock, a few things, or everything.
fn desk_art(amount: usize, p: &MandaraPalette) -> AnyElement {
    // Left, top, width and height of each thing.
    const THINGS: [(f32, f32, f32, f32); 4] = [(8.0, 4.0, 8.0, 3.0), (3.0, 10.0, 7.0, 4.0), (14.0, 10.0, 7.0, 4.0), (19.0, 3.0, 3.0, 4.0)];
    let shown = [0, 1, 2, THINGS.len()][amount.min(3)];
    screen_with(None, p)
        .children(THINGS.iter().take(shown).map(|&(x, y, w, h)| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded(px(BORDER_1_PX)).bg(p.primary.hsla())))
        .into_any_element()
}

/// A corner of roundness `r`.
fn corner_art(r: f32, p: &MandaraPalette) -> AnyElement {
    div().size(px(ICON_15_PX)).border_l_2().border_t_2().border_color(p.primary.hsla()).rounded_tl(px(r)).into_any_element()
}

fn color_art(color: Colors, p: &MandaraPalette) -> AnyElement {
    let hue = match color {
        Colors::Wallpaper => return icon("image", ICON_15_PX, p.on_surface_variant).into_any_element(),
        Colors::Blues => 240.0,
        Colors::Greens => 150.0,
        Colors::Golds => 82.0,
        Colors::Reds => 25.0,
        Colors::Purples => 305.0,
        Colors::Grays => 250.0,
    };
    let chroma = if color == Colors::Grays { SHOWN_C / 10.0 } else { SHOWN_C };
    div().size(px(SWATCH_PX)).rounded_full().bg(Color::oklch(SHOWN_L, chroma, hue).hsla()).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_show_what_stays_as_it_is_seen() {
        use mandara_config::desktop_widgets::{Anchor, CardWidget, Placement};
        let mut cfg = ShellConfig::default();
        let card = WidgetKind::Card(CardWidget { card: desktop_cards::CALENDAR.into(), ..Default::default() });
        cfg.desktop.widgets.items = vec![DesktopWidget { kind: card, place: Placement { anchor: Anchor::BottomLeft, ..Default::default() }, ..Default::default() }];
        cfg.bar_mut().center = vec!["clock".into(), "weather".into()];
        cfg.bar_mut().hidden_items = vec!["clock".into()];
        let mut maker = Maker::default();
        maker.wishes.your_widgets = true;
        let made = maker.drawn().made.clone();
        assert!(made.kept.widgets);
        let mut yours = Yours::of(&cfg);
        assert_eq!(yours.items[1], ["weather"]);
        assert_eq!(cards_only(&made, Some(&yours.widgets)).calendar, Some(Anchor::BottomLeft));
        cfg.desktop.widgets.hidden = true;
        yours.refresh(&cfg);
        assert!(yours.widgets.is_empty() && cards_only(&made, Some(&yours.widgets)).calendar.is_none());
    }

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
    fn a_save_belongs_to_the_look_it_was_asked_for() {
        let mut m = Maker::default();
        let seed = m.drawn().seed;
        m.kept_as(0, "nobody-asked");
        assert_eq!(m.saved, None);
        let save = m.save_begins();
        m.kept_as(save, "opal-tide");
        assert_eq!((m.saved.as_deref(), m.saving, m.kept), (Some("opal-tide"), None, 0));
        // Another Look: saved nowhere, and the old name is taken.
        m.go(seed.wrapping_add(1).max(1));
        assert_eq!((m.saved.as_deref(), m.kept), (None, 1));
        // A save that ends once another Look is on show isn't about it.
        let first = m.save_begins();
        m.go(seed.max(2));
        m.kept_as(first, "late");
        assert_eq!(m.saved, None);
        // Nor about one saved after it, whichever file is written first.
        let second = m.save_begins();
        m.kept_as(first, "late");
        assert_eq!(m.saved, None);
        m.kept_as(second, "its-own");
        assert_eq!(m.saved.as_deref(), Some("its-own"));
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
