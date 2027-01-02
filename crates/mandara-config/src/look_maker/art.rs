//! Art directions: what makes a made Look one composition.
//!
//! A [`Direction`] is an idea carried through everything: colours, type, the
//! bar, corners, the clock and its plate, an ornament behind it
//! ([`crate::desktop_widgets::DecorShape`]), and how the dock, the panels,
//! the sidebar and the lock screen are made. It narrows what the seed draws
//! from; what you answer or set yourself still wins, and the seed still
//! chooses within it (an ornament's own numbers, sizes, plates, faces), so
//! one direction alone gives thousands of desktops.
//!
//! The widgets come out as an ordinary list ([`desktop`]) and the rest as
//! ordinary settings ([`finish`]): a saved one holds nothing special.

use super::voice::Voice;
use super::{Arranged, Bar, Corners, Desk, Dice, Mood, Placed, Wishes, rounded};
use crate::bar_styles::BarStyle as S;
use crate::alerts::{NotificationDesign, OsdDesign};
use crate::components::{BadgeShape, ComponentPreset as P, ListDesign, PressFeedback, TileDesign};
use crate::desktop::{DesignLanguage, InkStyle, LockAvatarShape, LockClockColor, LockClockStyle, LockFieldStyle, SurfaceTexture};
use crate::desktop_cards as cards;
use crate::desktop_widgets::{
    Align, Anchor, Chrome, ClockFace, ClockWidget, DateLayout, DateStyle, DateWidget, DecorShape, Decoration, Depth, DesktopWidget, DialMarks, Effect, HandStyle, Look, MonitorRow,
    MonitorStyle, MonitorWidget, Period, Placement, PlaneVisualizer, Plate, PlateShape, ProgressStyle, ProgressWidget, SecondsStyle, ShadowKind, TemplateLine, Tone, VisualizerShape,
    WidgetKind,
};
use crate::dock::{AttentionFeedback, DockIndicator, DockMaterial, DockReveal, DockSpringFeel, HoverMotion, IndicatorMotion, ItemMotion, LaunchFeedback, MinimizeFeedback, SeparatorStyle, TooltipStyle};
use crate::grain::{Grain, GrainStyle, GrainTint};
use crate::looks::{LookBar, LookDef, LookVisualizer};
use crate::surfaces::{
    BarCapsuleFill, BarIconFill, BarIconShape, BarItemShape, BarSeparator, MenuRail, MenuRailHeight, MenuTileSurface, PanelAnchor, PanelAnimation, SidebarAttach, SidebarHeader, SurfaceBlur, TabPosition,
};
use crate::workflow::SwitcherStyle;
use crate::{BarLayout, BarPillRows, BarPosition, ShellConfig};
use mandara_theme::SchemeVariant as V;

/// An art direction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Art {
    LiquidGlass,
    Aurora,
    Comic,
    Editorial,
    Bauhaus,
    Swiss,
    Deco,
    Botanical,
    Zen,
    Terminal,
    Scrapbook,
    Windows,
    Synthwave,
    Observatory,
    Blueprint,
    Seaside,
    Neon,
    Paper,
    Monolith,
    Mashrabiya,
    Skyline,
    CutPaper,
    Porcelain,
    Desert,
    Tonal,
}

/// How painted widgets are dressed.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum Skin {
    /// Ink straight on the wallpaper.
    Bare,
    /// The same with a soft shadow.
    Lifted,
    Glow,
    Glass,
    /// Glass in a shape of its own.
    GlassShape(PlateShape),
    Solid,
    SolidShape(PlateShape),
    /// A thick outline on a hard shadow.
    Ink,
    /// A thin outline and nothing behind it.
    Wire,
    /// Cut corners in an outline.
    Hud,
    Window,
    Tape,
    Polaroid,
    /// Torn paper.
    Torn,
}

/// What stands behind and beside the widgets.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum Scene {
    /// A round ornament round a clock in the middle: shape, the fewest and
    /// most parts, and line width.
    Halo(DecorShape, (u32, u32), f32),
    /// A strip across the bottom edge: shape, parts, height.
    Ground(DecorShape, (u32, u32), f32),
    /// A tall ornament on the free side: shape, parts, width and height.
    Beside(DecorShape, (u32, u32), (f32, f32)),
    /// An ornament in a free corner: shape, parts, width and height.
    Corner(DecorShape, (u32, u32), (f32, f32)),
    /// A visualizer turning round a clock in the middle.
    Pulse,
    /// The day of the month, very large, on the free side.
    BigDay,
    /// Two fine lines above and under the clock in the middle.
    Lines,
}

/// What the dock, panels, sidebar and lock screen are made of.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum Matter {
    /// Clear, blurred, with rims of light.
    Glass,
    /// Soft and slightly see-through.
    Frost,
    /// Opaque, calm surfaces.
    Matt,
    /// Fine lines, no shadows.
    Line,
    /// Thick outlines and hard shadows.
    Ink,
}

/// One direction: everything in it goes together.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Direction {
    pub art: Art,
    pub moods: &'static [Mood],
    /// Dark or light, where it needs one.
    pub dark: Option<bool>,
    /// Hues it is made for (none: any).
    pub hues: &'static [(f32, f32)],
    pub chroma: (f32, f32),
    pub variants: &'static [V],
    pub bars: &'static [Bar],
    /// Text and headings.
    pub fonts: &'static [(&'static str, &'static str)],
    pub clocks: &'static [ClockFace],
    pub corners: Corners,
    pub components: &'static [P],
    pub skins: &'static [Skin],
    pub scenes: &'static [Scene],
    pub matter: Matter,
    pub grain: GrainStyle,
}

const fn plain(layout: BarLayout) -> Bar {
    Bar::Plain(layout)
}
const fn style(style: S) -> Bar {
    Bar::Style(style)
}

use BarLayout as L;
use ClockFace as F;
use DecorShape as D;
use Scene::{Beside, BigDay, Corner, Ground, Halo, Lines, Pulse};

const SANS: (&str, &str) = ("Inter", "Inter");
const ROUNDED: (&str, &str) = ("Inter", "Alexandria");
const SERIF: (&str, &str) = ("Inter", "Amiri");
const POSTER: (&str, &str) = ("Inter", "Bangers");
const CODE: (&str, &str) = ("JetBrains Mono", "JetBrains Mono");
const LABEL: (&str, &str) = ("Inter", "JetBrains Mono");

