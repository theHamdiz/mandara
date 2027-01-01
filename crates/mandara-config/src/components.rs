//! Component designs (`[style]`): how the shell's own controls look.
//!
//! Every component has one design setting whose first design, *Classic*,
//! is exactly the look Mandara shipped before designs existed, and is the
//! default, so a config without these keys draws as it always did. Studio
//! → Themes → **Components** shows each design as a live preview, and its
//! **presets** ([`ComponentPreset`]) set every component at once.
//!
//! The designs only change shape, outline, elevation and motion: the roles
//! (a filled button stays the primary action, a tonal one secondary) and
//! the palette tokens stay the same.

use serde::{Deserialize, Serialize};

use crate::desktop::{SliderDesign, StyleConfig};

/// Buttons (`style.button_design`): the shell's text buttons in panels,
/// the sidebar and the main menu, Studio's buttons and the round icon
/// buttons.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ButtonDesign {
    /// Fully rounded pills; icon buttons are circles.
    #[default]
    Classic,
    /// Rounded squares (Material's square button shape).
    Square,
    /// Round at rest; the corners square off while you press, then spring
    /// back (Material 3 Expressive's shape morph).
    Expressive,
    /// Corners cut at 45 degrees.
    Cut,
    /// Soft raised buttons that lift on hover and settle when pressed.
    Elevated,
    /// Glossy pills: a soft sheen down the fill and a rim of light along
    /// the top edge.
    Glass,
    /// A leaf: the leading top and trailing bottom corners fully round, the
    /// other two small (mirrored right to left); the small ones round out
    /// while you press.
    Leaf,
}

impl ButtonDesign {
    pub const ALL: [ButtonDesign; 7] = [ButtonDesign::Classic, ButtonDesign::Square, ButtonDesign::Expressive, ButtonDesign::Cut, ButtonDesign::Elevated, ButtonDesign::Glass, ButtonDesign::Leaf];
}

/// Switches, check boxes and radio buttons (`style.toggle_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToggleDesign {
    /// The gradient pill switch with a glowing knob, and each surface's own
    /// check boxes and radio buttons.
    #[default]
    Classic,
    /// Material 3: an outlined track whose small thumb grows and carries a
    /// check when on, square-ish check boxes and ringed radio buttons.
    Material,
    /// Material 3 Expressive: the thumb stretches while it travels, a check
    /// box rounds into a circle as it fills, the radio dot springs in.
    Expressive,
    /// Soft and round: circular check boxes and a filled thumb.
    Round,
    /// A slim rail under a large raised knob; soft rounded check boxes.
    Slim,
    /// Tiles: a rounded-rectangle track and knob, crisp check boxes.
    Tile,
}

impl ToggleDesign {
    pub const ALL: [ToggleDesign; 6] = [ToggleDesign::Classic, ToggleDesign::Material, ToggleDesign::Expressive, ToggleDesign::Round, ToggleDesign::Slim, ToggleDesign::Tile];
}

/// Text fields and search fields (`style.input_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputDesign {
    /// A rounded tonal field with an accent edge while focused.
    #[default]
    Classic,
    /// Material 3 filled: a tonal field with square bottom corners and an
    /// underline that thickens in the accent colour while focused.
    Filled,
    /// Material 3 outlined: an outline that thickens while focused, with
    /// the hint floating up into it once you type.
    Outlined,
    /// A fully rounded field with an accent ring while focused.
    Pill,
    /// No box: a hairline under the text that turns accent and thicker
    /// while focused.
    Underline,
    /// A soft well sunk into its surface, with an accent ring while
    /// focused.
    Inset,
}

impl InputDesign {
    pub const ALL: [InputDesign; 6] = [InputDesign::Classic, InputDesign::Filled, InputDesign::Outlined, InputDesign::Pill, InputDesign::Underline, InputDesign::Inset];
}

/// Chips and segmented choices (`style.chip_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChipDesign {
    /// Options as pills on one tonal track; filled chips.
    #[default]
    Classic,
    /// Material 3: outlined segmented buttons with a check on the chosen
    /// one, outlined filter chips.
    Material,
    /// Material 3 Expressive: separate connected buttons with small inner
    /// corners; the chosen one rounds fully.
    Connected,
    /// Tabs: the options as plain labels over a hairline, the chosen one in
    /// the accent with a bar under it; chips are underlined labels.
    Tabs,
}

