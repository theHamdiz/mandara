//! What a design language ([`DesignLanguage`]) decides.
//!
//! Your settings stay as you left them. A language fills in what you never
//! changed, when the style is applied: a design you picked yourself is drawn
//! in every language, and switching back shows everything as it was.

use std::borrow::Cow;

use mandara_theme::PaletteAdjustments;
use serde::{Deserialize, Serialize};

use crate::bar_styles::BarStyle;
use crate::components::{BadgeShape, ButtonDesign, ChipDesign, InputDesign, ListDesign, PressFeedback, ProgressDesign, TileDesign, ToggleDesign};
use crate::desktop::{DesignLanguage, LockDesign, StyleConfig};
use crate::dock::DockConfig;
use crate::grain::{Grain, GrainStyle};
use crate::motion::{MotionConfig, Preset as MotionPreset, PresetValues};
use crate::studio::StudioAppearance;
use crate::surfaces::{BarCapsuleFill, BarItemShape};
use crate::{BarConfig, ShellConfig, TypographyConfig};

/// Material 3's corners, px: panels, sheets and dialogs are extra large,
/// cards large.
pub const M3_EXTRA_LARGE_PX: f32 = 28.0;
pub const M3_LARGE_PX: f32 = 16.0;
/// The weight of Material's titles, labels and figures.
pub const M3_MEDIUM_WEIGHT: u16 = 500;

/// Material's typeface: Google Sans Flex, which Mandara carries a small cut
/// of (Latin; other scripts take their own faces).
pub const M3_FONT: &str = "Google Sans Flex";
/// The same typeface at its widest, heaviest and roundest: clocks, large
/// numbers and headings.
pub const M3_DISPLAY_FONT: &str = "Google Sans Flex Display";

/// `to` wherever `value` is still what it ships as.
fn unless_changed<T: PartialEq>(value: &mut T, shipped: &T, to: T) {
    if *value == *shipped {
        *value = to;
    }
}

impl DesignLanguage {
    pub fn is_material(self) -> bool {
        self == Self::Material
    }

    /// `value`, or what Material makes of it while it is still `shipped`.
    pub fn or_material<T: PartialEq>(self, value: T, shipped: T, material: T) -> T {
        if self.is_material() && value == shipped { material } else { value }
    }

    /// The motion drawn: Material's own spring unless a feel was picked.
    pub fn motion(self, motion: MotionConfig) -> MotionConfig {
        let mut motion = motion;
        if self.is_material() && PresetValues::of(&motion) == MotionPreset::Default.values() {
            MotionPreset::Expressive.apply(&mut motion);
        }
        motion
    }

    fn adjustments(self, adjustments: PaletteAdjustments) -> PaletteAdjustments {
        PaletteAdjustments { material: self.is_material(), ..adjustments }
    }
}

impl StyleConfig {
    /// The style as its language draws it.
    pub fn drawn(&self) -> Cow<'_, StyleConfig> {
        if !self.language.is_material() {
            return Cow::Borrowed(self);
        }
        let shipped = StyleConfig::default();
        let mut s = self.clone();
        unless_changed(&mut s.borders, &shipped.borders, false);
        unless_changed(&mut s.button_design, &shipped.button_design, ButtonDesign::Expressive);
        unless_changed(&mut s.toggle_design, &shipped.toggle_design, ToggleDesign::Material);
        unless_changed(&mut s.input_design, &shipped.input_design, InputDesign::Filled);
        unless_changed(&mut s.chip_design, &shipped.chip_design, ChipDesign::Connected);
        unless_changed(&mut s.progress_design, &shipped.progress_design, ProgressDesign::Wavy);
        unless_changed(&mut s.list_design, &shipped.list_design, ListDesign::Grouped);
        unless_changed(&mut s.tile_design, &shipped.tile_design, TileDesign::Morph);
        unless_changed(&mut s.badge_shape, &shipped.badge_shape, BadgeShape::Circle);
        unless_changed(&mut s.press_feedback, &shipped.press_feedback, PressFeedback::Ripple);
        Cow::Owned(s)
    }
}