const DIRECTIONS: [Direction; 25] = [
    Direction {
        art: Art::LiquidGlass,
        moods: &[Mood::Calm, Mood::Elegant, Mood::Lively],
        dark: None,
        hues: &[],
        chroma: (0.05, 0.13),
        variants: &[V::TonalSpot, V::Vibrant],
        bars: &[plain(L::FloatingPills), plain(L::ContiguousIsland), plain(L::Notch), style(S::Segmented)],
        fonts: &[SANS, ROUNDED],
        clocks: &[F::Stack, F::Ring, F::Analog, F::Minimal, F::Stacked, F::Shape],
        corners: Corners::Round,
        components: &[P::Glass],
        skins: &[Skin::Glass, Skin::GlassShape(PlateShape::Squircle), Skin::GlassShape(PlateShape::Circle)],
        scenes: &[Halo(D::Rings, (4, 9), 1.5), Pulse, Corner(D::Orbits, (3, 6), (360.0, 360.0))],
        matter: Matter::Glass,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Aurora,
        moods: &[Mood::Lively, Mood::Calm],
        dark: Some(true),
        hues: &[(150.0, 200.0), (280.0, 330.0)],
        chroma: (0.12, 0.19),
        variants: &[V::Vibrant, V::Expressive],
        bars: &[plain(L::ContiguousIsland), plain(L::FloatingPills), plain(L::Micro), style(S::Segmented)],
        fonts: &[ROUNDED],
        clocks: &[F::Superscript, F::Ring, F::Orbit, F::Stacked, F::Minimal],
        corners: Corners::Round,
        components: &[P::Expressive, P::Glass],
        skins: &[Skin::Glow, Skin::Bare],
        scenes: &[Ground(D::Waves, (9, 22), 260.0), Halo(D::Seeds, (9, 18), 2.0), Pulse],
        matter: Matter::Frost,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Comic,
        moods: &[Mood::Playful, Mood::Lively],
        dark: None,
        hues: &[(20.0, 110.0), (330.0, 360.0), (190.0, 250.0)],
        chroma: (0.15, 0.2),
        variants: &[V::Vibrant, V::FruitSalad],
        bars: &[plain(L::FloatingPills), style(S::TileDock), style(S::Expressive)],
        fonts: &[POSTER],
        clocks: &[F::Hud, F::Headline, F::Boxes, F::Shape, F::DayBlock],
        corners: Corners::Soft,
        components: &[P::Expressive, P::Blocks],
        skins: &[Skin::Ink],
        scenes: &[Halo(D::Rays, (18, 36), 4.0), Corner(D::Dots, (12, 20), (440.0, 260.0)), Ground(D::Dots, (28, 40), 220.0)],
        matter: Matter::Ink,
        grain: GrainStyle::Speckle,
    },
    Direction {
        art: Art::Editorial,
        moods: &[Mood::Elegant, Mood::Focused],
        dark: None,
        hues: &[],
        chroma: (0.02, 0.08),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[plain(L::Hairline), plain(L::MinimalEdge), style(S::MontazaPier)],
        fonts: &[SERIF],
        clocks: &[F::Template, F::DayNumeral, F::Greeting, F::Word, F::Numerals],
        corners: Corners::Sharp,
        components: &[P::Hairline, P::Minimal],
        skins: &[Skin::Bare, Skin::Lifted],
        scenes: &[BigDay, Lines, Beside(D::Sprig, (6, 11), (320.0, 760.0))],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Bauhaus,
        moods: &[Mood::Playful, Mood::Focused],
        dark: None,
        hues: &[(20.0, 45.0), (75.0, 100.0), (245.0, 270.0)],
        chroma: (0.14, 0.19),
        variants: &[V::Fidelity, V::FruitSalad],
        bars: &[style(S::TileDock), plain(L::MinimalEdge), style(S::Expressive)],
        fonts: &[SANS, ROUNDED],
        clocks: &[F::Boxes, F::Stack, F::Shape, F::Template, F::Binary],
        corners: Corners::Sharp,
        components: &[P::Blocks, P::BrutalistSoft],
        skins: &[Skin::Solid, Skin::Bare, Skin::SolidShape(PlateShape::Circle)],
        scenes: &[Beside(D::Tiles, (3, 5), (400.0, 800.0)), Corner(D::Tiles, (4, 7), (440.0, 330.0)), Ground(D::Tiles, (16, 26), 220.0)],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Swiss,
        moods: &[Mood::Focused, Mood::Calm],
        dark: Some(false),
        hues: &[(20.0, 40.0), (250.0, 265.0)],
        chroma: (0.12, 0.18),
        variants: &[V::Fidelity, V::Monochrome],
        bars: &[plain(L::MinimalEdge), plain(L::Hairline), style(S::Taskbar)],
        fonts: &[SANS],
        clocks: &[F::Template, F::Stack, F::Minimal, F::Headline],
        corners: Corners::Sharp,
        components: &[P::Minimal, P::Hairline],
        skins: &[Skin::Bare],
        scenes: &[BigDay, Lines, Corner(D::Stripes, (5, 12), (360.0, 360.0))],
        matter: Matter::Line,
        grain: GrainStyle::None,
    },
    Direction {
        art: Art::Deco,
        moods: &[Mood::Elegant, Mood::Retro],
        dark: Some(true),
        hues: &[(75.0, 98.0), (160.0, 185.0)],
        chroma: (0.07, 0.12),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[plain(L::Notch), style(S::StanleyBridge), style(S::PharosBeam), plain(L::Hairline)],
        fonts: &[SERIF, ROUNDED],
        clocks: &[F::Analog, F::Classic, F::Numerals, F::Superscript],
        corners: Corners::Sharp,
        components: &[P::Hairline, P::Minimal],
        skins: &[Skin::Bare, Skin::Wire],
        scenes: &[Halo(D::Rays, (24, 40), 2.0), Corner(D::Arches, (6, 12), (440.0, 300.0)), Ground(D::Arches, (7, 14), 300.0)],
        matter: Matter::Line,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Botanical,
        moods: &[Mood::Calm, Mood::Elegant],
        dark: None,
        hues: &[(118.0, 165.0), (40.0, 75.0)],
        chroma: (0.05, 0.11),
        variants: &[V::TonalSpot, V::Fidelity],
        bars: &[style(S::MontazaPier), plain(L::FloatingPills), plain(L::MinimalEdge), plain(L::Micro)],
        fonts: &[SERIF, ROUNDED],
        clocks: &[F::Greeting, F::DayNumeral, F::Minimal, F::Word, F::Analog],
        corners: Corners::Soft,
        components: &[P::MaterialYou, P::Playful, P::SoftTouch],
        skins: &[Skin::Bare, Skin::Lifted, Skin::SolidShape(PlateShape::Flower)],
        scenes: &[Beside(D::Sprig, (7, 14), (360.0, 780.0)), Halo(D::Seeds, (8, 16), 2.0), Corner(D::Sprig, (5, 9), (260.0, 360.0))],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Zen,
        moods: &[Mood::Calm, Mood::Elegant],
        dark: None,
        hues: &[(15.0, 45.0), (90.0, 130.0), (230.0, 260.0)],
        chroma: (0.02, 0.09),
        variants: &[V::TonalSpot, V::Fidelity],
        bars: &[plain(L::Micro), plain(L::Hairline), plain(L::ContiguousIsland)],
        fonts: &[SERIF, SANS],
        clocks: &[F::Minimal, F::Classic, F::Word, F::Stack, F::Superscript],
        corners: Corners::Soft,
        components: &[P::Minimal, P::SoftTouch, P::Hairline],
        skins: &[Skin::Bare],
        scenes: &[Halo(D::Brush, (1, 1), 12.0), Halo(D::Brush, (1, 1), 20.0), Ground(D::Hills, (3, 5), 240.0)],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Terminal,
        moods: &[Mood::Retro, Mood::Focused],
        dark: Some(true),
        hues: &[(135.0, 155.0), (70.0, 90.0), (195.0, 215.0)],
        chroma: (0.13, 0.19),
        variants: &[V::Fidelity, V::Vibrant],
        bars: &[style(S::SystemMonitor), plain(L::Hairline), plain(L::MinimalEdge)],
        fonts: &[CODE],
        clocks: &[F::Pixel, F::DotMatrix, F::Binary, F::Hud],
        corners: Corners::Sharp,
        components: &[P::Hairline, P::BrutalistSoft],
        skins: &[Skin::Hud, Skin::Wire, Skin::Window, Skin::Glow],
        scenes: &[Corner(D::Dots, (16, 28), (460.0, 260.0)), Lines, Beside(D::Grid, (8, 16), (420.0, 760.0))],
        matter: Matter::Line,
        grain: GrainStyle::Speckle,
    },
    Direction {
        art: Art::Scrapbook,
        moods: &[Mood::Playful, Mood::Calm],
        dark: Some(false),
        hues: &[(10.0, 100.0), (320.0, 360.0)],
        chroma: (0.08, 0.15),
        variants: &[V::TonalSpot, V::FruitSalad],
        bars: &[style(S::TileDock), plain(L::FloatingPills), style(S::Rail)],
        fonts: &[SERIF, ROUNDED],
        clocks: &[F::Stack, F::Minimal, F::DayNumeral, F::Shape, F::Template],
        corners: Corners::Soft,
        components: &[P::Playful, P::SoftTouch],
        skins: &[Skin::Tape, Skin::Polaroid, Skin::Torn],
        scenes: &[Corner(D::Confetti, (8, 16), (440.0, 340.0)), Beside(D::Sprig, (6, 10), (280.0, 620.0)), Corner(D::Tape, (4, 9), (260.0, 52.0))],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Windows,
        moods: &[Mood::Retro, Mood::Playful],
        dark: None,
        hues: &[(180.0, 215.0), (320.0, 350.0)],
        chroma: (0.09, 0.15),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[style(S::Taskbar), plain(L::MinimalEdge)],
        fonts: &[LABEL, SANS],
        clocks: &[F::Pixel, F::Boxes, F::Stack, F::SplitFlap],
        corners: Corners::Sharp,
        components: &[P::Blocks, P::BrutalistSoft, P::SoftTouch],
        skins: &[Skin::Window],
        scenes: &[Corner(D::Grid, (10, 18), (420.0, 300.0)), Corner(D::Confetti, (9, 18), (420.0, 300.0)), Ground(D::Dots, (30, 40), 180.0)],
        matter: Matter::Matt,
        grain: GrainStyle::None,
    },
    Direction {
        art: Art::Synthwave,
        moods: &[Mood::Retro, Mood::Lively],
        dark: Some(true),
        hues: &[(300.0, 350.0)],
        chroma: (0.16, 0.21),
        variants: &[V::Vibrant, V::Expressive],
        bars: &[plain(L::FloatingPills), plain(L::Notch), style(S::RamlTram)],
        fonts: &[LABEL, CODE],
        clocks: &[F::Hud, F::Superscript, F::Nixie, F::Pixel],
        corners: Corners::Soft,
        components: &[P::Glass, P::Expressive],
        skins: &[Skin::Glow],
        scenes: &[Ground(D::Grid, (24, 40), 260.0), Ground(D::Skyline, (18, 32), 260.0), Halo(D::Rings, (6, 12), 2.5), Pulse],
        matter: Matter::Glass,
        grain: GrainStyle::Film,
    },
    Direction {
        art: Art::Observatory,
        moods: &[Mood::Elegant, Mood::Calm, Mood::Focused],
        dark: Some(true),
        hues: &[(230.0, 285.0)],
        chroma: (0.05, 0.11),
        variants: &[V::TonalSpot, V::Fidelity],
        bars: &[plain(L::Hairline), plain(L::Micro), plain(L::Notch), style(S::PharosBeam)],
        fonts: &[SERIF, LABEL],
        clocks: &[F::Orbit, F::Analog, F::Minimal, F::Ring, F::Classic],
        corners: Corners::Soft,
        components: &[P::Hairline, P::Glass, P::Minimal],
        skins: &[Skin::Bare],
        scenes: &[Halo(D::Orbits, (4, 9), 1.5), Corner(D::Constellation, (9, 18), (460.0, 320.0)), Ground(D::Constellation, (24, 40), 260.0)],
        matter: Matter::Frost,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Blueprint,
        moods: &[Mood::Focused, Mood::Retro],
        dark: Some(true),
        hues: &[(238.0, 262.0)],
        chroma: (0.1, 0.16),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[plain(L::MinimalEdge), plain(L::Hairline), style(S::StanleyBridge)],
        fonts: &[LABEL, CODE],
        clocks: &[F::Template, F::Stack, F::Analog, F::Headline],
        corners: Corners::Sharp,
        components: &[P::Hairline, P::Minimal],
        skins: &[Skin::Wire, Skin::Hud],
        scenes: &[Halo(D::Grid, (16, 28), 1.0), Beside(D::Grid, (8, 14), (420.0, 780.0)), Halo(D::Rosette, (6, 12), 1.0)],
        matter: Matter::Line,
        grain: GrainStyle::None,
    },
    Direction {
        art: Art::Seaside,
        moods: &[Mood::Calm, Mood::Lively],
        dark: None,
        hues: &[(185.0, 245.0)],
        chroma: (0.08, 0.14),
        variants: &[V::TonalSpot, V::Fidelity, V::Vibrant],
        bars: &[style(S::Rail), style(S::PharosBeam), plain(L::FloatingPills), style(S::StanleyBridge), plain(L::ContiguousIsland)],
        fonts: &[ROUNDED],
        clocks: &[F::Greeting, F::Stacked, F::Ring, F::Minimal, F::DayBlock],
        corners: Corners::Round,
        components: &[P::MaterialYou, P::SoftTouch, P::Playful],
        skins: &[Skin::Lifted, Skin::Bare, Skin::Glass],
        scenes: &[Ground(D::Waves, (5, 12), 220.0), Ground(D::Hills, (4, 7), 260.0), Halo(D::Rings, (3, 6), 3.0)],
        matter: Matter::Frost,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Neon,
        moods: &[Mood::Lively, Mood::Retro],
        dark: Some(true),
        hues: &[(130.0, 155.0), (185.0, 215.0), (320.0, 355.0), (100.0, 120.0)],
        chroma: (0.17, 0.22),
        variants: &[V::Vibrant, V::Fidelity],
        bars: &[plain(L::Hairline), plain(L::FloatingPills), style(S::Segmented), style(S::RamlTram)],
        fonts: &[SANS, LABEL],
        clocks: &[F::Nixie, F::Ring, F::Superscript, F::Orbit, F::Stack],
        corners: Corners::Round,
        components: &[P::Expressive, P::Glass, P::Hairline],
        skins: &[Skin::Glow],
        scenes: &[Pulse, Halo(D::Star, (12, 24), 2.0), Halo(D::Rings, (2, 4), 5.0)],
        matter: Matter::Glass,
        grain: GrainStyle::None,
    },
    Direction {
        art: Art::Paper,
        moods: &[Mood::Focused, Mood::Calm],
        dark: Some(false),
        hues: &[(50.0, 100.0)],
        chroma: (0.02, 0.06),
        variants: &[V::TonalSpot, V::Fidelity],
        bars: &[plain(L::MinimalEdge), style(S::MontazaPier), style(S::Taskbar)],
        fonts: &[SERIF],
        clocks: &[F::Greeting, F::Word, F::Template, F::DayNumeral],
        corners: Corners::Soft,
        components: &[P::Minimal, P::Hairline, P::SoftTouch],
        skins: &[Skin::Torn, Skin::Bare, Skin::Solid],
        scenes: &[Lines, Corner(D::Sprig, (5, 9), (260.0, 360.0)), Beside(D::Stripes, (18, 34), (300.0, 760.0))],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Monolith,
        moods: &[Mood::Elegant, Mood::Focused],
        dark: Some(true),
        hues: &[],
        chroma: (0.0, 0.06),
        variants: &[V::Monochrome, V::TonalSpot],
        bars: &[plain(L::Notch), plain(L::Micro), plain(L::MinimalEdge)],
        fonts: &[SANS],
        clocks: &[F::Stack, F::Stacked, F::Superscript, F::Template],
        corners: Corners::Soft,
        components: &[P::Minimal, P::Classic],
        skins: &[Skin::Bare, Skin::Lifted, Skin::Solid],
        scenes: &[BigDay, Corner(D::Disc, (1, 1), (340.0, 340.0)), Halo(D::Circle, (1, 1), 1.5)],
        matter: Matter::Matt,
        grain: GrainStyle::Film,
    },
    Direction {
        art: Art::Mashrabiya,
        moods: &[Mood::Elegant, Mood::Calm],
        dark: None,
        hues: &[(60.0, 95.0), (165.0, 200.0), (245.0, 265.0)],
        chroma: (0.07, 0.13),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[style(S::MontazaPier), style(S::StanleyBridge), plain(L::ContiguousIsland), plain(L::Hairline)],
        fonts: &[SERIF, ROUNDED],
        clocks: &[F::Analog, F::Numerals, F::Classic, F::Minimal, F::Ring],
        corners: Corners::Soft,
        components: &[P::MaterialYou, P::Hairline, P::Classic],
        skins: &[Skin::Bare],
        scenes: &[Halo(D::Star, (8, 20), 2.5), Halo(D::Rosette, (8, 16), 1.5), Corner(D::Star, (8, 16), (360.0, 360.0))],
        matter: Matter::Frost,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Skyline,
        moods: &[Mood::Lively, Mood::Retro],
        dark: Some(true),
        hues: &[(25.0, 75.0), (255.0, 300.0)],
        chroma: (0.09, 0.16),
        variants: &[V::TonalSpot, V::Vibrant],
        bars: &[plain(L::Notch), style(S::RamlTram), plain(L::ContiguousIsland), plain(L::FloatingPills)],
        fonts: &[ROUNDED, SANS],
        clocks: &[F::DayBlock, F::Headline, F::Stacked, F::SplitFlap, F::Superscript],
        corners: Corners::Soft,
        components: &[P::Classic, P::MaterialYou, P::Glass],
        skins: &[Skin::Lifted, Skin::Bare],
        scenes: &[Ground(D::Skyline, (16, 40), 280.0), Beside(D::Skyline, (4, 7), (420.0, 760.0))],
        matter: Matter::Frost,
        grain: GrainStyle::Film,
    },
    Direction {
        art: Art::CutPaper,
        moods: &[Mood::Playful, Mood::Lively],
        dark: None,
        hues: &[],
        chroma: (0.13, 0.19),
        variants: &[V::FruitSalad, V::Expressive, V::Vibrant],
        bars: &[style(S::Expressive), style(S::TileDock), style(S::Rail), plain(L::FloatingPills)],
        fonts: &[ROUNDED, POSTER],
        clocks: &[F::Shape, F::Boxes, F::DayBlock, F::Stack],
        corners: Corners::Round,
        components: &[P::Playful, P::Expressive],
        skins: &[Skin::SolidShape(PlateShape::Cookie), Skin::SolidShape(PlateShape::Flower), Skin::Bare, Skin::SolidShape(PlateShape::Squircle)],
        scenes: &[Corner(D::Confetti, (9, 20), (460.0, 340.0)), Beside(D::Confetti, (10, 20), (380.0, 780.0)), Ground(D::Confetti, (30, 40), 240.0)],
        matter: Matter::Matt,
        grain: GrainStyle::Paper,
    },
    Direction {
        art: Art::Porcelain,
        moods: &[Mood::Elegant, Mood::Calm],
        dark: Some(false),
        hues: &[(235.0, 262.0), (150.0, 180.0)],
        chroma: (0.06, 0.13),
        variants: &[V::Fidelity, V::TonalSpot],
        bars: &[style(S::Segmented), plain(L::ContiguousIsland), plain(L::FloatingPills), style(S::MontazaPier)],
        fonts: &[SERIF, ROUNDED],
        clocks: &[F::Analog, F::Ring, F::Shape, F::Numerals, F::Minimal],
        corners: Corners::Round,
        components: &[P::SoftTouch, P::MaterialYou],
        skins: &[Skin::SolidShape(PlateShape::Circle), Skin::Solid, Skin::Lifted],
        scenes: &[Halo(D::Rosette, (8, 18), 2.0), Beside(D::Sprig, (8, 14), (340.0, 780.0)), Corner(D::Rosette, (6, 14), (360.0, 360.0))],
        matter: Matter::Frost,
        grain: GrainStyle::Fine,
    },
    Direction {
        art: Art::Desert,
        moods: &[Mood::Calm, Mood::Elegant, Mood::Lively],
        dark: None,
        hues: &[(35.0, 85.0)],
        chroma: (0.08, 0.14),
        variants: &[V::TonalSpot, V::Fidelity, V::Vibrant],
        bars: &[plain(L::ContiguousIsland), style(S::StanleyBridge), plain(L::FloatingPills), plain(L::Micro)],
        fonts: &[ROUNDED, SERIF],
        clocks: &[F::Stacked, F::Minimal, F::Greeting, F::DayNumeral, F::Classic],
        corners: Corners::Soft,
        components: &[P::MaterialYou, P::Classic, P::SoftTouch],
        skins: &[Skin::Lifted, Skin::Bare],
        scenes: &[Ground(D::Hills, (3, 8), 280.0), Halo(D::Rays, (20, 40), 2.0)],
        matter: Matter::Frost,
        grain: GrainStyle::Paper,
    },
    // Big opaque blocks in tones of one colour; what sets it apart from the
    // rest is in [`Elements`].
    Direction {
        art: Art::Tonal,
        moods: &[Mood::Lively, Mood::Playful, Mood::Calm],
        dark: None,
        hues: &[],
        chroma: (0.08, 0.17),
        variants: &[V::TonalSpot, V::Vibrant],
        bars: &[style(S::Expressive), plain(L::FloatingPills), plain(L::ContiguousIsland), plain(L::MinimalEdge)],
        fonts: &[ROUNDED, SANS],
        clocks: &[F::Shape, F::Stack, F::Stacked, F::DayBlock, F::Boxes, F::Analog],
        corners: Corners::Round,
        components: &[P::Tonal],
        skins: &[Skin::SolidShape(PlateShape::Cookie), Skin::SolidShape(PlateShape::Squircle), Skin::SolidShape(PlateShape::Flower), Skin::Solid, Skin::Bare],
        scenes: &[Corner(D::Disc, (1, 1), (360.0, 360.0)), Ground(D::Hills, (3, 6), 240.0), Halo(D::Seeds, (8, 14), 4.0), Beside(D::Confetti, (8, 14), (380.0, 760.0))],
        matter: Matter::Matt,
        grain: GrainStyle::None,
    },
];