impl ChipDesign {
    pub const ALL: [ChipDesign; 4] = [ChipDesign::Classic, ChipDesign::Material, ChipDesign::Connected, ChipDesign::Tabs];
}

/// Progress bars and meters (`style.progress_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProgressDesign {
    /// A rounded track with the fill over it.
    #[default]
    Classic,
    /// Material 3: the fill, a small gap, then the track ending in a stop
    /// dot.
    Material,
    /// Material 3 Expressive: the fill drawn as a gentle wave.
    Wavy,
    /// Ten rounded steps.
    Segmented,
    /// A row of round dots that light up one after another.
    Dots,
    /// The fill over a hairline rail.
    Rail,
}

impl ProgressDesign {
    pub const ALL: [ProgressDesign; 6] = [ProgressDesign::Classic, ProgressDesign::Material, ProgressDesign::Wavy, ProgressDesign::Segmented, ProgressDesign::Dots, ProgressDesign::Rail];
}

/// The corner family of cards and panels' inner surfaces
/// (`style.surface_corners`); `style.radius_scale` still sets how large
/// the corners are.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceCorners {
    /// Every corner rounded alike.
    #[default]
    Rounded,
    /// Material 3 Expressive's mixed corners: the leading top and trailing
    /// bottom corners large, the other two small (mirrored right to left).
    Asymmetric,
    /// Small, crisp corners.
    Square,
    /// Continuous superellipse corners, smoother than a circle's.
    Squircle,
    /// Corners cut at 45 degrees.
    Cut,
}

impl SurfaceCorners {
    pub const ALL: [SurfaceCorners; 5] = [SurfaceCorners::Rounded, SurfaceCorners::Asymmetric, SurfaceCorners::Square, SurfaceCorners::Squircle, SurfaceCorners::Cut];
}

/// How cards stand off their panel (`style.card_style`). Panels and
/// popups keep `style.shadows` and `style.borders`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardStyle {
    /// A tonal surface with a soft specular rim.
    #[default]
    Tonal,
    /// Raised on a soft shadow (none while `style.shadows` is off).
    Raised,
    /// A flat surface with a fine outline.
    Outlined,
    /// Sunk into its panel: a deeper fill with a soft inner shade along
    /// the top.
    Inset,
}

impl CardStyle {
    pub const ALL: [CardStyle; 4] = [CardStyle::Tonal, CardStyle::Raised, CardStyle::Outlined, CardStyle::Inset];
}

/// How rows of panels and lists sit together (`style.list_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ListDesign {
    /// Plain rows on their panel, tinted while the pointer is over them.
    #[default]
    Classic,
    /// One block of tonal rows a hair apart: large corners at the block's
    /// ends, small ones between rows.
    Grouped,
    /// Every row a rounded tonal bar of its own.
    Separated,
}

impl ListDesign {
    pub const ALL: [ListDesign; 3] = [ListDesign::Classic, ListDesign::Grouped, ListDesign::Separated];
}

/// The tiles of quick settings (`style.tile_design`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TileDesign {
    /// The same rounded corners whether a tile is on or off.
    #[default]
    Classic,
    /// A pill while off, a rounded square while on, springing between the
    /// two when it switches.
    Morph,
}

impl TileDesign {
    pub const ALL: [TileDesign; 2] = [TileDesign::Classic, TileDesign::Morph];
}

/// The plate behind an icon (`style.badge_shape`): panel headers, rows,
/// quick settings, notifications and on-screen displays.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BadgeShape {
    /// Each surface's own: a soft rounded square in panels, a circle in
    /// on-screen displays, a bare icon in rows.
    #[default]
    Classic,
    Circle,
    Squircle,
    /// A round cookie with a scalloped edge.
    Cookie,
    /// Broad round petals.
    Flower,
    /// A sun: many small rays round the edge.
    Sunny,
    /// A doorway: round on top, square at its foot.
    Arch,
    /// A pill lying on its side.
    Pill,
    /// A shape and tone of its own for every item, always the same for the
    /// same one.
    Mixed,
}

impl BadgeShape {
    pub const ALL: [BadgeShape; 9] =
        [BadgeShape::Classic, BadgeShape::Circle, BadgeShape::Squircle, BadgeShape::Cookie, BadgeShape::Flower, BadgeShape::Sunny, BadgeShape::Arch, BadgeShape::Pill, BadgeShape::Mixed];
}

