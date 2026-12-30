//! Registry entries for the side bars (`[side_bars]`) on Bars → Sidebars:
//! the switches, shape, items, material and motion. Which plugins each side
//! bar holds is arranged in that tab's side bar layout designer. Slider bounds
//! come from `mandara_config::side_bars::ranges`, the spans the shell
//! clamps to.

use mandara_config::ShellConfig;
use mandara_config::side_bars::{SideBarChips, SideBarShape, ranges};
use mandara_i18n::tk;

use super::{Control, Section, Setting, s, span};

/// Group names (in the Sidebars tab's side bar section, in order).
pub const SIDE_BARS: &str = tk("Regular sidebars");
pub const SIDE_BAR_SHAPE: &str = tk("Regular sidebar shape");
pub const SIDE_BAR_ITEMS: &str = tk("Regular sidebar items");
pub const SIDE_BAR_MATERIAL: &str = tk("Regular sidebar material");
/// Every side bar group, so a fold can tell which section it is in.
pub const GROUPS: [&str; 4] = [SIDE_BARS, SIDE_BAR_SHAPE, SIDE_BAR_ITEMS, SIDE_BAR_MATERIAL];

const SHAPES: &[(&str, &str)] = &[
    ("pills", tk("A pill per group")),
    ("island", tk("One island")),
    ("slab", tk("A full-length slab")),
];
const CHIPS: &[(&str, &str)] = &[
    ("icons", tk("Bare icons")),
    ("pills", tk("A pill per item")),
    ("island", tk("An island per group")),
];
const ALIGN: &[(&str, &str)] = &[
    ("screen", tk("Middle of the edge")),
    ("between", tk("Between the others")),
    ("start", tk("Under the top group")),
    ("end", tk("Over the bottom group")),
];
const ACCENTS: &[(&str, &str)] = &[
    ("theme", tk("Theme accent")),
    ("secondary", tk("Secondary")),
    ("tertiary", tk("Tertiary")),
    ("emerald", tk("Emerald")),
    ("amber", tk("Amber")),
    ("coral", tk("Coral")),
];

/// Notes shown in place of a control that does nothing right now.
const TURN_ON_FIRST: &str = tk("Turn on Regular sidebars first");
const TOP_OR_BOTTOM_ONLY: &str = tk("Only a top or bottom bar joins the regular sidebars");
const SHARES_BAR_MATERIAL: &str =
    tk("Joined regular sidebars share the bar's material, so the frame reads as one piece");
const JOINED_IS_FRAME: &str = tk("Joined regular sidebars hang from the bar as one frame");
const FLARES_ONLY: &str = tk("Joined regular sidebars and the slab only");
const RIM_FIRST: &str = tk("Turn on Rim light first");
const WASH_FIRST: &str = tk("Pick pills or islands for the items first");
const PILLS_FIRST: &str = tk("Pick pill items first");
const UNPIN_FIRST: &str = tk("Unpin a regular sidebar first");
const SIDE_OFF: &str = tk("Turn on this regular sidebar first");
const JOINED_EDGE_FRAME: &str = tk(
    "Joined regular sidebars draw the bar as the edge frame; your style comes back when they're separate",
);
const SIDE_BAR_EDGE: &str = tk(
    "A regular sidebar holds this edge now; choose Widget sidebar for an edge under Bars → Sidebars to use it",
);