/// The directions a seed picks from first. One added since has a chance of
/// its own beside them ([`Art::draw`]), so the rest of the seeds keep the
/// direction, and the Look, they always had.
const FIRST: usize = 24;

impl Art {
    pub const ALL: [Art; 25] = {
        let mut all = [Art::LiquidGlass; DIRECTIONS.len()];
        let mut i = 0;
        while i < DIRECTIONS.len() {
            all[i] = DIRECTIONS[i].art;
            i += 1;
        }
        all
    };

    pub(super) fn direction(self) -> &'static Direction {
        DIRECTIONS.iter().find(|d| d.art == self).unwrap_or(&DIRECTIONS[0])
    }

    /// The direction `seed` takes: one that suits the mood, or any.
    pub(super) fn draw(seed: u64, w: &Wishes) -> Self {
        w.own.art.unwrap_or_else(|| {
            let (first, since) = DIRECTIONS.split_at(FIRST);
            let suits = |d: &&Direction| w.mood.is_none_or(|m| d.moods.contains(&m));
            let from: Vec<Art> = first.iter().filter(suits).map(|d| d.art).collect();
            // Each as likely as any other.
            let mut share = from.len();
            for (d, part) in since.iter().filter(suits).zip(["art 2"]) {
                share += 1;
                if Dice::new(seed, part).chance(1.0 / share as f32) {
                    return d.art;
                }
            }
            Dice::new(seed, "art").pick(&from)
        })
    }
}