/// What answers a press on a row, tile or button (`style.press_feedback`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PressFeedback {
    /// The tint and shape change of each control's own design.
    #[default]
    Classic,
    /// A ring of light that spreads from under the pointer as well.
    Ripple,
}

impl PressFeedback {
    pub const ALL: [PressFeedback; 2] = [PressFeedback::Classic, PressFeedback::Ripple];
}

/// A one-click set of component designs (Studio → Themes → Components).
/// Presets set only the design settings: corner size, shadows, panel edges
/// and the slider handle stay yours.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ComponentPreset {
    Classic,
    MaterialYou,
    Expressive,
    Minimal,
    BrutalistSoft,
    /// Glossy pills with a rim of light, round toggles and a slim rail.
    Glass,
    /// Fine lines: underlined fields, tabs, a slim switch and rails.
    Hairline,
    /// Raised buttons over sunken fields and cards.
    SoftTouch,
    /// Leaf buttons, bouncy toggles, dotted meters and mixed corners.
    Playful,
    /// Tiles and steps: square buttons and switches, crisp corners.
    Blocks,
    /// Bold tonal blocks: grouped lists, tiles that change shape, icons on
    /// badges of every shape and presses that ripple.
    Tonal,
}

/// The design settings a preset writes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ComponentDesigns {
    pub slider: SliderDesign,
    pub button: ButtonDesign,
    pub toggle: ToggleDesign,
    pub input: InputDesign,
    pub chip: ChipDesign,
    pub progress: ProgressDesign,
    pub corners: SurfaceCorners,
    pub card: CardStyle,
    pub list: ListDesign,
    pub tile: TileDesign,
    pub badge: BadgeShape,
    pub press: PressFeedback,
}

impl ComponentDesigns {
    /// Every design as Mandara shipped before designs existed.
    pub const CLASSIC: Self = Self {
        slider: SliderDesign::Classic,
        button: ButtonDesign::Classic,
        toggle: ToggleDesign::Classic,
        input: InputDesign::Classic,
        chip: ChipDesign::Classic,
        progress: ProgressDesign::Classic,
        corners: SurfaceCorners::Rounded,
        card: CardStyle::Tonal,
        list: ListDesign::Classic,
        tile: TileDesign::Classic,
        badge: BadgeShape::Classic,
        press: PressFeedback::Classic,
    };
}

impl ComponentPreset {
    pub const ALL: [ComponentPreset; 11] = [
        ComponentPreset::Classic,
        ComponentPreset::MaterialYou,
        ComponentPreset::Expressive,
        ComponentPreset::Minimal,
        ComponentPreset::BrutalistSoft,
        ComponentPreset::Glass,
        ComponentPreset::Hairline,
        ComponentPreset::SoftTouch,
        ComponentPreset::Playful,
        ComponentPreset::Blocks,
        ComponentPreset::Tonal,
    ];