/// `typography` with Material's typeface where you never picked one. An
/// interface in a script it hasn't got keeps the shipped faces: mixing both
/// in one line looks broken.
fn drawn_typography(typography: &TypographyConfig, language: DesignLanguage, lang: mandara_i18n::Lang) -> Cow<'_, TypographyConfig> {
    if !language.is_material() || lang == mandara_i18n::Lang::Ru {
        return Cow::Borrowed(typography);
    }
    let shipped = TypographyConfig::default();
    let mut t = typography.clone();
    unless_changed(&mut t.ui_font, &shipped.ui_font, M3_FONT.into());
    unless_changed(&mut t.display_font, &shipped.display_font, M3_DISPLAY_FONT.into());
    Cow::Owned(t)
}

/// How thick Material's bar is.
pub(crate) const MATERIAL_BAR_PX: f32 = BarForm::MATERIAL.height;

/// Gives a Look's own bar Material's form.
pub(crate) fn material_form(bar: &mut BarConfig) {
    BarForm::MATERIAL.write(bar);
}

/// The bar's settings a language decides.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarForm {
    height: f32,
    chip_spacing: f32,
    text_scale: f32,
    icon_scale: f32,
    item_inset: f32,
    item_capsules: bool,
    item_shape: BarItemShape,
    capsule_fill: BarCapsuleFill,
    /// On the form a bar keeps: whether it has followed Material to its
    /// slimmer sizes, which it does once ([`Self::tighten`]).
    slim: bool,
}

impl Default for BarForm {
    /// As bars ship. (A form kept before there were slimmer sizes says
    /// nothing about them.)
    fn default() -> Self {
        Self { slim: false, ..Self::of(&BarConfig::default()) }
    }
}

impl BarForm {
    /// Material's: a bar of connected button groups.
    const MATERIAL: Self = Self {
        height: 36.0,
        chip_spacing: 3.0,
        text_scale: 1.0,
        icon_scale: 1.05,
        item_inset: 3.0,
        item_capsules: true,
        item_shape: BarItemShape::Connected,
        capsule_fill: BarCapsuleFill::Container,
        slim: true,
    };

    /// Material's as it was until 0.89, with more room than a pointer needs.
    const ROOMY: Self = Self { height: 44.0, chip_spacing: 4.0, text_scale: 1.1, icon_scale: 1.15, item_inset: 4.0, ..Self::MATERIAL };

    /// A bar that followed Material to its roomier form follows it to this
    /// one, once: a size set later is yours, whatever it is. What you set
    /// yourself before is in the kept form as well, and stays. Returns whether
    /// it was still to do.
    pub(crate) fn tighten(bar: &mut BarConfig) -> bool {
        let Some(own) = bar.own_form.as_mut().filter(|own| !own.slim) else { return false };
        own.slim = true;
        let own = *own;
        let follow = |value: &mut f32, own: f32, was: f32, now: f32| {
            if *value == was && own != was {
                *value = now;
            }
        };
        let (was, now) = (Self::ROOMY, Self::MATERIAL);
        follow(&mut bar.height, own.height, was.height, now.height);
        follow(&mut bar.chip_spacing, own.chip_spacing, was.chip_spacing, now.chip_spacing);
        follow(&mut bar.text_scale, own.text_scale, was.text_scale, now.text_scale);
        follow(&mut bar.icon_scale, own.icon_scale, was.icon_scale, now.icon_scale);
        follow(&mut bar.item_inset, own.item_inset, was.item_inset, now.item_inset);
        true
    }

    fn of(bar: &BarConfig) -> Self {
        Self {
            height: bar.height,
            chip_spacing: bar.chip_spacing,
            text_scale: bar.text_scale,
            icon_scale: bar.icon_scale,
            item_inset: bar.item_inset,
            item_capsules: bar.item_capsules,
            item_shape: bar.item_shape,
            capsule_fill: bar.capsule_fill,
            slim: true,
        }
    }