// ── The scene ───────────────────────────────────────────────────────────

/// How large each clock face paints at most, whatever the time (reference
/// px): what a scene leaves room for. `mandara-ui` measures the real ones against it.
pub fn clock_size(face: ClockFace) -> (f32, f32) {
    match face {
        F::Stacked | F::Classic | F::Arabic | F::Superscript => (300.0, 405.0),
        F::Headline => (810.0, 102.0),
        F::DayBlock => (835.0, 227.0),
        F::Ring | F::Orbit => (345.0, 348.0),
        F::Greeting => (378.0, 264.0),
        F::DayNumeral => (636.0, 366.0),
        F::Minimal => (402.0, 171.0),
        F::Analog => (345.0, 354.0),
        F::Stack => (243.0, 423.0),
        F::Shape => (315.0, 345.0),
        F::DotMatrix | F::Pixel => (374.0, 143.0),
        F::Boxes => (420.0, 176.0),
        F::Hud => (804.0, 129.0),
        F::Template => (440.0, 300.0),
        F::Numerals => (530.0, 405.0),
        F::Word => (534.0, 174.0),
        F::SplitFlap | F::Nixie => (384.0, 165.0),
        F::Binary => (318.0, 198.0),
    }
}

/// How far a clock's own ink reaches from its middle.
fn reach(face: ClockFace) -> f32 {
    let (w, h) = clock_size(face);
    if face == F::Orbit { w.max(h) / 2.0 } else { w.hypot(h) / 2.0 }
}

/// The open middle of a round ornament, as a part of its radius, with air
/// round the clock in it.
const MIDDLE: f32 = 0.52;
/// Diameters of a round ornament.
const HALO: (f32, f32) = (600.0, 780.0);
/// The smallest a clock gets to fit one.
const LEAST_CLOCK_SCALE: f32 = 0.75;
/// Air between a clock and the landscape under it (reference px).
const ABOVE_GROUND: f32 = 28.0;
/// Wider than this (reference px), a clock in the middle takes no plate.
const WIDE_CLOCK: f32 = 450.0;
/// Inset from the display's edges (fractions of the display).
const MARGIN: (f32, f32) = (0.04, 0.07);
/// Further in, under a bar along the top (a fraction of the display).
const UNDER_BAR: f32 = 0.025;
/// A Look's ornaments together, at most (reference px²): each px is held
/// while the desktop shows.
pub const ORNAMENT_AREA: f32 = 700_000.0;

impl Scene {
    /// It frames a clock in the middle.
    pub(super) fn centred(self) -> bool {
        matches!(self, Halo(..) | Pulse | Lines)
    }
}

/// The scene behind `desk`, if one of the direction's fits it. `at`: where
/// everything goes while nothing is framed in the middle.
pub(super) fn draw_scene(seed: u64, v: &Voice, desk: &Desk, at: &Arranged, placed: Placed, w: &Wishes) -> Option<Scene> {
    if w.own.ornament == Some(false) || w.amount == Some(super::Amount::Nothing) {
        return None;
    }
    let mut dice = Dice::new(seed, "scene");
    let scenes = v.scenes;
    // On a plate of its language a clock would cover what frames it.
    let framed = |face| v.language == DesignLanguage::Mandara || !crate::widget_language::stands_on_a_card(face);
    let first = (dice.next() % scenes.len() as u64) as usize;
    let held = Held::by([at.clock, at.monitor, at.calendar, at.music], desk.visualizer);
    let sided = matches!(desk.clock, Some(F::DayNumeral | F::DayBlock));
    (0..scenes.len()).map(|i| scenes[(first + i) % scenes.len()]).find(|scene| {
        let low = placed.bar_at_bottom();
        match scene {
            Halo(..) => desk.clock.is_some_and(|f| framed(f) && MIDDLE * HALO.1 / 2.0 / reach(f) >= LEAST_CLOCK_SCALE),
            // It listens to music, so only where a visualizer may be.
            Pulse => desk.clock.is_some_and(|f| framed(f) && reach(f) < 280.0) && desk.visualizer == LookVisualizer::None && w.own.visualizer.is_none() && w.amount != Some(super::Amount::Clock),
            Lines => desk.clock.is_some_and(|f| framed(f) && clock_size(f).0 < 600.0),
            Ground(..) => !low && desk.visualizer == LookVisualizer::None,
            // Another of the same is no company.
            BigDay => !sided && held.sides().next().is_some(),
            Beside(..) => held.sides().next().is_some(),
            Corner(..) => held.corners().next().is_some(),
        }
    })
}

/// The anchors `def`'s parts and `scene` hold.
struct Held(Vec<Anchor>);

impl Held {
    fn by(places: [Option<Anchor>; 4], visualizer: LookVisualizer) -> Self {
        let mut held: Vec<Anchor> = places.into_iter().flatten().collect();
        match visualizer {
            LookVisualizer::None => {}
            LookVisualizer::Framed => held.push(Anchor::BottomLeft),
            LookVisualizer::Wave | LookVisualizer::Mirrored => held.extend([Anchor::BottomLeft, Anchor::Bottom, Anchor::BottomRight]),
        }
        Self(held)
    }

    fn free(&self, places: &[Anchor]) -> bool {
        !places.iter().any(|a| self.0.contains(a))
    }

    /// The sides nothing stands on, with all they reach over.
    fn sides(&self) -> impl Iterator<Item = (Anchor, [Anchor; 3])> {
        use Anchor::{BottomLeft, BottomRight, Left, Right, TopLeft, TopRight};
        [(Right, [TopRight, Right, BottomRight]), (Left, [TopLeft, Left, BottomLeft])].into_iter().filter(|(_, whole)| self.free(whole))
    }

    /// The corners with nothing beside them.
    fn corners(&self) -> impl Iterator<Item = Anchor> {
        use Anchor::{BottomLeft, BottomRight, Left, Right, TopLeft, TopRight};
        [(BottomRight, Right), (TopRight, Right), (BottomLeft, Left), (TopLeft, Left)].into_iter().filter(|(corner, side)| self.free(&[*corner, *side])).map(|(corner, _)| corner)
    }

    /// Takes a side nothing stands on.
    fn side(&mut self, dice: &mut Dice) -> Option<Anchor> {
        let sides: Vec<_> = self.sides().collect();
        let (side, whole) = *sides.get(dice.next() as usize % sides.len().max(1))?;
        self.0.extend(whole);
        Some(side)
    }

    /// Takes a corner with nothing beside it.
    fn corner(&mut self, dice: &mut Dice) -> Option<Anchor> {
        let corners: Vec<_> = self.corners().collect();
        let corner = *corners.get(dice.next() as usize % corners.len().max(1))?;
        self.0.push(corner);
        Some(corner)
    }
}

/// A place at `anchor`, in from the edges it touches.
fn place(anchor: Anchor, depth: Depth) -> Placement {
    let (fx, fy) = anchor.fraction();
    let inward = |f: f32, d: f32| if f < 0.25 { d } else if f > 0.75 { -d } else { 0.0 };
    Placement { anchor, x: inward(fx, MARGIN.0), y: inward(fy, MARGIN.1), depth, ..Placement::default() }
}

fn ornament(shape: DecorShape, count: u32, (width, height): (f32, f32), stroke: f32, seed: u32) -> Decoration {
    let mut look = Look::default();
    // One ink only: more often than not the accent. (A plain disc of the
    // text's colour would be a hole in the picture.)
    if shape == D::Disc || matches!(shape, D::Circle | D::Dots | D::Stripes | D::Waves | D::Brush) && !seed.is_multiple_of(3) {
        look.tone = Tone::Accent;
    }
    Decoration { look, shape, count, width, height, stroke, seed: if shape.varies() { seed } else { 0 }, ..Decoration::default() }
}

fn widget(place: Placement, kind: WidgetKind) -> DesktopWidget {
    DesktopWidget { place, kind, ..DesktopWidget::default() }
}

fn count(dice: &mut Dice, (lo, hi): (u32, u32)) -> u32 {
    lo + (dice.next() % u64::from(hi - lo + 1)) as u32
}

