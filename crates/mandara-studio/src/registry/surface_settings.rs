//! Registry entries for the bar's layout and appearance extras, the side
//! panels' look (`[sidebar.look]`, shared by the power dock) and the
//! drop-down panels (`[panels]`). Slider bounds come from
//! `mandara_config::surfaces::ranges`, the same spans the shell clamps to.

use mandara_config::desktop::{AutoHideMode, CornerAction};
use mandara_config::surfaces::{BarRightClick, defaults, ranges};
use mandara_config::{BarLayout, ShellConfig};
use mandara_i18n::tk;

use super::{Control, Section, Setting, s, span};

/// Group names.
pub const APPEARANCE: &str = tk("Appearance");
/// The bar's edge: its corners, rim and shadow.
pub const BAR_EDGE: &str = tk("Border & shadow");
pub const BAR_TEXT: &str = tk("Text & icons");
pub const PANELS: &str = tk("Drop-down panels");
/// How drop-down panels open (animation and spring).
pub const PANEL_MOTION: &str = tk("Panel animation");
const LAYOUT: &str = tk("Layout");
const MOTION: &str = tk("Motion");
/// Group of the bar's capsule options.
pub const CAPSULES: &str = tk("Capsules");

const CAPSULE_FILLS: &[(&str, &str)] = &[
    ("soft", tk("Soft wash")),
    ("container", tk("Raised card")),
    ("accent", tk("Accent tint")),
];
const ITEM_SHAPES: &[(&str, &str)] = &[
    ("capsule", tk("Capsule")),
    ("tile", tk("Rounded tile")),
    ("squircle", tk("Squircle")),
    ("connected", tk("Connected group")),
];
const ICON_SHAPES: &[(&str, &str)] = &[
    ("match", tk("Same as items")),
    ("circle", tk("Circle")),
    ("cookie", tk("Cookie")),
    ("clover", tk("Clover")),
    ("flower", tk("Flower")),
    ("burst", tk("Burst")),
    ("squircle", tk("Squircle")),
];
/// The side bars' icon shapes: the bar's, or their own.
pub const SIDE_ICON_SHAPES: &[(&str, &str)] = &[
    ("match", tk("Same as the bar")),
    ("circle", tk("Circle")),
    ("cookie", tk("Cookie")),
    ("clover", tk("Clover")),
    ("flower", tk("Flower")),
    ("burst", tk("Burst")),
    ("squircle", tk("Squircle")),
];
const ICON_FILLS: &[(&str, &str)] = &[
    ("match", tk("Capsule colour")),
    ("accent", tk("Accent")),
    ("tertiary", tk("Tertiary")),
];
/// `bar.font_weight`: 0 follows Typography's weight.
const BAR_WEIGHTS: &[(&str, &str)] = &[
    ("0", tk("Interface weight")),
    ("300", tk("Light")),
    ("400", tk("Regular")),
    ("500", tk("Medium")),
    ("600", tk("Semibold")),
    ("700", tk("Bold")),
];

const PILL_ROWS: &[(&str, &str)] = &[
    ("single", tk("One row")),
    ("double", tk("Two rows")),
    ("auto", tk("Automatic")),
];
const CENTER_ALIGN: &[(&str, &str)] = &[
    ("screen", tk("Screen center")),
    ("between", tk("Between the sides")),
    ("start", tk("After the start group")),
    ("end", tk("Before the end group")),
];
const SEPARATORS: &[(&str, &str)] = &[
    ("none", tk("None")),
    ("dot", tk("Dot")),
    ("line", tk("Line")),
];
const ATTACH: &[(&str, &str)] = &[
    ("flush", tk("Flush with the edge")),
    ("floating", tk("Floating")),
];
const HEADERS: &[(&str, &str)] = &[("regular", tk("Regular")), ("compact", tk("Compact"))];
const TAB_POSITIONS: &[(&str, &str)] = &[("top", tk("Top")), ("bottom", tk("Bottom"))];
const ANCHORS: &[(&str, &str)] = &[
    ("pill", tk("Under its button")),
    ("center", tk("Screen center")),
    ("edge", tk("Screen edge")),
];
const ANIMATIONS: &[(&str, &str)] = &[
    ("morph", tk("Morph from the bar")),
    ("slide", tk("Fade & slide")),
    ("none", tk("None")),
];