    /// `bar` takes `to` wherever it still is as in this form.
    fn give_way(&self, bar: &mut BarConfig, to: &Self) {
        unless_changed(&mut bar.height, &self.height, to.height);
        unless_changed(&mut bar.chip_spacing, &self.chip_spacing, to.chip_spacing);
        unless_changed(&mut bar.text_scale, &self.text_scale, to.text_scale);
        unless_changed(&mut bar.icon_scale, &self.icon_scale, to.icon_scale);
        unless_changed(&mut bar.item_inset, &self.item_inset, to.item_inset);
        unless_changed(&mut bar.item_capsules, &self.item_capsules, to.item_capsules);
        unless_changed(&mut bar.item_shape, &self.item_shape, to.item_shape);
        unless_changed(&mut bar.capsule_fill, &self.capsule_fill, to.capsule_fill);
    }

    /// Into Material: what you never changed follows, and the form it had is
    /// kept, so a value of yours that happens to be Material's stays yours.
    fn into_material(bar: &mut BarConfig) {
        if bar.own_form.is_none() {
            bar.own_form = Some(Self::of(bar));
            Self::default().give_way(bar, &Self::MATERIAL);
        }
    }

    /// Back: everything as it was but what you changed meanwhile. A bar that
    /// never followed (a Look's) stays as it is.
    fn out_of_material(bar: &mut BarConfig) {
        let Some(own) = bar.own_form.take() else { return };
        let mut followed = BarConfig::default();
        own.write(&mut followed);
        Self::default().give_way(&mut followed, &Self::MATERIAL);
        Self::of(&followed).give_way(bar, &own);
    }

    /// What you set while the bar follows Material, whatever it is set to:
    /// by its value alone, one of Material's own would not count as yours.
    fn record(&mut self, before: &Self, now: &Self) {
        fn take<T: PartialEq + Copy>(own: &mut T, before: T, now: T) {
            if before != now {
                *own = now;
            }
        }
        take(&mut self.height, before.height, now.height);
        take(&mut self.chip_spacing, before.chip_spacing, now.chip_spacing);
        take(&mut self.text_scale, before.text_scale, now.text_scale);
        take(&mut self.icon_scale, before.icon_scale, now.icon_scale);
        take(&mut self.item_inset, before.item_inset, now.item_inset);
        take(&mut self.item_capsules, before.item_capsules, now.item_capsules);
        take(&mut self.item_shape, before.item_shape, now.item_shape);
        take(&mut self.capsule_fill, before.capsule_fill, now.capsule_fill);
    }

    /// The form of a bar in this one once its style is `to` instead of `from`.
    fn restyled(&self, from: Option<BarStyle>, to: Option<BarStyle>) -> Self {
        let mut cfg = ShellConfig::default();
        let bar = cfg.bar_mut();
        self.write(bar);
        bar.style = from;
        match to {
            Some(style) => style.apply_look(&mut cfg),
            None => crate::bar_styles::clear(&mut cfg),
        }
        Self::of(cfg.bar())
    }

    /// Follows a change of `bar`, which was `before`, while it is in Material.
    fn keep_up(before: &BarConfig, bar: &mut BarConfig) {
        let now = Self::of(bar);
        let Some(own) = &mut bar.own_form else { return };
        if before.style != bar.style {
            *own = own.restyled(before.style, bar.style);
        }
        own.record(&Self::of(before), &now);
        // Without its style the bar is as it ships, so it follows again.
        if before.style.is_some() && bar.style.is_none() {
            Self::default().give_way(bar, &Self::MATERIAL);
        }
    }

    fn write(&self, bar: &mut BarConfig) {
        (bar.height, bar.chip_spacing, bar.text_scale, bar.icon_scale) = (self.height, self.chip_spacing, self.text_scale, self.icon_scale);
        (bar.item_inset, bar.item_capsules, bar.item_shape, bar.capsule_fill) = (self.item_inset, self.item_capsules, self.item_shape, self.capsule_fill);
    }
}