/// `def`'s desktop: its own parts dressed in the direction's skin, and the
/// scene with them.
pub(super) fn desktop(def: &LookDef, d: &Voice, scene: Option<Scene>, seed: u64, w: &Wishes) -> Vec<DesktopWidget> {
    let mut dice = Dice::new(seed, "skin");
    let skin = dice.pick(d.skins).without_shapes(w.own.ornament == Some(false));
    let mut held = Held::by([def.clock.map(|(_, a)| a), def.monitor, def.calendar, def.now_playing], def.visualizer);
    let mut list = Vec::new();
    // A clock in a ring keeps to its middle.
    let mut clock_scale = None;
    let mut sky = Dice::new(seed, "scene parts");
    match scene {
        Some(Halo(shape, parts, stroke)) => {
            let across = sky.within(HALO).round();
            let see_through = matches!(shape, D::Rosette | D::Grid);
            let least = def.clock.map_or(0.0, |(f, _)| reach(f) * LEAST_CLOCK_SCALE * 2.0 / MIDDLE);
            let across = across.max(least).min(HALO.1);
            let mut p = place(Anchor::Center, Depth::Behind);
            p.opacity = rounded(if see_through { sky.within((0.35, 0.55)) } else { sky.within((0.6, 0.95)) });
            let n = count(&mut sky, parts);
            list.push(widget(p, WidgetKind::Decoration(ornament(shape, n, (across, across), stroke, sky.next() as u32))));
            clock_scale = def.clock.map(|(f, _)| (MIDDLE * across / 2.0 / reach(f)).min(1.25));
        }
        Some(Pulse) => {
            let radius = def.clock.map_or(200.0, |(f, _)| reach(f) + 36.0).round();
            let mut visualizer = PlaneVisualizer {
                shape: VisualizerShape::Radial,
                bars: count(&mut sky, (48, 96)),
                length: radius * 2.0,
                height: sky.within((60.0, 120.0)).round(),
                gap: rounded(sky.within((0.25, 0.65))),
                ..PlaneVisualizer::default()
            };
            visualizer.look.tone = Tone::Accent;
            clock_scale = Some(1.0);
            list.push(widget(place(Anchor::Center, Depth::Behind), WidgetKind::Visualizer(visualizer)));
        }
        Some(Lines) => {
            let (cw, ch) = match def.clock {
                // As tall as the lines it writes, with their leading.
                Some((F::Template, _)) => (clock_size(F::Template).0, own_lines(&mut Dice::new(seed, "clock parts")).iter().map(|line| line.1 * 1.25).sum()),
                clock => clock.map_or((400.0, 200.0), |(f, _)| clock_size(f)),
            };
            clock_scale = Some(1.0);
            for way in [-1.0, 1.0] {
                let mut p = place(Anchor::Center, Depth::Front);
                p.y = way * (ch / 2.0 + 72.0) / REFERENCE;
                p.opacity = 0.7;
                list.push(widget(p, WidgetKind::Decoration(ornament(D::Rule, 1, ((cw * 0.9).round(), 2.0), if way < 0.0 { 3.0 } else { 1.0 }, 0))));
            }
        }
        Some(Ground(shape, parts, height)) => {
            let mut p = place(Anchor::Bottom, Depth::Behind);
            p.y = 0.0;
            p.opacity = rounded(sky.within((0.55, 0.9)));
            let n = count(&mut sky, parts);
            let mut d = ornament(shape, n, (1920.0, height), 2.0, sky.next() as u32);
            d.across = true;
            list.push(widget(p, WidgetKind::Decoration(d)));
        }
        Some(Beside(shape, parts, size)) => {
            if let Some(side) = held.side(&mut sky) {
                let mut p = place(side, Depth::Behind);
                p.opacity = rounded(sky.within((0.55, 0.92)));
                let n = count(&mut sky, parts);
                list.push(widget(p, WidgetKind::Decoration(ornament(shape, n, size, 3.0, sky.next() as u32))));
            }
        }
        Some(Corner(shape, parts, size)) => {
            if let Some(corner) = held.corner(&mut sky) {
                let mut p = place(corner, Depth::Behind);
                p.opacity = rounded(sky.within((0.55, 0.95)));
                let n = count(&mut sky, parts);
                list.push(widget(p, WidgetKind::Decoration(ornament(shape, n, size, 3.0, sky.next() as u32))));
            }
        }
        Some(BigDay) => {
            if let Some(side) = held.side(&mut sky) {
                let mut p = place(side, Depth::Behind);
                p.opacity = rounded(sky.within((0.16, 0.3)));
                let lines = vec![TemplateLine { text: "{dd}".into(), size: 460.0, weight: sky.pick(&[200, 500, 800]), ..TemplateLine::default() }];
                let mut clock = ClockWidget { face: F::Template, lines, ..ClockWidget::default() };
                clock.look.font = crate::desktop_widgets::FontRole::Display;
                list.push(widget(p, WidgetKind::Clock(clock)));
            }
        }
        None => {}
    }
    for mut part in def.widgets() {
        match &mut part.kind {
            WidgetKind::Clock(clock) => {
                let centred = scene.is_some_and(Scene::centred);
                dress_clock(clock, d, seed);
                // A plate would cover what surrounds it, and a wide one reach
                // what stands at the sides.
                let wide = part.place.anchor == Anchor::Center && clock_size(clock.face).0 > WIDE_CLOCK;
                let scale = skin.dress(&mut clock.look, clock_size(clock.face), centred || wide, seed);
                part.place.scale = rounded(clock_scale.unwrap_or(part.place.scale * scale));
                // In the middle it ends above a landscape.
                if let Some(Ground(_, _, height)) = scene
                    && part.place.anchor.fraction().1 == 0.5
                {
                    let room = REFERENCE / 2.0 - height - ABOVE_GROUND;
                    part.place.scale = part.place.scale.min(rounded(room * 2.0 / clock_size(clock.face).1));
                }
                skin.tilt(&mut part.place, &mut dice);
            }
            WidgetKind::Monitor(monitor) => {
                dress_monitor(monitor, d, seed);
                part.place.scale = skin.dress(&mut monitor.look, (260.0, 420.0), false, seed);
            }
            WidgetKind::Card(card) if card.card == cards::CALENDAR => {
                // Painted in the direction's own style, or the card.
                let grounded = matches!(scene, Some(Ground(..))) && part.place.anchor.fraction().1 > 0.75;
                if !grounded && w.own.calendar.is_none() && dice.chance(0.7) {
                    let mut date = DateWidget { layout: date_layout(d.art, &mut dice), marker: marker(d.corners, &mut dice), week_numbers: dice.chance(0.2), ..DateWidget::default() };
                    part.place.scale = skin.dress(&mut date.look, (320.0, 280.0), false, seed);
                    part.kind = WidgetKind::Date(date);
                    skin.tilt(&mut part.place, &mut dice);
                }
            }
            _ => {}
        }
        list.push(part);
    }
    // How far the day, month or year is, where a corner is left.
    let few = !matches!(w.amount, Some(super::Amount::Nothing | super::Amount::Clock));
    if few && list.len() < 4 && dice.chance(0.3) && let Some(corner) = held.corner(&mut dice) {
        let style = match d.corners {
            Corners::Round => dice.pick(&[ProgressStyle::WavyRing, ProgressStyle::Ring]),
            Corners::Soft => dice.pick(&[ProgressStyle::Ring, ProgressStyle::Dots]),
            Corners::Sharp => dice.pick(&[ProgressStyle::Bar, ProgressStyle::Dots]),
        };
        // A year of dots would be a wall of them.
        let period = if style == ProgressStyle::Dots { dice.pick(&[Period::Day, Period::Month]) } else { dice.pick(&[Period::Day, Period::Month, Period::Year]) };
        let mut progress = ProgressWidget { period, style, ..ProgressWidget::default() };
        let size = if matches!(style, ProgressStyle::Ring | ProgressStyle::WavyRing) { (262.0, 276.0) } else { (420.0, 98.0) };
        let scale = skin.dress(&mut progress.look, size, scene.is_some_and(|s| matches!(s, Ground(..))), seed);
        let mut p = place(corner, Depth::Front);
        p.scale = rounded(0.8 * scale);
        // Over a landscape it would be lost.
        if !(matches!(scene, Some(Ground(..))) && corner.fraction().1 > 0.75) {
            list.push(widget(p, WidgetKind::Progress(progress)));
        }
    }
    // Insets count from the display's edge, so what stands under a bar would
    // be nearer to it than the rest is to its edges. Not where something
    // else stands below it.
    if def.position() == BarPosition::Top {
        let sides: Vec<f32> = list.iter().map(|p| p.place.anchor.fraction()).filter(|f| f.1 == 0.5).map(|f| f.0).collect();
        let free = |p: &DesktopWidget| { let f = p.place.anchor.fraction(); f.1 < 0.25 && !sides.contains(&f.0) };
        for part in list.iter_mut().filter(|p| free(p)) {
            part.place.y = rounded(part.place.y + UNDER_BAR);
        }
    }
    list
}

/// The reference display's height, px.
const REFERENCE: f32 = crate::desktop_widgets::ranges::REFERENCE_HEIGHT_PX;

fn date_layout(art: Art, dice: &mut Dice) -> DateLayout {
    use DateLayout as T;
    dice.pick(match art {
        Art::Comic | Art::Bauhaus | Art::CutPaper | Art::Monolith | Art::Swiss | Art::Tonal => &[T::Tile, T::Month][..],
        Art::Scrapbook | Art::Paper | Art::Editorial => &[T::Ticket, T::Tile, T::Month],
        Art::Deco | Art::Skyline | Art::Windows | Art::Terminal => &[T::Perpetual, T::Month, T::Week],
        Art::Observatory | Art::Mashrabiya | Art::Desert | Art::Zen => &[T::MoonCalendar, T::Month],
        _ => &[T::Month, T::Week, T::Tile],
    })
}

/// The shape that marks today.
fn marker(corners: Corners, dice: &mut Dice) -> PlateShape {
    use PlateShape as P;
    dice.pick(match corners {
        Corners::Sharp => &[P::Rect, P::Chamfer, P::Skew][..],
        Corners::Soft => &[P::Squircle, P::Circle, P::Pentagon],
        Corners::Round => &[P::Circle, P::Cookie, P::Flower],
    })
}