    /// The designs this preset picks.
    pub const fn designs(self) -> ComponentDesigns {
        use ComponentPreset as P;
        match self {
            P::Classic => ComponentDesigns::CLASSIC,
            P::MaterialYou => ComponentDesigns {
                slider: SliderDesign::Continuous,
                button: ButtonDesign::Classic,
                toggle: ToggleDesign::Material,
                input: InputDesign::Filled,
                chip: ChipDesign::Material,
                progress: ProgressDesign::Material,
                corners: SurfaceCorners::Rounded,
                card: CardStyle::Tonal,
                ..ComponentDesigns::CLASSIC
            },
            P::Expressive => ComponentDesigns {
                slider: SliderDesign::Wavy,
                button: ButtonDesign::Expressive,
                toggle: ToggleDesign::Expressive,
                input: InputDesign::Pill,
                chip: ChipDesign::Connected,
                progress: ProgressDesign::Wavy,
                corners: SurfaceCorners::Asymmetric,
                card: CardStyle::Raised,
                ..ComponentDesigns::CLASSIC
            },
            P::Minimal => ComponentDesigns {
                slider: SliderDesign::Continuous,
                button: ButtonDesign::Square,
                toggle: ToggleDesign::Round,
                input: InputDesign::Outlined,
                chip: ChipDesign::Material,
                progress: ProgressDesign::Material,
                corners: SurfaceCorners::Squircle,
                card: CardStyle::Outlined,
                ..ComponentDesigns::CLASSIC
            },
            P::BrutalistSoft => ComponentDesigns {
                slider: SliderDesign::Segmented,
                button: ButtonDesign::Cut,
                toggle: ToggleDesign::Material,
                input: InputDesign::Outlined,
                chip: ChipDesign::Connected,
                progress: ProgressDesign::Segmented,
                corners: SurfaceCorners::Cut,
                card: CardStyle::Outlined,
                ..ComponentDesigns::CLASSIC
            },
            P::Glass => ComponentDesigns {
                slider: SliderDesign::Pill,
                button: ButtonDesign::Glass,
                toggle: ToggleDesign::Round,
                input: InputDesign::Pill,
                chip: ChipDesign::Classic,
                progress: ProgressDesign::Rail,
                corners: SurfaceCorners::Squircle,
                card: CardStyle::Raised,
                ..ComponentDesigns::CLASSIC
            },
            P::Hairline => ComponentDesigns {
                slider: SliderDesign::Continuous,
                button: ButtonDesign::Square,
                toggle: ToggleDesign::Slim,
                input: InputDesign::Underline,
                chip: ChipDesign::Tabs,
                progress: ProgressDesign::Rail,
                corners: SurfaceCorners::Rounded,
                card: CardStyle::Outlined,
                ..ComponentDesigns::CLASSIC
            },
            P::SoftTouch => ComponentDesigns {
                slider: SliderDesign::Classic,
                button: ButtonDesign::Elevated,
                toggle: ToggleDesign::Slim,
                input: InputDesign::Inset,
                chip: ChipDesign::Connected,
                progress: ProgressDesign::Classic,
                corners: SurfaceCorners::Rounded,
                card: CardStyle::Inset,
                ..ComponentDesigns::CLASSIC
            },
            P::Playful => ComponentDesigns {
                slider: SliderDesign::Pill,
                button: ButtonDesign::Leaf,
                toggle: ToggleDesign::Expressive,
                input: InputDesign::Pill,
                chip: ChipDesign::Connected,
                progress: ProgressDesign::Dots,
                corners: SurfaceCorners::Asymmetric,
                card: CardStyle::Tonal,
                ..ComponentDesigns::CLASSIC
            },
            P::Blocks => ComponentDesigns {
                slider: SliderDesign::Segmented,
                button: ButtonDesign::Square,
                toggle: ToggleDesign::Tile,
                input: InputDesign::Filled,
                chip: ChipDesign::Material,
                progress: ProgressDesign::Segmented,
                corners: SurfaceCorners::Square,
                card: CardStyle::Outlined,
                ..ComponentDesigns::CLASSIC
            },
            P::Tonal => ComponentDesigns {
                slider: SliderDesign::Continuous,
                button: ButtonDesign::Expressive,
                toggle: ToggleDesign::Material,
                input: InputDesign::Filled,
                chip: ChipDesign::Connected,
                progress: ProgressDesign::Wavy,
                corners: SurfaceCorners::Rounded,
                card: CardStyle::Tonal,
                list: ListDesign::Grouped,
                tile: TileDesign::Morph,
                badge: BadgeShape::Mixed,
                press: PressFeedback::Ripple,
            },
        }
    }

    /// Writes this preset's designs into `style`, nothing else.
    pub fn apply(self, style: &mut StyleConfig) {
        let d = self.designs();
        style.slider_design = d.slider;
        style.button_design = d.button;
        style.toggle_design = d.toggle;
        style.input_design = d.input;
        style.chip_design = d.chip;
        style.progress_design = d.progress;
        style.surface_corners = d.corners;
        style.card_style = d.card;
        style.list_design = d.list;
        style.tile_design = d.tile;
        style.badge_shape = d.badge;
        style.press_feedback = d.press;
    }

    /// The preset `style` matches exactly, if any.
    pub fn current(style: &StyleConfig) -> Option<ComponentPreset> {
        Self::ALL.into_iter().find(|p| ComponentDesigns::of(style) == p.designs())
    }
}