impl ShellConfig {
    /// Brings the bars along with the design language, seen from the
    /// configuration before this change. Their form is theirs to edit, so it
    /// is written out instead of drawn over: what you never changed follows,
    /// and comes back with it. A Look brings a main bar of its own.
    pub(crate) fn language_changed(&mut self, was: &ShellConfig) {
        let (from, to) = (was.style.language.is_material(), self.style.language.is_material());
        if !(from || to) {
            return;
        }
        // (Bars it leaves alone are yours, and follow.)
        let looks_bar = (self.looks != was.looks && !self.looks.kept.bars).then(|| self.bars.primary_id().map(str::to_owned)).flatten();
        for (id, bar) in self.bars.bars.iter_mut().filter(|(id, _)| looks_bar.as_ref() != Some(*id)) {
            match was.bars.bars.get(id).filter(|_| from) {
                _ if !to => BarForm::out_of_material(bar),
                None => BarForm::into_material(bar),
                Some(before) => BarForm::keep_up(before, bar),
            }
        }
    }

    /// Brings bars that were drawn for `was` into the form of the language
    /// this one has: as [`Self::language_changed`], but every one of them.
    /// `before`: what they were the last time in this language, where a
    /// Look's own doesn't follow it.
    pub(crate) fn bars_follow_from(&mut self, was: DesignLanguage, before: Option<&crate::bars::BarsConfig>) {
        let (from, to) = (was.is_material(), self.style.language.is_material());
        if from == to {
            return;
        }
        let stays = |id: &String| to && before.and_then(|b| b.bars.get(id)).is_some_and(|bar| bar.own_form.is_none());
        for (_, bar) in self.bars.bars.iter_mut().filter(|(id, _)| !stays(id)) {
            if to { BarForm::into_material(bar) } else { BarForm::out_of_material(bar) }
        }
    }

    /// Gives the main bar the form it had before Material.
    pub(crate) fn main_bar_out_of_material(&mut self) {
        BarForm::out_of_material(self.bar_mut());
    }

    /// The dock in Material: a floating toolbar, extra round and edgeless.
    pub(crate) fn material_dock(&self, dock: &mut DockConfig) {
        if !self.style.language.is_material() {
            return;
        }
        unless_changed(&mut dock.radius, &crate::dock::defaults::DOCK_RADIUS_PX, M3_EXTRA_LARGE_PX);
        unless_changed(&mut dock.grain, &Grain::dock_default(), Grain { style: GrainStyle::None, ..Grain::dock_default() });
        dock.rim = false;
    }

    /// A panel's margin inside its edge ([`crate::PanelsConfig::padding_for`]),
    /// with borders as the design language draws them.
    pub fn panel_padding(&self, attached: bool) -> f32 {
        self.panels.padding_for(attached, self.style.drawn().borders)
    }

    /// The typefaces as the design language sets them.
    pub fn drawn_typography(&self) -> Cow<'_, TypographyConfig> {
        drawn_typography(&self.typography, self.style.language, self.general.locale.lang())
    }

    /// [`Self::drawn_typography`] of Studio, in its own look if it has one.
    pub fn drawn_studio_typography(&self) -> Cow<'_, TypographyConfig> {
        let language = self.studio.as_deref().map_or(self.style.language, |studio| studio.style.language);
        drawn_typography(self.studio_typography(), language, self.general.locale.lang())
    }

    /// Whether the main menu is glass: Material's surfaces are solid.
    pub fn menu_translucent(&self) -> bool {
        self.panels.menu_translucent && !self.style.language.is_material()
    }

    /// Whether the main menu's cards wear patterns: Material's are plain.
    pub fn menu_patterns(&self) -> bool {
        self.panels.menu_patterns && !self.style.language.is_material()
    }

    /// The lock screen's design: the Material You one unless another was
    /// picked.
    pub fn lock_design(&self) -> LockDesign {
        if self.lock.design_picked { self.lock.design } else { self.style.language.or_material(self.lock.design, LockDesign::default(), LockDesign::MaterialYou) }
    }

    /// What is done to the desktop's palette: your adjustments, in the
    /// colour roles of the design language.
    pub fn palette_adjustments(&self) -> PaletteAdjustments {
        self.style.language.adjustments(self.theme.adjustments)
    }
}