/// Lines of the clock whose lines a direction writes itself. They hold only
/// the date and time, so they are in your own language.
const LINES: [&[(&str, f32, u16, f32, bool)]; 6] = [
    &[("{weekday}", 30.0, 500, 0.8, true), ("{time}", 150.0, 700, 1.0, false), ("{day} {month}", 30.0, 400, 0.8, false)],
    &[("{HH}", 190.0, 800, 1.0, false), ("{mm}", 190.0, 200, 1.0, true), ("{weekday}", 26.0, 500, 0.75, false)],
    &[("{day} {month} {year}", 24.0, 500, 0.75, false), ("{weekday}", 92.0, 700, 1.0, false), ("{time}", 64.0, 300, 1.0, true)],
    &[("{time}", 170.0, 200, 1.0, false), ("{weekday}, {day} {month}", 28.0, 600, 0.9, true)],
    &[("{greeting}", 34.0, 400, 0.85, false), ("{time}", 160.0, 600, 1.0, true)],
    &[("{dd}", 230.0, 800, 1.0, true), ("{month} {year}", 34.0, 600, 0.9, false), ("{time}", 48.0, 300, 0.9, false)],
];

/// The first thing drawn for a clock's parts.
fn own_lines(dice: &mut Dice) -> &'static [(&'static str, f32, u16, f32, bool)] {
    dice.pick(&LINES)
}

/// How a clock of this direction is built.
fn dress_clock(clock: &mut ClockWidget, d: &Voice, seed: u64) {
    let mut dice = Dice::new(seed, "clock parts");
    clock.look.font = crate::desktop_widgets::FontRole::Display;
    if clock.face == F::Template {
        clock.lines = own_lines(&mut dice).iter().map(|&(text, size, weight, opacity, accent)| TemplateLine { text: text.into(), size, weight, opacity, accent, caps: d.matter == Matter::Line }).collect();
        clock.look.align = dice.pick(&[Align::Auto, Align::Auto, Align::Center]);
    }
    let analog = &mut clock.analog;
    (analog.dial, analog.dial_fill, analog.marks, analog.hour_hand) = match d.corners {
        Corners::Round => (dice.pick(&[PlateShape::Circle, PlateShape::Cookie, PlateShape::Flower, PlateShape::Squircle]), dice.chance(0.6), dice.pick(&[DialMarks::Dots, DialMarks::None, DialMarks::Numbers]), dice.pick(&[HandStyle::Fill, HandStyle::Classic])),
        Corners::Soft => (dice.pick(&[PlateShape::Circle, PlateShape::Squircle]), dice.chance(0.4), dice.pick(&[DialMarks::Ticks, DialMarks::Numbers, DialMarks::Dots]), dice.pick(&[HandStyle::Classic, HandStyle::Hollow])),
        Corners::Sharp => (dice.pick(&[PlateShape::Circle, PlateShape::Pentagon, PlateShape::Rect]), dice.chance(0.3), dice.pick(&[DialMarks::Ticks, DialMarks::None]), dice.pick(&[HandStyle::Hollow, HandStyle::Classic])),
    };
    analog.seconds_style = dice.pick(&[SecondsStyle::Hand, SecondsStyle::Dot]);
    analog.date_style = dice.pick(&[DateStyle::Under, DateStyle::Under, DateStyle::Bubble, DateStyle::Box]);
    let options = &mut clock.face_options;
    options.shape = dice.pick(match d.corners {
        Corners::Round => &[PlateShape::Cookie, PlateShape::Flower, PlateShape::Circle][..],
        Corners::Soft => &[PlateShape::Squircle, PlateShape::Pentagon],
        Corners::Sharp => &[PlateShape::Chamfer, PlateShape::Rect, PlateShape::Pentagon],
    });
    options.box_shape = marker(d.corners, &mut dice);
    options.square_dots = d.corners == Corners::Sharp;
    options.week_strip = dice.chance(0.5);
    options.moon = dice.chance(0.4);
    options.two_tone = Dice::new(seed, "two tones").chance(if d.corners == Corners::Round { 0.6 } else { 0.25 });
}

/// The monitor in the direction's own instruments.
fn dress_monitor(monitor: &mut MonitorWidget, d: &Voice, seed: u64) {
    use MonitorStyle as M;
    let mut dice = Dice::new(seed, "monitor parts");
    monitor.style = dice.pick(match d.corners {
        Corners::Round => &[M::Gauges, M::Pills, M::Pills, M::Headline, M::Bars][..],
        Corners::Soft => &[M::Column, M::Gauges, M::Pills, M::Headline, M::Bars],
        Corners::Sharp => &[M::Column, M::Meters, M::Headline, M::Bars],
    });
    if monitor.style == M::Pills {
        // Two of them in every row.
        monitor.rows = vec![MonitorRow::Cpu, MonitorRow::CpuGraph, MonitorRow::Memory, MonitorRow::CpuTemp, MonitorRow::Disk, MonitorRow::Battery];
    } else if monitor.style != M::Column {
        // Few enough that the column leaves room for a card under it.
        monitor.rows = vec![MonitorRow::Cpu, MonitorRow::Memory, MonitorRow::Disk];
    }
    monitor.wavy = d.corners == Corners::Round && dice.chance(0.6);
    monitor.dotted = !monitor.wavy && dice.chance(0.3);
    monitor.ring_width = dice.pick(&[4.0, 6.5, 9.0]);
}

/// Only small widgets take a round plate (their diagonal, reference px).
const LARGEST_SHAPED: f32 = 470.0;
const SHAPED_SCALE: f32 = 0.72;
/// The ink of [`Skin::Ink`].
const INK: &str = "#16131a";

impl Skin {
    /// Dresses a widget of `size`; `open`: no plate behind it. How large it
    /// is then drawn: a round plate reaches far past what it holds.
    fn dress(self, look: &mut Look, size: (f32, f32), open: bool, seed: u64) -> f32 {
        let mut dice = Dice::new(seed, "plate");
        let mut scale = 1.0;
        let skin = match self {
            Skin::Bare | Skin::Glow | Skin::Lifted => self,
            _ if open => Skin::Lifted,
            _ => self,
        };
        // A shape of its own suits what is about as tall as it is wide.
        let square = (0.6..=1.7).contains(&(size.0 / size.1)) && size.0.hypot(size.1) < LARGEST_SHAPED;
        let mut shaped = |look: &mut Look, shape: PlateShape| {
            if square || matches!(shape, PlateShape::Rect | PlateShape::Chamfer | PlateShape::Deckle | PlateShape::Skew) {
                look.plate_shape = shape;
                if !matches!(shape, PlateShape::Rect | PlateShape::Chamfer | PlateShape::Deckle | PlateShape::Skew) {
                    look.plate_padding = 40.0;
                    scale = SHAPED_SCALE;
                }
            }
        };
        let soft = |look: &mut Look, strength: f32| {
            (look.shadow, look.shadow_x, look.shadow_y, look.shadow_blur, look.shadow_opacity) = (ShadowKind::Soft, 0.0, 8.0, 22.0, strength);
        };
        match skin {
            Skin::Bare => {}
            Skin::Lifted => (look.effect, look.effect_strength) = (Effect::Shadow, 0.7),
            Skin::Glow => (look.effect, look.effect_strength) = (Effect::Glow, rounded(dice.within((0.6, 1.3)))),
            Skin::Glass | Skin::GlassShape(_) => {
                (look.plate, look.plate_opacity, look.plate_radius) = (Plate::Glass, rounded(dice.within((0.3, 0.6))), dice.within((24.0, 40.0)).round());
                if let Skin::GlassShape(shape) = skin {
                    shaped(look, shape);
                }
            }
            Skin::Solid | Skin::SolidShape(_) => {
                (look.plate, look.plate_opacity, look.plate_radius) = (Plate::Solid, rounded(dice.within((0.9, 1.0))), dice.within((4.0, 28.0)).round());
                soft(look, 0.3);
                if let Skin::SolidShape(shape) = skin {
                    shaped(look, shape);
                }
            }
            Skin::Ink => {
                (look.plate, look.plate_opacity, look.plate_radius) = (Plate::Solid, 1.0, dice.pick(&[0.0, 10.0, 20.0]));
                (look.outline_width, look.outline_tone) = (4.0, Tone::OnSurface);
                let off = dice.pick(&[7.0, 10.0]);
                (look.shadow, look.shadow_x, look.shadow_y, look.shadow_blur, look.shadow_opacity) = (ShadowKind::Hard, off, off, 1.0, 1.0);
                (look.shadow_tone, look.shadow_color) = (Tone::Custom, INK.into());
                if dice.chance(0.25) {
                    (look.plate_shape, look.plate_skew) = (PlateShape::Skew, -8.0);
                }
            }
            Skin::Wire => {
                (look.plate, look.plate_opacity, look.plate_radius) = (Plate::Glass, 0.2, 4.0);
                (look.outline_width, look.outline_tone) = (1.0, Tone::Accent);
            }
            Skin::Hud => {
                (look.plate, look.plate_opacity, look.plate_shape, look.plate_chamfer) = (Plate::Glass, 0.45, PlateShape::Chamfer, dice.pick(&[12.0, 20.0, 28.0]));
                (look.outline_width, look.outline_tone) = (1.5, Tone::Accent);
            }
            Skin::Window => {
                (look.plate, look.plate_opacity, look.plate_radius, look.chrome) = (Plate::Solid, 0.96, dice.pick(&[0.0, 6.0]), Chrome::Window);
                (look.outline_width, look.outline_tone) = (1.5, Tone::OnSurface);
                (look.shadow, look.shadow_x, look.shadow_y, look.shadow_blur, look.shadow_opacity) = (ShadowKind::Hard, 6.0, 6.0, 1.0, 0.45);
            }
            Skin::Tape | Skin::Polaroid => {
                (look.plate, look.plate_opacity, look.plate_radius) = (Plate::Solid, 1.0, 3.0);
                look.chrome = if skin == Skin::Tape { Chrome::Tape } else { Chrome::Polaroid };
                look.tape_angle = dice.within((20.0, 45.0)).round();
                soft(look, 0.35);
            }
            Skin::Torn => {
                (look.plate, look.plate_opacity, look.plate_shape) = (Plate::Solid, 1.0, PlateShape::Deckle);
                soft(look, 0.3);
            }
        }
        scale
    }