/// Notes shown in place of a control that does nothing in the current setup.
const EDGE_FRAME_ONLY: &str = tk("Edge frame only");
const FLOATING_ONLY: &str = tk("Floating styles and the floating frame");
const ISLAND_TOGETHER: &str = tk("The island keeps its groups together");
const HANGS_FROM_BAR: &str = tk("Edge-frame panels hang from the bar");
const FLOATING_SIDE_ONLY: &str = tk("Floating side panels only");
const FLARED_FLUSH: &str = tk("Flush side panels join the edge frame with flares");
const CUSTOM_SPRING_OFF: &str = tk("Turn on Custom spring first");
const SIDE_BAR_FRAME: &str = tk("A bar on a side edge is always an edge frame");
const COMPACT_ONLY: &str = tk("Hairline and micro pill only");
const HAIRLINE_ONLY: &str = tk("Hairline style only");
const NOTCH_ONLY: &str = tk("Notch style only");
const ATTACHED_ONLY: &str = tk("Edge frame, hairline and notch only");
const SIDE_BAR_WIDTH_INSTEAD: &str = tk("A bar on a side edge uses Width on a side edge");
const COMPACT_HEIGHT_INSTEAD: &str = tk("This style uses Compact height");
const SIDE_BAR_ONLY: &str = tk("Left or right bar only");
const FRAME_FIRST: &str = tk("Turn on Screen frame first");
const FRAMED_STYLES: &str = tk("A bar on a side edge, edge frame and hairline only");
const ITEM_CAPSULES_FIRST: &str = tk("Turn on Item capsules first");
const COMPACT_INSET: &str = tk("The hairline and the micro pill keep a fine inset");
const SIDE_BAR_STAYS: &str = tk("A bar on a side edge always stays on screen");
/// `bar.right_click_gaps` on a full-width bar (or a side bar).
pub const NO_GAPS: &str =
    tk("Only split bars have gaps: glass pills, island, micro pill and notch");
/// `bar.right_click_gaps` while empty bar space opens the desktop's menu.
pub const GAPS_DESKTOP_MENU: &str = tk("Right-clicking empty bar space opens the desktop's menu");
/// `bar.right_click_gaps` while empty bar space opens the shortcuts menu.
pub const GAPS_SHORTCUTS_MENU: &str = tk("Right-clicking empty bar space opens the shortcuts menu");
/// `bar.right_click_gaps` while a right-click on the bar is switched off.
pub const GAPS_NOTHING: &str = tk("Right-clicking empty bar space does nothing");
const FRAME_FIRST_OFF: &str = tk("The screen frame already joins the bar to the edges");
const CLICKS_PASS_THROUGH: &str = tk("Empty bar space clicks through to windows");
const COMMAND_FIRST: &str = tk("Pick Command as the action first");
const CAPSULES_FIRST: &str = tk("Turn on group or item capsules first");
const FLOATS_OVER_WINDOWS: &str = tk("The bar floats over windows while it auto-hides");