impl StudioAppearance {
    /// [`ShellConfig::palette_adjustments`] of Studio's own look.
    pub fn palette_adjustments(&self) -> PaletteAdjustments {
        self.style.language.adjustments(self.theme.adjustments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::SliderDesign;

    fn material() -> StyleConfig {
        StyleConfig { language: DesignLanguage::Material, ..Default::default() }
    }

    fn switch(cfg: &mut ShellConfig, to: DesignLanguage) {
        let was = cfg.clone();
        cfg.style.language = to;
        cfg.language_changed(&was);
    }

    /// Material brings its own lock screen until one was picked; the shipped
    /// one can be picked as well.
    #[test]
    fn a_picked_lock_design_stays() {
        let mut cfg = ShellConfig { style: material(), ..Default::default() };
        assert_eq!(cfg.lock_design(), LockDesign::MaterialYou);
        cfg.lock.design_picked = true;
        assert_eq!(cfg.lock_design(), LockDesign::Mandara);
        cfg.lock.design = LockDesign::Meridian;
        assert_eq!(cfg.lock_design(), LockDesign::Meridian);
    }

    #[test]
    fn other_languages_draw_the_settings_themselves() {
        for language in DesignLanguage::ALL.into_iter().filter(|l| !l.is_material()) {
            let style = StyleConfig { language, ..Default::default() };
            assert!(matches!(style.drawn(), Cow::Borrowed(_)), "{language:?} copies nothing");
            assert_eq!(language.motion(MotionConfig::default()), MotionConfig::default());
            let cfg = ShellConfig { style, ..Default::default() };
            assert_eq!(cfg.palette_adjustments(), cfg.theme.adjustments);
        }
    }

    #[test]
    fn material_fills_in_only_what_was_never_changed() {
        let drawn = material().drawn().into_owned();
        assert_eq!((drawn.toggle_design, drawn.list_design, drawn.borders), (ToggleDesign::Material, ListDesign::Grouped, false));
        let mine = StyleConfig { toggle_design: ToggleDesign::Slim, progress_design: ProgressDesign::Dots, slider_design: SliderDesign::Pill, ..material() };
        let drawn = mine.drawn();
        assert_eq!((drawn.toggle_design, drawn.progress_design, drawn.slider_design), (ToggleDesign::Slim, ProgressDesign::Dots, SliderDesign::Pill));
        assert_eq!(drawn.chip_design, ChipDesign::Connected, "the rest is still Material's");
    }

    #[test]
    fn material_sets_its_typeface_where_none_was_picked() {
        let mut cfg = ShellConfig { style: material(), ..Default::default() };
        assert_eq!((&*cfg.drawn_typography().ui_font, &*cfg.drawn_typography().display_font), (M3_FONT, M3_DISPLAY_FONT));
        assert_eq!(cfg.drawn_typography().arabic_font, cfg.typography.arabic_font);
        cfg.typography.ui_font = "Lato".into();
        assert_eq!((&*cfg.drawn_typography().ui_font, &*cfg.drawn_typography().display_font), ("Lato", M3_DISPLAY_FONT));
        cfg.typography.ui_font = TypographyConfig::default().ui_font;
        cfg.style.language = DesignLanguage::default();
        assert!(matches!(cfg.drawn_typography(), Cow::Borrowed(_)));
    }

    #[test]
    fn bars_follow_the_language_and_come_back() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().text_scale = 1.3;
        let before = cfg.clone();
        switch(&mut cfg, DesignLanguage::Material);
        assert_eq!((cfg.bar().height, cfg.bar().item_shape, cfg.bar().item_capsules), (BarForm::MATERIAL.height, BarItemShape::Connected, true));
        assert_eq!(cfg.bar().text_scale, 1.3, "what was picked stays");
        switch(&mut cfg, DesignLanguage::Material);
        assert_eq!(cfg.bar().height, BarForm::MATERIAL.height, "nothing changed, nothing to follow");
        switch(&mut cfg, DesignLanguage::default());
        assert_eq!(cfg, before);
    }

    #[test]
    fn a_bar_like_material_s_stays_yours() {
        let mut cfg = ShellConfig::default();
        let bar = cfg.bar_mut();
        (bar.height, bar.item_capsules, bar.item_shape, bar.text_scale) = (BarForm::MATERIAL.height, true, BarItemShape::Connected, 1.1);
        let before = cfg.clone();
        switch(&mut cfg, DesignLanguage::Material);
        // Read back from the file in between, as after a restart.
        let mut read: ShellConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
        switch(&mut read, DesignLanguage::default());
        assert_eq!(read.bar(), before.bar());
        // What you change while in Material is kept too.
        cfg.bar_mut().height = 52.0;
        cfg.bar_mut().item_capsules = false;
        switch(&mut cfg, DesignLanguage::LiquidGlass);
        assert_eq!((cfg.bar().height, cfg.bar().item_capsules, cfg.bar().text_scale), (52.0, false, 1.1));
        assert_eq!(cfg.bar().chip_spacing, before.bar().chip_spacing);
    }

    #[test]
    fn a_bar_added_or_styled_in_material_comes_out_whole() {
        let mut cfg = ShellConfig::default();
        switch(&mut cfg, DesignLanguage::Material);
        let was = cfg.clone();
        cfg.bars.bars.insert("second".into(), BarConfig::default());
        cfg.language_changed(&was);
        assert_eq!(cfg.bars.bars["second"].height, BarForm::MATERIAL.height);
        let was = cfg.clone();
        crate::bar_styles::BarStyle::Segmented.apply(&mut cfg);
        cfg.language_changed(&was);
        switch(&mut cfg, DesignLanguage::default());
        let mut plain = ShellConfig::default();
        crate::bar_styles::BarStyle::Segmented.apply(&mut plain);
        assert_eq!((cfg.bar().item_capsules, cfg.bar().item_shape, cfg.bar().capsule_fill), (plain.bar().item_capsules, plain.bar().item_shape, plain.bar().capsule_fill));
        assert_eq!(cfg.bars.bars["second"], BarConfig::default());
    }

    /// A Look's bar is its author's, in and out of Material.
    #[test]
    fn a_look_leaves_material_with_your_bar() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        store.update(|c| c.bar_mut().text_scale = 1.3);
        store.update(|c| c.style.language = DesignLanguage::Material);
        let look = crate::looks::find("pharos-ink").unwrap();
        let on = look.apply(store.get(), Default::default());
        store.replace(on.clone());
        assert_eq!(*store.get(), on, "nothing is changed after the look was written");
        assert!(on.bars.bars.values().all(|bar| bar.own_form.is_none() && bar.text_scale != 1.1));
        assert_eq!(on.looks.print, crate::user_looks::owned_print(&on));
    }