    /// The same on a plain plate, where no shapes are wanted.
    fn without_shapes(self, plain: bool) -> Self {
        match self {
            Skin::GlassShape(_) if plain => Skin::Glass,
            Skin::SolidShape(_) if plain => Skin::Solid,
            skin => skin,
        }
    }

    /// Paper is never pinned up quite straight.
    fn tilt(self, place: &mut Placement, dice: &mut Dice) {
        if matches!(self, Skin::Tape | Skin::Polaroid | Skin::Torn) {
            place.rotation = dice.pick(&[-4.0, -3.0, -2.0, 2.0, 3.0]);
        }
    }
}

// ── The other surfaces ──────────────────────────────────────────────────

impl Placed {
    fn bar_at_bottom(self) -> bool {
        self.position == BarPosition::Bottom
    }
}

/// How the direction inks the shell's own surfaces, if it does.
pub(super) fn ink(v: &Voice, seed: u64) -> Option<InkStyle> {
    let mut dice = Dice::new(seed, "ink");
    let art = v.art;
    if v.language != DesignLanguage::Mandara {
        return None;
    }
    match v.matter {
        Matter::Ink => Some(InkStyle { outline: dice.pick(&[2.0, 3.0]), shadow: dice.pick(&[4.0, 6.0]), texture: dice.pick(&[SurfaceTexture::Halftone, SurfaceTexture::Hatch]), bubbles: dice.chance(0.6) }),
        _ if matches!(art, Art::Bauhaus | Art::Windows | Art::CutPaper) => {
            Some(InkStyle { outline: dice.pick(&[1.0, 2.0]), shadow: dice.pick(&[0.0, 3.0]), texture: SurfaceTexture::None, bubbles: false })
        }
        _ if matches!(art, Art::Editorial | Art::Paper) => Some(InkStyle { outline: 0.0, shadow: 0.0, texture: dice.pick(&[SurfaceTexture::Hatch, SurfaceTexture::None]), bubbles: false }),
        _ => None,
    }
}

/// Single elements a Look may have whatever else it is made of; `None` leaves
/// one as the Look's component designs, or the defaults, have it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Elements {
    pub list: Option<ListDesign>,
    pub tile: Option<TileDesign>,
    pub badge: Option<BadgeShape>,
    pub press: Option<PressFeedback>,
    pub osd: OsdDesign,
    pub notifications: NotificationDesign,
    /// Weight and size of large titles and numbers.
    pub display: Option<(u16, f32)>,
}

/// How often a direction an element suits takes it.
const ELEMENT_CHANCE: f32 = 0.08;

impl Elements {
    /// Each from a draw of its own. What Material carries out is made of them; any other
    /// direction has one now and then, where it suits its shapes and matter.
    pub(super) fn draw(seed: u64, d: &Voice, w: &Wishes) -> Self {
        use BadgeShape as B;
        let (art, tonal) = (d.art, d.material());
        let filled = matches!(d.matter, Matter::Matt | Matter::Frost);
        let round = d.corners == Corners::Round;
        // `share`: how often Material has it.
        let has = |part: &str, share: f32, suits: bool| Dice::new(seed, part).chance(if tonal { share } else if suits { ELEMENT_CHANCE } else { 0.0 });
        let mut e = Self::default();
        if has("list", 1.0, filled && d.corners != Corners::Sharp) {
            e.list = Some(if Dice::new(seed, "list design").chance(0.7) { ListDesign::Grouped } else { ListDesign::Separated });
        }
        if has("tile", 0.0, round) {
            e.tile = Some(TileDesign::Morph);
        }
        if has("badge", 1.0, d.matter != Matter::Line) {
            e.badge = Some(Dice::new(seed, "badge shape").pick(match (tonal, d.corners) {
                (true, _) => &[B::Mixed, B::Mixed, B::Mixed, B::Cookie, B::Flower, B::Sunny][..],
                (_, Corners::Round) => &[B::Circle, B::Cookie, B::Flower, B::Sunny],
                (_, Corners::Soft) => &[B::Squircle, B::Circle, B::Arch],
                (_, Corners::Sharp) => &[B::Arch, B::Circle],
            }));
        }
        if has("press", 0.0, round) {
            e.press = Some(PressFeedback::Ripple);
        }
        if has("osd", 1.0, filled) {
            e.osd = OsdDesign::Filled;
        }
        if has("strip", 0.85, filled || d.matter == Matter::Ink) {
            e.notifications = NotificationDesign::Strip;
        }
        if has("display", 0.8, matches!(art, Art::Swiss | Art::Bauhaus | Art::Monolith | Art::CutPaper)) {
            let mut dice = Dice::new(seed, "display type");
            e.display = Some((dice.pick(&[600, 700, 800]), dice.pick(&[1.1, 1.2, 1.3])));
        }
        // Component designs you set yourself are the ones it has.
        if w.own.components.is_some() {
            (e.list, e.tile, e.badge, e.press) = (None, None, None, None);
        }
        e
    }

    /// Dresses `c` in them (`c.looks.keep_components`: your own component
    /// designs stay).
    pub(super) fn dress(self, c: &mut ShellConfig) {
        if !c.looks.keep_components {
            let style = &mut c.style;
            style.list_design = self.list.unwrap_or(style.list_design);
            style.tile_design = self.tile.unwrap_or(style.tile_design);
            style.badge_shape = self.badge.unwrap_or(style.badge_shape);
            style.press_feedback = self.press.unwrap_or(style.press_feedback);
        }
        (c.osd.design, c.notifications.design) = (self.osd, self.notifications);
        if let Some((weight, scale)) = self.display {
            (c.typography.display_weight, c.typography.display_scale) = (weight, scale);
        }
    }
}