pub fn entries() -> Vec<Setting> {
    use Control::*;
    use Section::*;
    let ms = |r: mandara_config::surfaces::Span| span(r, " ms");
    vec![
        // Bar → Side bars
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/enabled",
            tk("Regular sidebars"),
            tk(
                "A slim bar of plugin icons and pills on the left and right edges; panels pour out sideways. They replace the widget sidebar on their edges",
            ),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/joined",
            tk("Join with the bar"),
            tk(
                "The top bar and the regular sidebars become one frame with curved corners. The bar is drawn as the edge frame while they're joined; its own style comes back when they're separate",
            ),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/enabled",
            tk("Left regular sidebar"),
            tk("Show the bar on the left edge"),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/pinned",
            tk("Pin the left regular sidebar"),
            tk(
                "Pinned, it stays and windows tile beside it; unpinned, it slides away and comes back when the pointer touches the edge",
            ),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/accent",
            tk("Left accent"),
            tk("The colour its items light up and wash with"),
            Choice(ACCENTS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/chips",
            tk("Left item style"),
            tk("The left bar's own items: bare icons, pills or islands, or the shared item style"),
            Choice(OWN_CHIPS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/item_shape",
            tk("Left item shape"),
            tk("The left bar's own item shape, or the bar's"),
            Choice(OWN_ITEM_SHAPES),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/icon_shape",
            tk("Left icon shape"),
            tk("The left bar's own icon shape, or the shared one"),
            Choice(OWN_ICON_SHAPES),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/icon_fill",
            tk("Left icon colour"),
            tk("The left bar's own icon colour, or the bar's"),
            Choice(OWN_ICON_FILLS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/left/item_inset",
            tk("Left item inset"),
            tk("Space between the left bar's items and its long edges (unset: Item size)"),
            own_inset(),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/enabled",
            tk("Right regular sidebar"),
            tk("Show the bar on the right edge"),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/pinned",
            tk("Pin the right regular sidebar"),
            tk(
                "Pinned, it stays and windows tile beside it; unpinned, it slides away and comes back when the pointer touches the edge",
            ),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/accent",
            tk("Right accent"),
            tk("The colour its items light up and wash with"),
            Choice(ACCENTS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/chips",
            tk("Right item style"),
            tk("The right bar's own items: bare icons, pills or islands, or the shared item style"),
            Choice(OWN_CHIPS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/item_shape",
            tk("Right item shape"),
            tk("The right bar's own item shape, or the bar's"),
            Choice(OWN_ITEM_SHAPES),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/icon_shape",
            tk("Right icon shape"),
            tk("The right bar's own icon shape, or the shared one"),
            Choice(OWN_ICON_SHAPES),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/icon_fill",
            tk("Right icon colour"),
            tk("The right bar's own icon colour, or the bar's"),
            Choice(OWN_ICON_FILLS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/right/item_inset",
            tk("Right item inset"),
            tk("Space between the right bar's items and its long edges (unset: Item size)"),
            own_inset(),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/reveal_delay_ms",
            tk("Reveal delay"),
            tk("How long the pointer rests on the edge before an unpinned regular sidebar slides out"),
            ms(ranges::REVEAL_DELAY_MS),
        ),
        s(
            Bars,
            SIDE_BARS,
            "/side_bars/hide_delay_ms",
            tk("Hide delay"),
            tk(
                "How long an unpinned regular sidebar waits after the pointer leaves before it slides away",
            ),
            ms(ranges::HIDE_DELAY_MS),
        ),
        // Bar → Side bar shape
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/width",
            tk("Width"),
            tk("How wide each regular sidebar is"),
            span(ranges::WIDTH, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/shape",
            tk("Shape"),
            tk(
                "Separate regular sidebars: a glass pill per group, one island, or a slab along the whole edge",
            ),
            Choice(SHAPES),
        ),
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/edge_gap",
            tk("Edge gap"),
            tk(
                "Space between a separate regular sidebar and the screen edge, and around the groups at its ends",
            ),
            span(ranges::EDGE_GAP, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/corner_radius",
            tk("Corner radius"),
            tk("Roundness of the pills, island, slab and items"),
            span(ranges::CORNER_RADIUS, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/flare_radius",
            tk("Corner curves"),
            tk(
                "The curves where a regular sidebar meets the bar and the screen edge, and where its panels pour out",
            ),
            span(ranges::FLARE_RADIUS, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_SHAPE,
            "/side_bars/align",
            tk("Middle group"),
            tk("Where the middle group sits along the edge"),
            Choice(ALIGN),
        ),
        // Bar → Side bar items
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/chips",
            tk("Item style"),
            tk("Bare icons, every item on its own pill, or each group on one island"),
            Choice(CHIPS),
        ),
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/icon_shape",
            tk("Icon shape"),
            tk(
                "The shape of icon-sized pill items; the bar's own shape, or a round Material 3 Expressive shape",
            ),
            Choice(super::surface_settings::SIDE_ICON_SHAPES),
        ),
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/chip_size",
            tk("Item size"),
            tk("How wide each item is across the regular sidebar"),
            span(ranges::CHIP_SIZE, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/chip_padding",
            tk("Item padding"),
            tk("Space above and below each item's content"),
            span(ranges::CHIP_PADDING, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/chip_spacing",
            tk("Item spacing"),
            tk("Gap between neighbouring items"),
            span(ranges::CHIP_SPACING, " px"),
        ),
        s(
            Bars,
            SIDE_BAR_ITEMS,
            "/side_bars/chip_fill",
            tk("Wash strength"),
            tk("How strongly the pills and islands behind items stand out"),
            span(ranges::CHIP_FILL, "×"),
        ),
        // Bar → Side bar material
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/opacity",
            tk("Background opacity"),
            tk("Lower it to let the desktop (or the frosted glass) show through"),
            span(mandara_config::surfaces::ranges::OPACITY, ""),
        ),
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/tint",
            tk("Accent tint"),
            tk("Mixes each regular sidebar's accent into its background"),
            span(ranges::TINT, ""),
        ),
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/glass",
            tk("Frosted glass"),
            tk("Your wallpaper, frosted, behind the regular sidebars; lower the opacity to see it"),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/rim",
            tk("Rim light"),
            tk("A thin specular highlight around the glass"),
            Toggle,
        ),
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/rim_intensity",
            tk("Rim intensity"),
            tk("Strength of the highlight and shade"),
            span(mandara_config::surfaces::ranges::INTENSITY, "×"),
        ),
        s(
            Bars,
            SIDE_BAR_MATERIAL,
            "/side_bars/shadow",
            tk("Shadow"),
            tk("A soft shadow under separate regular sidebars"),
            Toggle,
        ),
    ]
}

/// Why the side bar setting at `path` (or a bar / sidebar setting the side
/// bars override) has no effect under `cfg`.
/// One bar's own look (`null`: follow the shared one).
const OWN_CHIPS: &[(&str, &str)] = &[
    ("null", tk("Shared")),
    ("icons", tk("Icons")),
    ("pills", tk("Pills")),
    ("island", tk("Island")),
];
const OWN_ITEM_SHAPES: &[(&str, &str)] = &[
    ("null", tk("Same as the bar")),
    ("capsule", tk("Capsule")),
    ("tile", tk("Rounded tile")),
    ("squircle", tk("Squircle")),
    ("connected", tk("Connected group")),
];
const OWN_ICON_SHAPES: &[(&str, &str)] = &[
    ("null", tk("Shared")),
    ("match", tk("Same as items")),
    ("circle", tk("Circle")),
    ("cookie", tk("Cookie")),
    ("clover", tk("Clover")),
    ("flower", tk("Flower")),
    ("burst", tk("Burst")),
    ("squircle", tk("Squircle")),
];
const OWN_ICON_FILLS: &[(&str, &str)] = &[
    ("null", tk("Same as the bar")),
    ("match", tk("Capsule colour")),
    ("accent", tk("Accent")),
    ("tertiary", tk("Tertiary")),
];

fn own_inset() -> Control {
    Control::OptionalSlider {
        min: f64::from(ranges::ITEM_INSET.min),
        max: f64::from(ranges::ITEM_INSET.max),
        step: f64::from(ranges::ITEM_INSET.step),
        unit: " px",
        default: f64::from(OWN_INSET_DEFAULT_PX),
    }
}

/// Where a bar's own item inset slider starts.
const OWN_INSET_DEFAULT_PX: f32 = 3.0;

pub fn locked(path: &str, cfg: &ShellConfig) -> Option<&'static str> {
    let sb = &cfg.side_bars;
    let joined = cfg.side_bars_join();
    // Settings the side bars take over while they're on.
    match path {
        "/bar/layout" | "/bar/floating_frame" if joined => return Some(JOINED_EDGE_FRAME),
        p if p.starts_with("/sidebar/")
            && !p.starts_with("/sidebar/look/")
            && cfg.sidebar.enabled
            && !cfg.sidebar_active() =>
        {
            return Some(SIDE_BAR_EDGE);
        }
        _ => {}
    }
    let rest = path.strip_prefix("/side_bars/")?;
    if rest != "enabled" && !sb.enabled {
        return Some(TURN_ON_FIRST);
    }
    let material = matches!(
        rest,
        "opacity" | "tint" | "glass" | "rim" | "rim_intensity" | "shadow"
    );
    match rest {
        "joined" if cfg.bar().position.is_vertical() => Some(TOP_OR_BOTTOM_ONLY),
        "shape" if joined => Some(JOINED_IS_FRAME),
        _ if material && joined => Some(SHARES_BAR_MATERIAL),
        "flare_radius" if !joined && sb.shape != SideBarShape::Slab => Some(FLARES_ONLY),
        "rim_intensity" if !sb.rim => Some(RIM_FIRST),
        "chip_fill" if sb.chips == SideBarChips::Icons => Some(WASH_FIRST),
        // A side bar with pill items of its own still follows the shared shape.
        "icon_shape"
            if [false, true]
                .into_iter()
                .all(|right| sb.items(right, cfg.bar()).chips != SideBarChips::Pills) =>
        {
            Some(PILLS_FIRST)
        }
        "reveal_delay_ms" | "hide_delay_ms" if sb.left.pinned && sb.right.pinned => {
            Some(UNPIN_FIRST)
        }
        "left/pinned" | "left/accent" | "left/chips" | "left/item_shape" | "left/icon_shape"
        | "left/icon_fill" | "left/item_inset"
            if !sb.left.enabled =>
        {
            Some(SIDE_OFF)
        }
        "right/pinned" | "right/accent" | "right/chips" | "right/item_shape"
        | "right/icon_shape" | "right/icon_fill" | "right/item_inset"
            if !sb.right.enabled =>
        {
            Some(SIDE_OFF)
        }
        "left/item_shape" | "left/icon_shape" | "left/icon_fill"
            if sb.items(false, cfg.bar()).chips != SideBarChips::Pills =>
        {
            Some(PILLS_FIRST)
        }
        "right/item_shape" | "right/icon_shape" | "right/icon_fill"
            if sb.items(true, cfg.bar()).chips != SideBarChips::Pills =>
        {
            Some(PILLS_FIRST)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_bar_controls_explain_themselves() {
        let mut cfg = ShellConfig::default();
        assert_eq!(locked("/side_bars/enabled", &cfg), None);
        assert_eq!(locked("/side_bars/width", &cfg), Some(TURN_ON_FIRST));
        assert_eq!(
            locked("/bar/layout", &cfg),
            None,
            "off: the bar keeps its own style"
        );
        assert_eq!(locked("/sidebar/mode", &cfg), None);
        cfg.side_bars.enabled = true;
        assert_eq!(locked("/side_bars/width", &cfg), None);
        assert_eq!(
            locked("/side_bars/opacity", &cfg),
            Some(SHARES_BAR_MATERIAL),
            "joined by default"
        );
        assert_eq!(locked("/side_bars/shape", &cfg), Some(JOINED_IS_FRAME));
        assert_eq!(locked("/bar/layout", &cfg), Some(JOINED_EDGE_FRAME));
        assert_eq!(
            locked("/sidebar/mode", &cfg),
            Some(SIDE_BAR_EDGE),
            "both side bars on: the sidebar gives way"
        );
        assert_eq!(
            locked("/sidebar/look/radius", &cfg),
            None,
            "the power dock still uses the look"
        );
        assert_eq!(
            locked("/side_bars/reveal_delay_ms", &cfg),
            Some(UNPIN_FIRST)
        );
        cfg.side_bars.right.pinned = false;
        assert_eq!(locked("/side_bars/reveal_delay_ms", &cfg), None);
        cfg.side_bars.joined = false;
        assert_eq!(locked("/side_bars/opacity", &cfg), None);
        assert_eq!(locked("/side_bars/flare_radius", &cfg), Some(FLARES_ONLY));
        cfg.side_bars.shape = SideBarShape::Slab;
        assert_eq!(locked("/side_bars/flare_radius", &cfg), None);
        assert_eq!(locked("/side_bars/chip_fill", &cfg), Some(WASH_FIRST));
        cfg.side_bars.left.enabled = false;
        assert_eq!(locked("/side_bars/left/accent", &cfg), Some(SIDE_OFF));
        assert_eq!(locked("/side_bars/left/item_shape", &cfg), Some(SIDE_OFF));
        // One bar's own shapes need pill items (its own or the shared).
        assert_eq!(
            locked("/side_bars/right/item_shape", &cfg),
            Some(PILLS_FIRST)
        );
        mandara_config::bar_styles::BarStyle::Rail.apply_to_side(&mut cfg, true);
        assert_eq!(
            locked("/side_bars/right/item_shape", &cfg),
            None,
            "a style gives it pills"
        );
        assert_eq!(locked("/side_bars/right/item_inset", &cfg), None);
    }

    /// The shared icon shape is open while any side bar draws pill items,
    /// its own or the shared ones, and locked only when none does.
    #[test]
    fn the_shared_icon_shape_follows_each_side_bars_items() {
        let mut cfg = ShellConfig::default();
        cfg.side_bars.enabled = true;
        cfg.side_bars.chips = SideBarChips::Icons;
        assert_eq!(locked("/side_bars/icon_shape", &cfg), Some(PILLS_FIRST));
        cfg.side_bars.right.chips = Some(SideBarChips::Pills);
        assert_eq!(
            locked("/side_bars/icon_shape", &cfg),
            None,
            "the right bar's own pills follow the shared shape"
        );
        cfg.side_bars.right.chips = None;
        cfg.side_bars.chips = SideBarChips::Pills;
        assert_eq!(locked("/side_bars/icon_shape", &cfg), None);
        cfg.side_bars.left.chips = Some(SideBarChips::Icons);
        cfg.side_bars.right.chips = Some(SideBarChips::Icons);
        assert_eq!(
            locked("/side_bars/icon_shape", &cfg),
            Some(PILLS_FIRST),
            "both bars chose plain icons"
        );
    }
}