impl ComponentDesigns {
    /// The designs set in `style`.
    pub const fn of(style: &StyleConfig) -> Self {
        Self {
            slider: style.slider_design,
            button: style.button_design,
            toggle: style.toggle_design,
            input: style.input_design,
            chip: style.chip_design,
            progress: style.progress_design,
            corners: style.surface_corners,
            card: style.card_style,
            list: style.list_design,
            tile: style.tile_design,
            badge: style.badge_shape,
            press: style.press_feedback,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config from before component designs (v0.23.0, with the slider
    /// design) loads every component in its classic look, keeps what it
    /// had, and reads back unchanged once saved.
    #[test]
    fn older_configs_keep_every_classic_design() {
        let fresh: crate::ShellConfig = toml::from_str("").unwrap();
        assert_eq!(ComponentDesigns::of(&fresh.style), ComponentPreset::Classic.designs());
        assert_eq!(ComponentPreset::current(&fresh.style), Some(ComponentPreset::Classic));
        let old: crate::ShellConfig = toml::from_str("[style]\nradius_scale = 0.8\nshadows = false\nslider_design = \"wavy\"").unwrap();
        assert_eq!((old.style.radius_scale, old.style.shadows, old.style.slider_design), (0.8, false, SliderDesign::Wavy));
        let d = ComponentDesigns::of(&old.style);
        assert_eq!((d.button, d.toggle, d.input, d.chip, d.progress, d.corners, d.card), (ButtonDesign::Classic, ToggleDesign::Classic, InputDesign::Classic, ChipDesign::Classic, ProgressDesign::Classic, SurfaceCorners::Rounded, CardStyle::Tonal));
        assert_eq!((d.list, d.tile, d.badge, d.press), (ListDesign::Classic, TileDesign::Classic, BadgeShape::Classic, PressFeedback::Classic));
        assert_eq!(ComponentPreset::current(&old.style), None, "a lone wavy slider is no preset");
        let saved = toml::to_string(&old.style).unwrap();
        let back: StyleConfig = toml::from_str(&saved).unwrap();
        assert_eq!(back, old.style);
    }

    /// Every design reads and writes as its kebab-case name, and an unknown
    /// one is reported rather than guessed.
    #[test]
    fn every_design_round_trips_by_name() {
        fn check<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug + Copy>(all: &[T], names: &[&str]) {
            assert_eq!(all.len(), names.len());
            for (design, name) in all.iter().zip(names) {
                assert_eq!(serde_json::to_value(design).unwrap(), serde_json::Value::from(*name));
                assert_eq!(serde_json::from_value::<T>(serde_json::Value::from(*name)).unwrap(), *design);
            }
            assert!(serde_json::from_value::<T>(serde_json::Value::from("zigzag")).is_err());
        }
        check(&ButtonDesign::ALL, &["classic", "square", "expressive", "cut", "elevated", "glass", "leaf"]);
        check(&ToggleDesign::ALL, &["classic", "material", "expressive", "round", "slim", "tile"]);
        check(&InputDesign::ALL, &["classic", "filled", "outlined", "pill", "underline", "inset"]);
        check(&ChipDesign::ALL, &["classic", "material", "connected", "tabs"]);
        check(&ProgressDesign::ALL, &["classic", "material", "wavy", "segmented", "dots", "rail"]);
        check(&SurfaceCorners::ALL, &["rounded", "asymmetric", "square", "squircle", "cut"]);
        check(&CardStyle::ALL, &["tonal", "raised", "outlined", "inset"]);
        check(&ListDesign::ALL, &["classic", "grouped", "separated"]);
        check(&TileDesign::ALL, &["classic", "morph"]);
        check(&BadgeShape::ALL, &["classic", "circle", "squircle", "cookie", "flower", "sunny", "arch", "pill", "mixed"]);
        check(&PressFeedback::ALL, &["classic", "ripple"]);
        // Each design's default is its first, classic one.
        assert_eq!((ListDesign::default(), TileDesign::default(), BadgeShape::default(), PressFeedback::default()), (ListDesign::ALL[0], TileDesign::ALL[0], BadgeShape::ALL[0], PressFeedback::ALL[0]));
        assert_eq!((ButtonDesign::default(), ToggleDesign::default(), InputDesign::default()), (ButtonDesign::ALL[0], ToggleDesign::ALL[0], InputDesign::ALL[0]));
        assert_eq!((ChipDesign::default(), ProgressDesign::default(), SurfaceCorners::default(), CardStyle::default()), (ChipDesign::ALL[0], ProgressDesign::ALL[0], SurfaceCorners::ALL[0], CardStyle::ALL[0]));
    }

    /// How many of the designs two sets of designs pick differently.
    fn differences(a: ComponentDesigns, b: ComponentDesigns) -> usize {
        [a.slider != b.slider, a.button != b.button, a.toggle != b.toggle, a.input != b.input, a.chip != b.chip, a.progress != b.progress, a.corners != b.corners, a.card != b.card, a.list != b.list, a.tile != b.tile, a.badge != b.badge, a.press != b.press].into_iter().filter(|d| *d).count()
    }

    /// Every two presets read as different personalities, not one design
    /// swapped. A preset differs from every other in at least three
    /// designs, so at least
    /// two components besides any one atom look different, while leaving
    /// room for presets that share a family trait (two kinds of pill, two
    /// kinds of outline). And Studio's preset tile pictures a preset by its
    /// button, switch and meter, and by a badge where it has one, so at a
    /// glance two tiles differ in at least two of those.
    #[test]
    fn every_two_presets_differ_at_a_glance() {
        const LEAST_DIFFERENCES: usize = 3;
        for (i, a) in ComponentPreset::ALL.iter().enumerate() {
            for b in &ComponentPreset::ALL[i + 1..] {
                let (da, db) = (a.designs(), b.designs());
                assert!(differences(da, db) >= LEAST_DIFFERENCES, "{a:?} and {b:?} differ in only {} designs", differences(da, db));
                let pictured = [da.button != db.button, da.toggle != db.toggle, da.progress != db.progress, da.badge != db.badge].into_iter().filter(|d| *d).count();
                assert!(pictured >= 2, "{a:?} and {b:?}: their preset tiles look alike");
            }
        }
        // Each design picked by some preset (a new design isn't left out of
        // every personality), except the corner families a preset can do
        // without.
        let all: Vec<ComponentDesigns> = ComponentPreset::ALL.iter().map(|p| p.designs()).collect();
        assert!(ButtonDesign::ALL.iter().all(|d| all.iter().any(|p| p.button == *d)));
        assert!(ToggleDesign::ALL.iter().all(|d| all.iter().any(|p| p.toggle == *d)));
        assert!(InputDesign::ALL.iter().all(|d| all.iter().any(|p| p.input == *d)));
        assert!(ChipDesign::ALL.iter().all(|d| all.iter().any(|p| p.chip == *d)));
        assert!(ProgressDesign::ALL.iter().all(|d| all.iter().any(|p| p.progress == *d)));
        assert!(CardStyle::ALL.iter().all(|d| all.iter().any(|p| p.card == *d)));
        assert!(SliderDesign::ALL.iter().all(|d| all.iter().any(|p| p.slider == *d)));
        assert!(all.iter().any(|p| (p.list, p.tile, p.press) != (ListDesign::Classic, TileDesign::Classic, PressFeedback::Classic)));
        assert_eq!(ComponentPreset::ALL.len(), 11);
        assert_eq!(ComponentPreset::ALL[0], ComponentPreset::Classic, "Classic first: the default");
    }

    /// Presets are distinct, each is recognised once applied, and applying
    /// one leaves every other style setting alone.
    #[test]
    fn presets_set_only_the_designs_and_are_recognised() {
        for (i, a) in ComponentPreset::ALL.iter().enumerate() {
            for b in &ComponentPreset::ALL[i + 1..] {
                assert_ne!(a.designs(), b.designs(), "{a:?} and {b:?} differ");
            }
            let mut style = StyleConfig { radius_scale: 1.4, shadows: false, borders: false, backdrop_dim: 0.3, ..StyleConfig::default() };
            style.slider_handle = crate::desktop::SliderHandle::None;
            style.slider_visualizer = crate::desktop::SliderVisualizer::Both;
            style.slider_visualizer_style = crate::desktop::SliderVisualizerStyle::Wave;
            let before = style.clone();
            a.apply(&mut style);
            assert_eq!(ComponentPreset::current(&style), Some(*a));
            assert_eq!((style.radius_scale, style.shadows, style.borders, style.backdrop_dim, style.slider_handle), (before.radius_scale, before.shadows, before.borders, before.backdrop_dim, before.slider_handle), "{a:?}: only the designs change");
            assert_eq!((style.slider_visualizer, style.slider_visualizer_style), (before.slider_visualizer, before.slider_visualizer_style), "{a:?}: sliders stay your visualizers");
        }
    }
}