    /// What a style or you set to a value that is also Material's is yours.
    #[test]
    fn what_was_set_in_material_stays_whatever_its_value() {
        let mut cfg = ShellConfig::default();
        switch(&mut cfg, DesignLanguage::Material);
        let edit = |cfg: &mut ShellConfig, change: &dyn Fn(&mut ShellConfig)| {
            let was = cfg.clone();
            change(cfg);
            cfg.language_changed(&was);
        };
        let mut set = cfg.clone();
        edit(&mut set, &|c| c.bar_mut().height = 52.0);
        edit(&mut set, &|c| c.bar_mut().height = BarForm::MATERIAL.height);
        switch(&mut set, DesignLanguage::default());
        assert_eq!(set.bar().height, BarForm::MATERIAL.height);

        for style in BarStyle::ALL {
            let mut styled = cfg.clone();
            edit(&mut styled, &|c| style.apply(c));
            let mut plain = ShellConfig::default();
            style.apply(&mut plain);
            let mut back = styled.clone();
            switch(&mut back, DesignLanguage::default());
            assert_eq!(BarForm::of(back.bar()), BarForm::of(plain.bar()), "{style:?}");
            edit(&mut styled, &crate::bar_styles::clear);
            assert_eq!(BarForm::of(styled.bar()), BarForm::MATERIAL, "{style:?} gone, the bar follows again");
            switch(&mut styled, DesignLanguage::default());
            assert_eq!(BarForm::of(styled.bar()), BarForm::of(&BarConfig::default()), "{style:?}");
        }
    }