pub fn entries() -> Vec<Setting> {
    use Control::*;
    use Section::*;
    vec![
        // Bar → Layout
        s(
            Bars,
            LAYOUT,
            "/bar/compact_height",
            tk("Compact height"),
            tk("Thickness of the hairline and the micro pill"),
            span(ranges::BAR_COMPACT_HEIGHT, " px"),
        ),
        s(
            Bars,
            LAYOUT,
            "/bar/notch_width",
            tk("Notch width"),
            tk("How much of the screen edge the notch spans"),
            span(ranges::BAR_NOTCH_WIDTH, ""),
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/capsules",
            tk("Group capsules"),
            tk("Each group of bar items sits on a soft capsule of its own"),
            Toggle,
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/item_capsules",
            tk("Item capsules"),
            tk("Every bar item sits on a capsule of its own, in any bar style"),
            Toggle,
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/capsule_fill",
            tk("Capsule colour"),
            tk("A faint wash, the raised tone of cards, or a tint of the accent"),
            Choice(CAPSULE_FILLS),
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/capsule_strength",
            tk("Capsule strength"),
            tk("How strongly the capsules stand out from the bar"),
            span(ranges::INTENSITY, "×"),
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/capsule_outline",
            tk("Capsule outline"),
            tk("A hairline edge around each capsule"),
            Toggle,
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/item_shape",
            tk("Item shape"),
            tk(
                "Capsules, tiles with Material corners, squircles, or connected groups whose items touch with small inner corners",
            ),
            Choice(ITEM_SHAPES),
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/icon_shape",
            tk("Icon shape"),
            tk(
                "Icon-sized items as round buttons: a circle, a Material 3 Expressive shape or a squircle (they become square), or the item shape",
            ),
            Choice(ICON_SHAPES),
        ),
        s(
            Bars,
            CAPSULES,
            "/bar/icon_fill",
            tk("Icon colour"),
            tk("Icon-sized items in the capsule colour, or a solid accent or tertiary tone"),
            Choice(ICON_FILLS),
        ),
        s(
            Bars,
            APPEARANCE,
            "/bar/accent_line",
            tk("Accent line"),
            tk("A 1 px accent line along the hairline's inner edge"),
            Toggle,
        ),
        s(
            Bars,
            LAYOUT,
            "/bar/vertical_width",
            tk("Width on a side edge"),
            tk("Width of a left or right bar"),
            span(ranges::BAR_VERTICAL_WIDTH, " px"),
        ),
        s(
            Bars,
            tk("Screen frame"),
            "/bar/screen_frame",
            tk("Screen frame"),
            tk(
                "A thin border round the whole display, joined to a bar on a side edge or a flush edge frame or hairline; it reserves no space of its own",
            ),
            Toggle,
        ),
        s(
            Bars,
            tk("Screen frame"),
            "/bar/frame_thickness",
            tk("Frame thickness"),
            tk("Width of the screen frame's border"),
            span(ranges::SCREEN_FRAME, " px"),
        ),
        s(
            Bars,
            tk("Screen frame"),
            "/bar/floating_frame",
            tk("Float the edge frame"),
            tk(
                "Inset the edge frame by the edge gap and side inset, with rounded ends; panels still pour out of it",
            ),
            Toggle,
        ),
        s(
            Bars,
            LAYOUT,
            "/bar/center_align",
            tk("Center group"),
            tk("Where the middle group sits"),
            Choice(CENTER_ALIGN),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/pill_rows",
            tk("Pill rows"),
            tk("How many rows the items of a glass pill take. Automatic adds the second one where they don't fit"),
            Choice(PILL_ROWS),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/chip_padding",
            tk("Item padding"),
            tk("Space inside each bar item, around its content"),
            span(ranges::BAR_CHIP_PADDING, " px"),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/item_inset",
            tk("Item inset"),
            tk(
                "Space between the items and the bar's long edges; larger turns items into tiles on the bar",
            ),
            span(ranges::BAR_ITEM_INSET, " px"),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/chip_spacing",
            tk("Item spacing"),
            tk("Gap between neighbouring bar items"),
            span(ranges::BAR_CHIP_SPACING, " px"),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/separator",
            tk("Separators"),
            tk("A mark between neighbouring bar items"),
            Choice(SEPARATORS),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/window_gap",
            tk("Gap to windows"),
            tk("Extra space between the bar and your windows (the bar keeps it free)"),
            span(ranges::BAR_WINDOW_GAP, " px"),
        ),
        // Bar → Appearance
        s(
            Bars,
            APPEARANCE,
            "/bar/tint",
            tk("Accent tint"),
            tk("Mixes the theme accent into the bar's background"),
            span(ranges::BAR_TINT, ""),
        ),
        s(
            Bars,
            BAR_EDGE,
            "/bar/rim_width",
            tk("Rim width"),
            tk("Thickness of the glass edge highlight"),
            span(ranges::BAR_RIM_WIDTH, " px"),
        ),
        s(
            Bars,
            BAR_EDGE,
            "/bar/rim_intensity",
            tk("Rim intensity"),
            tk("Strength of the glass edge highlight and shade"),
            span(ranges::INTENSITY, "×"),
        ),
        s(
            Bars,
            BAR_EDGE,
            "/bar/shadow",
            tk("Shadow"),
            tk("A soft shadow under the bar"),
            Toggle,
        ),
        s(
            Bars,
            BAR_EDGE,
            "/bar/shadow_strength",
            tk("Shadow strength"),
            tk("How dark the bar's shadow is"),
            span(ranges::INTENSITY, "×"),
        ),
        s(
            Bars,
            BAR_TEXT,
            "/bar/text_scale",
            tk("Text size"),
            tk("Bar text relative to the interface text size"),
            span(ranges::BAR_TEXT_SCALE, "×"),
        ),
        s(
            Bars,
            BAR_TEXT,
            "/bar/icon_scale",
            tk("Icon size"),
            tk("Bar icons relative to their designed size"),
            span(ranges::BAR_ICON_SCALE, "×"),
        ),
        s(
            Bars,
            BAR_TEXT,
            "/bar/font_weight",
            tk("Text weight"),
            tk("Weight of bar text; items keep their own emphasis"),
            Choice(BAR_WEIGHTS),
        ),
        s(
            Bars,
            APPEARANCE,
            "/bar/hover_highlight",
            tk("Hover highlight"),
            tk("Bar items light up softly under the pointer"),
            Toggle,
        ),
        // Bar → Drop-down panels
        s(
            Bars,
            PANELS,
            "/panels/width_scale",
            tk("Width"),
            tk("Panels wider or narrower than their natural width"),
            span(ranges::PANEL_WIDTH_SCALE, "×"),
        ),
        s(
            Bars,
            PANELS,
            "/panels/max_height",
            tk("Maximum height"),
            tk("Tallest panel, as a share of the screen height the bar leaves free"),
            span(ranges::PANEL_MAX_HEIGHT, "×"),
        ),
        s(
            Bars,
            PANELS,
            "/panels/padding",
            tk("Inner padding"),
            tk(
                "Space between a panel's edge and its content (unset: none for the edge frame, a little for floating styles)",
            ),
            OptionalSlider {
                min: f64::from(ranges::PANEL_PADDING.min),
                max: f64::from(ranges::PANEL_PADDING.max),
                step: f64::from(ranges::PANEL_PADDING.step),
                unit: " px",
                default: f64::from(defaults::PANEL_PADDING_PX),
            },
        ),
        s(
            Bars,
            PANELS,
            "/panels/gap",
            tk("Gap to the bar"),
            tk("Space between a floating bar and its panels"),
            span(ranges::PANEL_GAP, " px"),
        ),
        s(
            Bars,
            PANELS,
            "/panels/anchor",
            tk("Horizontal position"),
            tk(
                "Center panels under their button, on the screen, or push them to the screen edge on their side",
            ),
            Choice(ANCHORS),
        ),
        s(
            Bars,
            PANELS,
            "/panels/opacity",
            tk("Background opacity"),
            tk("Lower it to let the desktop show through panels"),
            span(ranges::OPACITY, ""),
        ),
        s(
            Bars,
            PANELS,
            "/panels/shadow_strength",
            tk("Shadow strength"),
            tk("Shadow under floating panels and floating side panels"),
            span(ranges::INTENSITY, "×"),
        ),
        s(
            Bars,
            PANELS,
            "/panels/remember_floating",
            tk("Remember floating panels"),
            tk("Panels you popped out of the bar come back where they were after a restart"),
            Toggle,
        ),
        s(
            Bars,
            PANEL_MOTION,
            "/panels/animation",
            tk("Open animation"),
            tk("How panels appear"),
            Choice(ANIMATIONS),
        ),
        s(
            Bars,
            PANEL_MOTION,
            "/panels/spring/custom",
            tk("Custom spring"),
            tk("Use your own stiffness and damping instead of the global motion settings"),
            Toggle,
        ),
        s(
            Bars,
            PANEL_MOTION,
            "/panels/spring/stiffness",
            tk("Stiffness"),
            tk("Higher is snappier"),
            span(ranges::SPRING_STIFFNESS, ""),
        ),
        s(
            Bars,
            PANEL_MOTION,
            "/panels/spring/damping",
            tk("Damping"),
            tk("Higher settles with less bounce"),
            span(ranges::SPRING_DAMPING, ""),
        ),
        // Sidebars → Layout
        s(
            Bars,
            LAYOUT,
            "/sidebar/look/attach",
            tk("Attachment"),
            tk(
                "Flush with the screen edge, or floating clear of the edges and the bar (sidebar and power dock)",
            ),
            Choice(ATTACH),
        ),
        s(
            Bars,
            LAYOUT,
            "/sidebar/look/margin",
            tk("Margin"),
            tk("Gap between a floating side panel and the screen edges and bar"),
            span(ranges::SIDE_PANEL_MARGIN, " px"),
        ),
        s(
            Bars,
            LAYOUT,
            "/sidebar/look/tab_position",
            tk("Header position"),
            tk("Tabs and buttons above the cards, or pinned at the bottom"),
            Choice(TAB_POSITIONS),
        ),
        s(
            Bars,
            LAYOUT,
            "/sidebar/look/header",
            tk("Header size"),
            tk("Size of the tabs and buttons"),
            Choice(HEADERS),
        ),
        // Sidebars → Appearance
        s(
            Bars,
            APPEARANCE,
            "/sidebar/look/radius",
            tk("Corner radius"),
            tk("Outer corners of the sidebar and the power dock"),
            span(ranges::SIDE_PANEL_RADIUS, " px"),
        ),
        s(
            Bars,
            APPEARANCE,
            "/sidebar/look/opacity",
            tk("Background opacity"),
            tk("Lower it to let the desktop show through (floating or rounded side panels)"),
            span(ranges::OPACITY, ""),
        ),
        s(
            Bars,
            APPEARANCE,
            "/sidebar/look/card_radius",
            tk("Card radius"),
            tk("Corner radius of cards in the sidebar and panels"),
            span(ranges::CARD_RADIUS, " px"),
        ),
        s(
            Bars,
            APPEARANCE,
            "/sidebar/look/card_padding",
            tk("Card padding"),
            tk("Space inside cards"),
            span(ranges::CARD_PADDING, " px"),
        ),
        s(
            Bars,
            APPEARANCE,
            "/sidebar/look/card_spacing",
            tk("Card spacing"),
            tk("Gap between sidebar cards"),
            span(ranges::CARD_SPACING, " px"),
        ),
        // Sidebars → Motion
        s(
            Bars,
            MOTION,
            "/sidebar/look/spring/custom",
            tk("Custom spring"),
            tk("Use your own stiffness and damping instead of the global motion settings"),
            Toggle,
        ),
        s(
            Bars,
            MOTION,
            "/sidebar/look/spring/stiffness",
            tk("Stiffness"),
            tk("Higher is snappier"),
            span(ranges::SPRING_STIFFNESS, ""),
        ),
        s(
            Bars,
            MOTION,
            "/sidebar/look/spring/damping",
            tk("Damping"),
            tk("Higher settles with less bounce"),
            span(ranges::SPRING_DAMPING, ""),
        ),
    ]
}