/// Everything else a whole desktop is made of, over the Look's own settings:
/// the bar's details, the dock, panels, sidebar, lock screen and menus.
pub(super) fn finish(c: &mut ShellConfig, def: &LookDef, d: &Voice, seed: u64) {
    let art = d.art;
    let mut dice = Dice::new(seed, "surfaces");
    let round = def.radius_scale;
    let matter = d.matter;
    let see_through = matches!(matter, Matter::Glass | Matter::Frost);
    let grain = Grain { tint: dice.pick(&[GrainTint::Neutral, GrainTint::Surface]), ..Grain::with_style(d.grain) };
    (c.grain.cards, c.grain.bars, c.grain.launcher, c.grain.panels) = (grain, grain, grain, grain);

    // A plain bar's details; a bar style brings its own.
    if let LookBar::Plain { layout, position, capsules, .. } = def.bar {
        let bar = c.bar_mut();
        bar.separator = dice.pick(match matter {
            Matter::Line => &[BarSeparator::Line, BarSeparator::Dot, BarSeparator::None][..],
            _ => &[BarSeparator::None, BarSeparator::None, BarSeparator::Dot],
        });
        bar.item_shape = dice.pick(match d.corners {
            Corners::Sharp => &[BarItemShape::Tile, BarItemShape::Connected][..],
            Corners::Soft => &[BarItemShape::Squircle, BarItemShape::Capsule],
            Corners::Round => &[BarItemShape::Capsule, BarItemShape::Squircle, BarItemShape::Connected],
        });
        bar.icon_shape = dice.pick(match d.corners {
            Corners::Round => &[BarIconShape::Match, BarIconShape::Circle, BarIconShape::Cookie, BarIconShape::Clover, BarIconShape::Flower][..],
            Corners::Soft => &[BarIconShape::Match, BarIconShape::Squircle, BarIconShape::Circle],
            Corners::Sharp => &[BarIconShape::Match],
        });
        bar.icon_fill = dice.pick(&[BarIconFill::Match, BarIconFill::Match, BarIconFill::Accent, BarIconFill::Tertiary]);
        bar.capsule_fill = dice.pick(&[BarCapsuleFill::Soft, BarCapsuleFill::Container, BarCapsuleFill::Accent]);
        bar.item_capsules = !position.is_vertical() && !capsules && matches!(layout, BarLayout::MinimalEdge) && dice.chance(0.4);
        bar.capsule_outline = matches!(matter, Matter::Line | Matter::Ink) && dice.chance(0.7);
        (bar.rim_width, bar.rim_intensity) = match matter {
            Matter::Glass => (1.0, rounded(dice.within((0.6, 1.0)))),
            Matter::Frost => (1.0, rounded(dice.within((0.3, 0.6)))),
            Matter::Line | Matter::Ink => (1.0, 0.2),
            Matter::Matt => (0.0, 0.0),
        };
        bar.shadow = !matches!(matter, Matter::Line | Matter::Ink) && layout != BarLayout::Hairline;
        bar.tint = if d.chroma.1 > 0.12 && dice.chance(0.4) { rounded(dice.within((0.04, 0.14))) } else { 0.0 };
        bar.floating_frame = layout == BarLayout::FloatingPills && dice.chance(0.2);
        if d.material() {
            // Connected groups, more often than not.
            crate::language::material_form(bar);
            bar.item_shape = dice.pick(&[BarItemShape::Connected, BarItemShape::Connected, BarItemShape::Capsule, BarItemShape::Squircle]);
            bar.separator = BarSeparator::None;
            (bar.rim_width, bar.rim_intensity, bar.capsule_outline) = (0.0, 0.0, false);
        }
        // Two rows of items in a pill, or as the width asks.
        if layout == BarLayout::FloatingPills && !bar.floating_frame {
            bar.pill_rows = dice.pick(&[BarPillRows::Single, BarPillRows::Single, BarPillRows::Auto, BarPillRows::Double]);
        }
    }

    let dock = &mut c.dock;
    dock.material = if matter == Matter::Glass { DockMaterial::Liquid } else { DockMaterial::Classic };
    (dock.gloss, dock.refraction) = (rounded(dice.within((0.3, 0.9))), rounded(dice.within((0.3, 0.9))));
    dock.opacity = match matter {
        Matter::Glass => rounded(dice.within((0.25, 0.55))),
        Matter::Frost => rounded(dice.within((0.65, 0.85))),
        Matter::Matt | Matter::Line | Matter::Ink => rounded(dice.within((0.92, 1.0))),
    };
    dock.tint = rounded(dice.within((0.0, 0.16)));
    dock.radius = (dice.within((14.0, 22.0)) * round).round().clamp(0.0, 36.0);
    dock.margin = dice.pick(&[6.0, 8.0, 12.0]);
    dock.spacing = dice.pick(&[4.0, 6.0, 8.0]);
    dock.padding = dice.pick(&[6.0, 8.0, 10.0]);
    dock.rim = see_through;
    (dock.border_width, dock.border_color, dock.border_opacity) = match matter {
        Matter::Ink => (3.0, crate::dock::DockBorderColor::Neutral, 1.0),
        Matter::Line => (1.0, dice.pick(&[crate::dock::DockBorderColor::Accent, crate::dock::DockBorderColor::Neutral]), 0.6),
        _ => (0.0, crate::dock::DockBorderColor::Accent, dock.border_opacity),
    };
    dock.shadow = !matches!(matter, Matter::Line | Matter::Ink);
    dock.grain = Grain { style: d.grain, ..Grain::dock_default() };
    dock.indicator = dice.pick(match matter {
        Matter::Glass => &[DockIndicator::Glow, DockIndicator::Dot][..],
        Matter::Line | Matter::Ink => &[DockIndicator::Bar, DockIndicator::Dot],
        _ => &[DockIndicator::Dots, DockIndicator::Bar, DockIndicator::Dot],
    });
    dock.separator_style = dice.pick(&[SeparatorStyle::Line, SeparatorStyle::Space]);
    dock.tooltip_style = if see_through { TooltipStyle::Material } else { TooltipStyle::Pill };
    dock.hover_lift = dice.pick(&[0.0, 4.0, 8.0]);
    use crate::motion::Preset as M;
    let lively = matches!(def.motion, Some(M::Bouncy | M::Raindrop | M::Mercury));
    let gentle = matches!(def.motion, Some(M::Smooth | M::Subtle | M::Tide | M::Felucca));
    dock.spring_feel = if gentle { DockSpringFeel::Fluid } else if lively { DockSpringFeel::Crisp } else { DockSpringFeel::Taut };
    dock.motion = crate::dock::DockMotion {
        launch: if lively { LaunchFeedback::Bounce } else { dice.pick(&[LaunchFeedback::Pulse, LaunchFeedback::Ripple]) },
        attention: if lively { dice.pick(&[AttentionFeedback::Wiggle, AttentionFeedback::Bounce]) } else { AttentionFeedback::Pulse },
        indicator: if gentle { IndicatorMotion::Fade } else { IndicatorMotion::Spring },
        minimize: if lively { MinimizeFeedback::Dip } else { MinimizeFeedback::Pulse },
        items: if gentle { ItemMotion::Fade } else { ItemMotion::Spring },
        reveal: dice.pick(&[DockReveal::Slide, DockReveal::Fade, DockReveal::Scale]),
        hover: if lively { HoverMotion::Lift } else { dice.pick(&[HoverMotion::Highlight, HoverMotion::Lift]) },
    };

    // What everything is made of, down to the controls nobody picked.
    match d.language {
        DesignLanguage::Mandara => {}
        DesignLanguage::LiquidGlass => (c.style.language, c.style.glass) = (d.language, d.glass),
        // (Component designs of your own say what controls are like.)
        DesignLanguage::Material if c.looks.keep_components && !d.asked => {}
        DesignLanguage::Material => c.style.language = d.language,
    }

    let panels = &mut c.panels;
    panels.opacity = match matter {
        Matter::Glass => rounded(dice.within((0.68, 0.8))),
        Matter::Frost => rounded(dice.within((0.82, 0.92))),
        _ => 1.0,
    };
    (panels.surface_blur, panels.blur_intensity) = if see_through { (SurfaceBlur::Frost, dice.within((12.0, 26.0)).round()) } else { (SurfaceBlur::Solid, panels.blur_intensity) };
    (panels.menu_translucent, panels.menu_opacity) = (see_through, if see_through { panels.opacity } else { 1.0 });
    panels.shadow_strength = match matter {
        Matter::Line | Matter::Ink => 0.0,
        Matter::Matt => rounded(dice.within((0.5, 0.9))),
        _ => rounded(dice.within((0.7, 1.1))),
    };
    panels.anchor = dice.pick(&[PanelAnchor::Pill, PanelAnchor::Pill, PanelAnchor::Center, PanelAnchor::Edge]);
    panels.animation = dice.pick(&[PanelAnimation::Morph, PanelAnimation::Morph, PanelAnimation::Slide]);
    panels.gap = dice.pick(&[4.0, 8.0, 12.0]);
    panels.menu_rail = dice.pick(&[MenuRail::Compact, MenuRail::Full]);
    panels.menu_rail_height = dice.pick(&[MenuRailHeight::Hug, MenuRailHeight::Stretch]);
    panels.menu_patterns = matches!(art, Art::Mashrabiya | Art::Deco | Art::Porcelain | Art::Desert) || dice.chance(0.25);
    panels.menu_tile_surface = match matter {
        Matter::Glass => MenuTileSurface::Glass,
        Matter::Frost => dice.pick(&[MenuTileSurface::Raised, MenuTileSurface::Glass]),
        _ => MenuTileSurface::Flat,
    };

    let side = &mut c.sidebar.look;
    side.attach = dice.pick(&[SidebarAttach::Flush, SidebarAttach::Floating]);
    side.header = dice.pick(&[SidebarHeader::Regular, SidebarHeader::Compact]);
    side.tab_position = dice.pick(&[TabPosition::Top, TabPosition::Top, TabPosition::Bottom]);
    side.radius = (22.0 * round).round().clamp(0.0, 40.0);
    side.card_radius = (14.0 * round).round().clamp(0.0, 28.0);
    side.opacity = panels.opacity;

    c.switcher.style = dice.pick(&[SwitcherStyle::Carousel, SwitcherStyle::Compact]);
    c.notifications.opacity = panels.opacity.max(0.8);
    c.notifications.joined = dice.chance(0.4);
    c.notifications.compact = dice.chance(0.3);
    c.notifications.progress_bar = dice.chance(0.5);
    c.osd.opacity = panels.opacity;
    c.screen_corners.enabled = d.corners == Corners::Round && dice.chance(0.5);
    c.screen_corners.radius = (18.0 * round).round().clamp(8.0, 32.0);
    c.session_menu.style = dice.pick(&[crate::power::SessionMenuStyle::Dock, crate::power::SessionMenuStyle::Grid, crate::power::SessionMenuStyle::Cards]);
    c.session_menu.cards_layout = dice.pick(&crate::power::SessionCardsLayout::ALL);

    let lock = &mut c.lock;
    lock.clock_style = dice.pick(&[LockClockStyle::Classic, LockClockStyle::Stacked, LockClockStyle::Compact]);
    lock.clock_color = dice.pick(&[LockClockColor::Surface, LockClockColor::Accent, LockClockColor::Gradient, LockClockColor::Dim]);
    lock.clock_scale = rounded(dice.within((0.85, 1.3)));
    lock.field_style = match matter {
        Matter::Glass | Matter::Frost => LockFieldStyle::Glass,
        Matter::Line => dice.pick(&[LockFieldStyle::Underline, LockFieldStyle::Outlined]),
        Matter::Ink => LockFieldStyle::Outlined,
        Matter::Matt => LockFieldStyle::Solid,
    };
    lock.avatar_shape = match d.corners {
        Corners::Sharp => LockAvatarShape::RoundedSquare,
        Corners::Soft => dice.pick(&[LockAvatarShape::Squircle, LockAvatarShape::Circle]),
        Corners::Round => dice.pick(&[LockAvatarShape::Circle, LockAvatarShape::Scalloped]),
    };

    use crate::desktop::WallpaperTransition as W;
    c.wallpaper.transition = dice.pick(match d.corners {
        Corners::Round => &[W::Ripple, W::Tide, W::Grow, W::Fade][..],
        Corners::Soft => &[W::Fade, W::Dissolve, W::Tide, W::Wipe],
        Corners::Sharp => &[W::Wipe, W::Glitch, W::Shatter, W::Sketch, W::Tear],
    });
    use crate::PickerStyle as K;
    c.wallpaper.picker_style = dice.pick(&[K::Slices, K::Carousel, K::Rays, K::Arc]);
    c.appearance.bar_icons = if d.chroma.1 > 0.14 && dice.chance(0.4) { crate::IconStyle::Color } else { crate::IconStyle::Monochrome };
    c.appearance.app_icon_shape = dice.pick(&[crate::AppIconShape::Squircle, crate::AppIconShape::Circle, crate::AppIconShape::Original]);
    use crate::desktop_menu::{MenuAnimation, MenuLabels, MenuStyle};
    c.desktop.menu.style = dice.pick(&[MenuStyle::Ring, MenuStyle::Classic]);
    c.desktop.menu.labels = dice.pick(&[MenuLabels::Hub, MenuLabels::Around, MenuLabels::Always]);
    c.desktop.menu.animation = MenuAnimation::Follow;
}