    /// A bar written out in the roomier Material of before follows Material to
    /// today's; what was set by hand stays, also where it is the old value.
    #[test]
    fn a_bar_in_the_roomier_material_tightens_once() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().text_scale = BarForm::ROOMY.text_scale;
        switch(&mut cfg, DesignLanguage::Material);
        let own = cfg.bar().own_form;
        cfg.bar_mut().own_form.as_mut().unwrap().slim = false;
        BarForm::ROOMY.write(cfg.bar_mut());
        cfg.bar_mut().item_inset = 7.0;
        assert!(cfg.migrate_legacy());
        assert_eq!(BarForm::of(cfg.bar()), BarForm { text_scale: BarForm::ROOMY.text_scale, item_inset: 7.0, ..BarForm::MATERIAL });
        assert_eq!(cfg.bar().own_form, own, "the way back is as it was");
        cfg.bar_mut().height = BarForm::ROOMY.height;
        assert!(!cfg.migrate_legacy(), "only once");
        assert_eq!(cfg.bar().height, BarForm::ROOMY.height, "set again, it is yours");
        let kept: BarForm = toml::from_str("height = 40.0").unwrap();
        assert!(!kept.slim, "a form kept by an older Mandara");
        let mut plain = ShellConfig::default();
        BarForm::ROOMY.write(plain.bar_mut());
        assert!(!plain.migrate_legacy(), "a bar that never followed is yours");
    }

    /// A Look sets the main bar; the others keep following the language.
    #[test]
    fn a_look_leaves_your_other_bars_in_material() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        store.update(|c| {
            c.bars.bars.insert("second".into(), BarConfig::default());
            c.bars.order.push("second".into());
            c.style.language = DesignLanguage::Material;
        });
        let second = store.get().bars.bars["second"].clone();
        assert_eq!(BarForm::of(&second), BarForm::MATERIAL);
        let on = crate::looks::find("pharos-ink").unwrap().apply(store.get(), Default::default());
        store.replace(on);
        assert_eq!(store.get().bars.bars["second"], second);
        assert_eq!(store.get().bar().own_form, None);
        store.update(|c| c.style.language = DesignLanguage::default());
        assert_eq!(store.get().bars.bars["second"], BarConfig::default());
    }

    /// The language written into the file by hand brings the bars along too.
    #[test]
    fn a_language_set_in_the_file_brings_the_bars() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = crate::ConfigStore::open(&path).unwrap();
        store.update(|c| c.bar_mut().text_scale = 1.3);
        store.flush().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut file: toml_edit::DocumentMut = text.parse().unwrap();
        file["style"]["language"] = toml_edit::value("material");
        std::fs::write(&path, file.to_string()).unwrap();
        store.reload_from_disk().unwrap();
        assert_eq!((store.get().bar().height, store.get().bar().text_scale), (BarForm::MATERIAL.height, 1.3));
        // And back, with the bar edited in the same go.
        store.flush().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut file: toml_edit::DocumentMut = text.parse().unwrap();
        file["style"]["language"] = toml_edit::value("mandara");
        let id = store.get().bars.primary_id().unwrap().to_owned();
        file["bars"][id.as_str()]["opacity"] = toml_edit::value(0.5);
        std::fs::write(&path, file.to_string()).unwrap();
        store.reload_from_disk().unwrap();
        let bar = store.get().bar();
        assert_eq!((bar.height, bar.text_scale, bar.opacity), (BarForm::default().height, 1.3, 0.5));
        assert_eq!(bar.own_form, None);
    }

    #[test]
    fn material_keeps_a_motion_that_was_picked() {
        let m = DesignLanguage::Material;
        assert_eq!(m.motion(MotionConfig::default()).preset(), Some(MotionPreset::Expressive));
        for preset in MotionPreset::ALL.into_iter().filter(|p| *p != MotionPreset::Default) {
            let mut mine = MotionConfig::default();
            preset.apply(&mut mine);
            assert_eq!(m.motion(mine), mine, "{preset:?}");
        }
    }
}