/// Why the setting at `path` has no effect under `cfg` (shown in place of
/// its control), so every visible control visibly does something.
pub fn locked(path: &str, cfg: &ShellConfig) -> Option<&'static str> {
    let attached = cfg.bar_layout().is_attached();
    let vertical = cfg.bar().position.is_vertical();
    let compact = !vertical && cfg.bar().layout.is_compact();
    let notch = !vertical && cfg.bar().layout == BarLayout::Notch;
    let flush_frame = attached && !cfg.bar().floating_frame;
    let side_floating = cfg.sidebar.look.floats_with(cfg.bar());
    // Beside a floating bar the side panels always float (no frame to join).
    let bar_floats = !vertical
        && (!cfg.bar().layout.is_attached()
            || (cfg.bar().layout.is_full_width() && cfg.bar().floating_frame));
    // Group capsules only draw on attached styles; item capsules on all.
    let capsules = cfg.bar().item_capsules
        || !cfg.bar().item_capsule.is_empty()
        || (cfg.bar().capsules && attached);
    let floats_over = !vertical
        && matches!(
            cfg.bar().auto_hide.mode,
            AutoHideMode::Always | AutoHideMode::Overlap
        );
    match path {
        "/bar/capsule_fill" | "/bar/capsule_strength" | "/bar/capsule_outline" if !capsules => {
            Some(CAPSULES_FIRST)
        }
        "/bar/window_gap" if floats_over => Some(FLOATS_OVER_WINDOWS),
        "/bar/right_click"
        | "/bar/right_click_gaps"
        | "/bar/middle_click/action"
        | "/bar/middle_click/command"
        | "/bar/scroll"
            if cfg.bar().click_through =>
        {
            Some(CLICKS_PASS_THROUGH)
        }
        "/bar/right_click_gaps" if cfg.bar_layout().is_full_width() => Some(NO_GAPS),
        "/bar/right_click_gaps" if cfg.bar().right_click == BarRightClick::DesktopMenu => {
            Some(GAPS_DESKTOP_MENU)
        }
        "/bar/right_click_gaps" if cfg.bar().right_click == BarRightClick::Menu => {
            Some(GAPS_SHORTCUTS_MENU)
        }
        "/bar/right_click_gaps" if cfg.bar().right_click == BarRightClick::None => Some(GAPS_NOTHING),
        "/bar/middle_click/command" if cfg.bar().middle_click.action != CornerAction::Command => {
            Some(COMMAND_FIRST)
        }
        "/bar/layout" if vertical => Some(SIDE_BAR_FRAME),
        "/bar/compact_height" if !compact => Some(COMPACT_ONLY),
        "/bar/accent_line" if vertical || cfg.bar().layout != BarLayout::Hairline => {
            Some(HAIRLINE_ONLY)
        }
        "/bar/height" if vertical => Some(SIDE_BAR_WIDTH_INSTEAD),
        "/bar/height" if compact => Some(COMPACT_HEIGHT_INSTEAD),
        "/bar/vertical_width" if !vertical => Some(SIDE_BAR_ONLY),
        "/bar/screen_frame" | "/bar/frame_thickness"
            if !vertical && !cfg.bar_layout().is_full_width() =>
        {
            Some(FRAMED_STYLES)
        }
        "/bar/frame_thickness" if !cfg.bar().screen_frame => Some(FRAME_FIRST),
        "/bar/auto_hide/mode" if vertical => Some(SIDE_BAR_STAYS),
        "/bar/floating_frame" if cfg.bar().screen_frame => Some(FRAME_FIRST_OFF),
        "/bar/item_shape" | "/bar/icon_shape" | "/bar/icon_fill"
            if !cfg.bar().item_capsules && cfg.bar().item_capsule.is_empty() =>
        {
            Some(ITEM_CAPSULES_FIRST)
        }
        "/bar/item_inset" if compact => Some(COMPACT_INSET),
        "/bar/notch_width" if !notch => Some(NOTCH_ONLY),
        "/bar/capsules" if !attached => Some(ATTACHED_ONLY),
        "/bar/floating_frame" if notch => Some(EDGE_FRAME_ONLY),
        "/bar/flare_radius" | "/bar/floating_frame" if !attached => Some(EDGE_FRAME_ONLY),
        // The notch has a shadow (it isn't flush along the whole edge).
        "/bar/shadow_strength" if notch && !cfg.bar().shadow => Some(tk("Turn on Shadow first")),
        "/bar/shadow" | "/bar/shadow_strength" if notch => None,
        "/bar/edge_gap"
        | "/bar/rim_width"
        | "/bar/rim_intensity"
        | "/bar/shadow"
        | "/bar/shadow_strength"
            if flush_frame =>
        {
            Some(FLOATING_ONLY)
        }
        "/bar/shadow_strength" if !cfg.bar().shadow => Some(tk("Turn on Shadow first")),
        "/bar/center_align" if cfg.bar().layout == BarLayout::ContiguousIsland => {
            Some(ISLAND_TOGETHER)
        }
        "/bar/pill_rows" if vertical || cfg.bar().layout != BarLayout::FloatingPills => {
            Some(tk("For glass pills at the top or bottom"))
        }
        "/panels/gap" if attached => Some(HANGS_FROM_BAR),
        "/sidebar/look/attach" if bar_floats => Some(tk(
            "Floats beside a floating bar; flush joins the edge frame",
        )),
        "/sidebar/look/margin" if !side_floating => Some(FLOATING_SIDE_ONLY),
        "/sidebar/look/radius" if flush_frame && !side_floating => Some(FLARED_FLUSH),
        "/panels/spring/stiffness" | "/panels/spring/damping" if !cfg.panels.spring.custom => {
            Some(CUSTOM_SPRING_OFF)
        }
        "/sidebar/look/spring/stiffness" | "/sidebar/look/spring/damping"
            if !cfg.sidebar.look.spring.custom =>
        {
            Some(CUSTOM_SPRING_OFF)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_specific_controls_explain_themselves() {
        let mut cfg = ShellConfig::default();
        assert_eq!(
            locked("/bar/flare_radius", &cfg),
            None,
            "flares belong to the default edge frame"
        );
        assert_eq!(locked("/bar/rim_width", &cfg), Some(FLOATING_ONLY));
        assert_eq!(
            locked("/bar/corner_radius", &cfg),
            None,
            "the bar radius works in every layout"
        );
        cfg.bar_mut().floating_frame = true;
        assert_eq!(
            locked("/bar/rim_width", &cfg),
            None,
            "the floating frame has a rim"
        );
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        assert_eq!(locked("/bar/flare_radius", &cfg), Some(EDGE_FRAME_ONLY));
        assert_eq!(locked("/panels/gap", &cfg), None);
        cfg.bar_mut().layout = BarLayout::ContiguousIsland;
        assert_eq!(locked("/bar/center_align", &cfg), Some(ISLAND_TOGETHER));
        assert_eq!(locked("/bar/notch_width", &cfg), Some(NOTCH_ONLY));
        assert_eq!(locked("/bar/capsules", &cfg), Some(ATTACHED_ONLY));
        cfg.bar_mut().layout = BarLayout::Notch;
        cfg.bar_mut().floating_frame = false;
        assert_eq!(locked("/bar/notch_width", &cfg), None);
        assert_eq!(locked("/bar/capsules", &cfg), None);
        assert_eq!(
            locked("/bar/flare_radius", &cfg),
            None,
            "the notch's shoulders are flares"
        );
        assert_eq!(locked("/bar/floating_frame", &cfg), Some(EDGE_FRAME_ONLY));
        assert_eq!(
            locked("/bar/shadow", &cfg),
            None,
            "the notch casts a shadow"
        );
        assert_eq!(locked("/panels/gap", &cfg), Some(HANGS_FROM_BAR));
        assert_eq!(
            locked("/panels/spring/damping", &cfg),
            Some(CUSTOM_SPRING_OFF)
        );
        cfg.panels.spring.custom = true;
        assert_eq!(locked("/panels/spring/damping", &cfg), None);
    }

    #[test]
    fn capsule_and_gap_controls_explain_themselves() {
        let mut cfg = ShellConfig::default();
        assert_eq!(locked("/bar/capsule_fill", &cfg), Some(CAPSULES_FIRST));
        cfg.bar_mut().item_capsules = true;
        assert_eq!(
            locked("/bar/capsule_fill", &cfg),
            None,
            "item capsules draw on every style"
        );
        cfg.bar_mut().item_capsules = false;
        cfg.bar_mut().capsules = true;
        assert_eq!(
            locked("/bar/capsule_outline", &cfg),
            None,
            "group capsules on the default edge frame"
        );
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        assert_eq!(
            locked("/bar/capsule_strength", &cfg),
            Some(CAPSULES_FIRST),
            "group capsules need an attached style"
        );
        assert_eq!(locked("/bar/window_gap", &cfg), None);
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Overlap;
        assert_eq!(locked("/bar/window_gap", &cfg), Some(FLOATS_OVER_WINDOWS));
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Fullscreen;
        assert_eq!(
            locked("/bar/window_gap", &cfg),
            None,
            "a bar hiding only for fullscreen keeps its space"
        );
        assert_eq!(
            locked("/bar/middle_click/command", &cfg),
            Some(COMMAND_FIRST)
        );
        cfg.bar_mut().middle_click.action = CornerAction::Command;
        assert_eq!(locked("/bar/middle_click/command", &cfg), None);
        cfg.bar_mut().click_through = true;
        for path in [
            "/bar/right_click",
            "/bar/middle_click/action",
            "/bar/scroll",
        ] {
            assert_eq!(locked(path, &cfg), Some(CLICKS_PASS_THROUGH), "{path}");
        }
    }

    /// Right-clicks in the gaps only apply to a split bar whose empty space
    /// opens the main menu; the lock agrees with what the shell does
    /// ([`ShellConfig::bar_gaps_open_menu`]).
    #[test]
    fn the_gap_click_setting_locks_where_there_are_no_gaps() {
        const PATH: &str = "/bar/right_click_gaps";
        let mut cfg = ShellConfig::default();
        assert_eq!(
            locked(PATH, &cfg),
            Some(NO_GAPS),
            "the default edge frame spans the edge"
        );
        for layout in BarLayout::ALL {
            cfg.bar_mut().layout = layout;
            assert_eq!(
                locked(PATH, &cfg).is_some(),
                layout.is_full_width(),
                "{layout:?}"
            );
        }
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        for position in [
            mandara_config::BarPosition::Left,
            mandara_config::BarPosition::Right,
        ] {
            cfg.bar_mut().position = position;
            assert_eq!(
                locked(PATH, &cfg),
                Some(NO_GAPS),
                "a side bar is an edge frame"
            );
        }
        cfg.bar_mut().position = mandara_config::BarPosition::Top;
        // Side bars joined to a split top bar turn it into the edge frame.
        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = true;
        assert_eq!(locked(PATH, &cfg), Some(NO_GAPS));
        cfg.side_bars.enabled = false;
        cfg.bar_mut().right_click = BarRightClick::DesktopMenu;
        assert_eq!(locked(PATH, &cfg), Some(GAPS_DESKTOP_MENU));
        cfg.bar_mut().right_click = BarRightClick::Menu;
        assert_eq!(locked(PATH, &cfg), Some(GAPS_SHORTCUTS_MENU));
        cfg.bar_mut().right_click = BarRightClick::None;
        assert_eq!(locked(PATH, &cfg), Some(GAPS_NOTHING));
        cfg.bar_mut().right_click_gaps = true;
        assert!(
            !cfg.bar_gaps_open_menu(),
            "gaps only route while empty space opens the main menu"
        );
        cfg.bar_mut().right_click_gaps = false;
        cfg.bar_mut().right_click = BarRightClick::MainMenu;
        cfg.bar_mut().click_through = true;
        assert_eq!(locked(PATH, &cfg), Some(CLICKS_PASS_THROUGH));
        cfg.bar_mut().click_through = false;
        assert_eq!(locked(PATH, &cfg), None);
        // Whenever it is unlocked and on, the shell routes the gaps.
        cfg.bar_mut().right_click_gaps = true;
        assert!(cfg.bar_gaps_open_menu());
    }

    #[test]
    fn every_entry_has_a_valid_default_and_range() {
        let cfg = ShellConfig::default();
        for e in entries() {
            let v = super::super::get(&cfg, &e);
            if let Control::Slider { min, max, .. } = e.control {
                let n = v
                    .as_f64()
                    .unwrap_or_else(|| panic!("{} default is not a number", e.path));
                assert!(
                    (min..=max).contains(&n),
                    "{} default {n} outside {min}..{max}",
                    e.path
                );
            }
        }
    }
}
