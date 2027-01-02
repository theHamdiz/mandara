//! Mandara icon set: hand-authored 24-unit stroke icons (2 px, round caps
//! and joins) embedded as SVG assets. GPUI rasterizes them with resvg as
//! anti-aliased masks tinted by the element's text color, so they stay crisp
//! at any scale and follow the theme. Also provides a few procedural icons
//! (ring meters, battery) that encode live values.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;
use std::borrow::Cow;
use std::f32::consts::TAU;

use gpui::{
    AssetSource, Bounds, IntoElement, ParentElement as _, PathBuilder, Pixels, SharedString, Styled, Window, canvas, div,
    point, px, svg,
};
use mandara_core::ToGpui;
use mandara_theme::Color;

mod symbols;

/// The folder Material symbols are served from.
const SYMBOLS_DIR: &str = "symbols/";
const HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#;
/// The same for a Material symbol, whose grid is 960 units.
const SYMBOL_HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 -960 960 960">"#;
const DIM: &str = r#" stroke-opacity="0.28""#;

/// The complete SVG document of a bundled icon as the design language draws
/// it (black; tint by coverage), for painting outside GPUI.
pub fn svg_source(name: &str) -> Option<String> {
    if crate::style::material()
        && let Some(svg) = symbol_source(name)
    {
        return Some(svg);
    }
    icon_body(name).map(|body| format!("{HEAD}{body}</svg>"))
}

/// The Material symbol for `name`.
fn symbol_source(name: &str) -> Option<String> {
    symbols::outline(name).map(|d| format!(r#"{SYMBOL_HEAD}<path d="{d}"/></svg>"#))
}

/// Where a bundled icon is served, in Mandara's drawing and as a symbol.
struct Served {
    drawn: SharedString,
    symbol: Option<SharedString>,
}

static SERVED: LazyLock<HashMap<&'static str, Served>> = LazyLock::new(|| {
    let served = |name: &'static str| Served {
        drawn: format!("icons/{name}.svg").into(),
        symbol: symbols::outline(name).map(|_| format!("{SYMBOLS_DIR}{name}.svg").into()),
    };
    ICON_NAMES.iter().map(|name| (*name, served(name))).collect()
});

/// The asset path of the bundled icon `name` in the current design
/// language.
pub fn path(name: &str) -> SharedString {
    let Some(served) = SERVED.get(name) else {
        return format!("icons/{name}.svg").into();
    };
    match &served.symbol {
        Some(symbol) if crate::style::material() => symbol.clone(),
        _ => served.drawn.clone(),
    }
}

/// `(name, body)` pairs; bodies are wrapped in [`HEAD`] when served.
fn icon_body(name: &str) -> Option<Cow<'static, str>> {
    let wifi = |tier: u8| -> String {
        let arc = |d: &str, lit: bool| format!(r#"<path d="{d}"{}/>"#, if lit { "" } else { DIM });
        format!(
            "{}{}{}<circle cx=\"12\" cy=\"19.2\" r=\"1.3\" fill=\"black\" stroke=\"none\"/>",
            arc("M2.5 8.8a14.5 14.5 0 0 1 19 0", tier >= 4),
            arc("M5.6 12.3a9.8 9.8 0 0 1 12.8 0", tier >= 3),
            arc("M8.8 15.8a5 5 0 0 1 6.4 0", tier >= 2),
        )
    };
    Some(match name {
        "wifi-0" => wifi(1).into(),
        "wifi-1" => wifi(2).into(),
        "wifi-2" => wifi(2).into(),
        "wifi-3" => wifi(3).into(),
        "wifi-4" => wifi(4).into(),
        "wifi-off" => format!("{}<path d=\"M3 3l18 18\"/>", wifi(0)).into(),
        "ethernet" => r#"<rect x="9" y="2.5" width="6" height="6" rx="1.6"/><rect x="2.5" y="15.5" width="6" height="6" rx="1.6"/><rect x="15.5" y="15.5" width="6" height="6" rx="1.6"/><path d="M5.5 15.5v-3.5h13v3.5M12 8.5v3.5"/>"#.into(),
        "bluetooth" => r#"<path d="M7 7l10 10-5 5V2l5 5L7 17"/>"#.into(),
        "bluetooth-off" => r#"<path d="M7 7l10 10-5 5V2l5 5L7 17" stroke-opacity="0.35"/><path d="M3 3l18 18"/>"#.into(),
        "volume-high" => r#"<path d="M11 5L6.5 9H3.5v6h3l4.5 4z"/><path d="M15.5 8.6a4.8 4.8 0 0 1 0 6.8"/><path d="M18.6 5.6a9 9 0 0 1 0 12.8"/>"#.into(),
        "volume-low" => r#"<path d="M11 5L6.5 9H3.5v6h3l4.5 4z"/><path d="M15.5 8.6a4.8 4.8 0 0 1 0 6.8"/>"#.into(),
        "volume-mute" => r#"<path d="M11 5L6.5 9H3.5v6h3l4.5 4z"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>"#.into(),
        // Global mute: the speaker struck through.
        "volume-off" => r#"<path d="M11 5L6.5 9H3.5v6h3l4.5 4z"/><path d="M15.5 8.6a4.8 4.8 0 0 1 0 6.8"/><path d="M3 3l18 18"/>"#.into(),
        "mic" => r#"<rect x="9" y="2.5" width="6" height="11.5" rx="3"/><path d="M5.5 10.5a6.5 6.5 0 0 0 13 0M12 17v4.5"/>"#.into(),
        "mic-off" => r#"<rect x="9" y="2.5" width="6" height="11.5" rx="3" stroke-opacity="0.35"/><path d="M5.5 10.5a6.5 6.5 0 0 0 13 0M12 17v4.5" stroke-opacity="0.35"/><path d="M3 3l18 18"/>"#.into(),
        "power" => r#"<path d="M12 2.5v9"/><path d="M18.4 6.6a9 9 0 1 1-12.8 0"/>"#.into(),
        "restart" => r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.6-6.1L3.5 8.5"/><path d="M3.5 3.5v5h5"/>"#.into(),
        "logout" => r#"<path d="M9.5 20.5h-4a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2h4"/><path d="M16 16.5l4.5-4.5L16 7.5"/><path d="M20.5 12H9.5"/>"#.into(),
        "lock" => r#"<rect x="4.5" y="10.5" width="15" height="10.5" rx="2.8"/><path d="M8 10.5V7a4 4 0 0 1 8 0v3.5"/>"#.into(),
        "moon" => r#"<path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7z"/>"#.into(),
        "sun" => r#"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M2.5 12h2M19.5 12h2M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/>"#.into(),
        "hibernate" => r#"<path d="M12 3v11"/><path d="M7.5 9.5L12 14l4.5-4.5"/><path d="M4.5 20.5h15"/>"#.into(),
        "play" => r#"<path d="M7.5 4.6v14.8a1 1 0 0 0 1.5.86l11.6-7.4a1 1 0 0 0 0-1.72L9 3.74a1 1 0 0 0-1.5.86z" fill="black"/>"#.into(),
        "pause" => r#"<rect x="6" y="4.5" width="4" height="15" rx="1.4" fill="black" stroke="none"/><rect x="14" y="4.5" width="4" height="15" rx="1.4" fill="black" stroke="none"/>"#.into(),
        "next" => r#"<path d="M4.5 6v12a1 1 0 0 0 1.55.83l8.6-6a1 1 0 0 0 0-1.66l-8.6-6A1 1 0 0 0 4.5 6z" fill="black"/><path d="M19 5v14"/>"#.into(),
        "previous" => r#"<path d="M19.5 6v12a1 1 0 0 1-1.55.83l-8.6-6a1 1 0 0 1 0-1.66l8.6-6A1 1 0 0 1 19.5 6z" fill="black"/><path d="M5 5v14"/>"#.into(),
        "music" => r#"<path d="M9 18V5.5l11-2v12.5"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="17.5" cy="16" r="2.5"/>"#.into(),
        // A radio set: antenna, body, speaker and dial.
        "radio" => r#"<path d="M6 8.5L17.5 3"/><rect x="3" y="8.5" width="18" height="12" rx="3"/><circle cx="15.5" cy="14.5" r="2.8"/><path d="M6.5 12.5h3.5M6.5 16.5h3.5"/>"#.into(),
        "cpu" => r#"<rect x="5" y="5" width="14" height="14" rx="3"/><rect x="9.25" y="9.25" width="5.5" height="5.5" rx="1.2"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>"#.into(),
        "memory" => r#"<rect x="2.5" y="6.5" width="19" height="11" rx="2.5"/><path d="M7 10.5v3M11 10.5v3M15 10.5v3M7 17.5v2M12 17.5v2M17 17.5v2"/>"#.into(),
        "disk" => r#"<ellipse cx="12" cy="5.5" rx="8" ry="3"/><path d="M4 5.5v13c0 1.66 3.6 3 8 3s8-1.34 8-3v-13"/><path d="M4 12c0 1.66 3.6 3 8 3s8-1.34 8-3"/>"#.into(),
        "crescent" => r#"<path d="M14.5 3a9 9 0 1 0 6.6 15.1A7.4 7.4 0 1 1 14.5 3z"/>"#.into(),
        "calendar" => r#"<rect x="3.5" y="5" width="17" height="16" rx="3"/><path d="M3.5 10h17M8 3v4M16 3v4"/>"#.into(),
        "grid" => r#"<rect x="3.5" y="3.5" width="7" height="7" rx="2.2" fill="black" stroke="none"/><rect x="13.5" y="3.5" width="7" height="7" rx="2.2" fill="black" stroke="none" fill-opacity="0.45"/><rect x="3.5" y="13.5" width="7" height="7" rx="2.2" fill="black" stroke="none" fill-opacity="0.45"/><rect x="13.5" y="13.5" width="7" height="7" rx="2.2" fill="black" stroke="none" fill-opacity="0.45"/>"#.into(),
        "search" => r#"<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/>"#.into(),
        "bell" => r#"<path d="M6 8.5a6 6 0 1 1 12 0c0 6.5 2.5 8.5 2.5 8.5h-17S6 15 6 8.5"/><path d="M10.2 20.5a2 2 0 0 0 3.6 0"/>"#.into(),
        "coffee" => r#"<path d="M17 8.5h1.2a3.6 3.6 0 0 1 0 7.2H17"/><path d="M3.5 8.5H17v8a4 4 0 0 1-4 4H7.5a4 4 0 0 1-4-4z"/><path d="M7 2.5v2.5M10.5 2.5v2.5M14 2.5v2.5"/>"#.into(),
        "window" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 9h18"/><circle cx="6.5" cy="6.5" r=".6" fill="black"/>"#.into(),
        "sidebar" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9.5 4v16"/>"#.into(),
        "headphones" => r#"<path d="M3.5 18v-6a8.5 8.5 0 0 1 17 0v6"/><path d="M20.5 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3.5 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2h-3z"/>"#.into(),
        "check" => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#.into(),
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#.into(),
        "minus" | "window-min" => r#"<path d="M5 12h14"/>"#.into(),
        "keyboard" => r#"<rect x="2.5" y="6" width="19" height="12" rx="3"/><path d="M6.5 10h1M10.5 10h1M14.5 10h1M18 10h-.5M7.5 14h9"/>"#.into(),
        "arrow" => r#"<path d="M5 19L19 5M10 5h9v9"/>"#.into(),
        "highlighter" => r#"<path d="M9.5 14.5l-4-4 8.2-6.7a1.8 1.8 0 0 1 2.4.1l3 3a1.8 1.8 0 0 1 .1 2.4z"/><path d="M5.5 10.5l-.7 3.7 1 1 3.7-.7"/><path d="M4 20h16"/>"#.into(),
        "step" => r#"<circle cx="12" cy="12" r="8.5"/><path d="M10.2 9.4L12.6 8v8"/>"#.into(),
        "blur" => r#"<rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M8.3 8.3h.01M12 8.3h.01M15.7 8.3h.01M8.3 12h.01M12 12h.01M15.7 12h.01M8.3 15.7h.01M12 15.7h.01M15.7 15.7h.01"/>"#.into(),
        "undo" => r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#.into(),
        "pointer" => r#"<path d="M5 3.5l13 7.2-5.8 1.6-2.5 5.6z"/>"#.into(),
        "pointer-shown" => r#"<path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M4 16v2a2 2 0 0 0 2 2h2"/><path d="M10 10l10 4-4.4 1.4-1.6 4.4z"/>"#.into(),
        "pointer-hidden" => r#"<path d="M4 8V6a2 2 0 0 1 2-2h2M4 16v2a2 2 0 0 0 2 2h2"/><path d="M10 10l10 4-4.4 1.4-1.6 4.4z"/><path d="M20.5 3.5l-17 17"/>"#.into(),
        // Two arrows away from each other: a larger view of the same thing.
        "expand" => r#"<path d="M14 5h5v5"/><path d="M19 5l-6 6"/><path d="M10 19H5v-5"/><path d="M5 19l6-6"/>"#.into(),
        "maximize" | "window-max" => r#"<rect x="5" y="5" width="14" height="14" rx="3"/>"#.into(),
        "window-restore" => r#"<rect x="5" y="9" width="10" height="10" rx="2.5"/><path d="M9 5h7a3 3 0 0 1 3 3v7"/>"#.into(),
        // A master–stack tiling layout (Studio → Compositor).
        "tiles" => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M11 4.5v15M11 12h9.5"/>"#.into(),
        "stash" => r#"<path d="M3.5 13.5l1.6 5a2 2 0 0 0 1.9 1.5h10a2 2 0 0 0 1.9-1.5l1.6-5"/><path d="M3.5 13.5h17"/><rect x="7" y="7.5" width="5" height="6" rx="1.2"/><path d="M15.5 3.5v6.5M13 7.5l2.5 2.5 2.5-2.5"/>"#.into(),
        "list" => r#"<path d="M8.5 6.5h12M8.5 12h12M8.5 17.5h12"/><circle cx="4.5" cy="6.5" r="1" fill="black" stroke="none"/><circle cx="4.5" cy="12" r="1" fill="black" stroke="none"/><circle cx="4.5" cy="17.5" r="1" fill="black" stroke="none"/>"#.into(),
        "layers" => r#"<path d="M12 3.5l8.5 4.5-8.5 4.5-8.5-4.5z"/><path d="M3.5 12.5l8.5 4.5 8.5-4.5"/><path d="M3.5 16.5l8.5 4.5 8.5-4.5"/>"#.into(),
        "image" => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="3"/><circle cx="9" cy="10" r="1.6"/><path d="M20.5 15.5l-4.5-4.5-9 8.5"/>"#.into(),
        "cloud" => r#"<path d="M7 18.5h10a4 4 0 0 0 .6-7.95A5.5 5.5 0 0 0 7 10.1a4.2 4.2 0 0 0 0 8.4z"/>"#.into(),
        "cloud-sun" => r#"<path d="M8 2.8v1.4M2.8 8h1.4M4.3 4.3l1 1M11.7 4.3l-1 1"/><path d="M5.4 10.6A3.4 3.4 0 0 1 11.2 6.8"/><path d="M9 20h8.5a3.5 3.5 0 0 0 .5-6.96A4.8 4.8 0 0 0 9 12.6a3.7 3.7 0 0 0 0 7.4z"/>"#.into(),
        "cloud-moon" => r#"<path d="M11.4 3.2a3.6 3.6 0 0 0 3.9 5.2A4.3 4.3 0 1 1 11.4 3.2z"/><path d="M8.5 20.5H17a3.5 3.5 0 0 0 .5-6.96A4.8 4.8 0 0 0 8.5 13.1a3.7 3.7 0 0 0 0 7.4z"/>"#.into(),
        "rain" => r#"<path d="M7 15h10a3.8 3.8 0 0 0 .5-7.56A5.2 5.2 0 0 0 7 7a4 4 0 0 0 0 8z"/><path d="M8.5 18l-1 2.8M12.5 18l-1 2.8M16.5 18l-1 2.8"/>"#.into(),
        "snow" => r#"<path d="M7 15h10a3.8 3.8 0 0 0 .5-7.56A5.2 5.2 0 0 0 7 7a4 4 0 0 0 0 8z"/><circle cx="8.5" cy="19" r="1" fill="black" stroke="none"/><circle cx="12" cy="20.8" r="1" fill="black" stroke="none"/><circle cx="15.5" cy="19" r="1" fill="black" stroke="none"/>"#.into(),
        "fog" => r#"<path d="M4.5 8h11M7.5 12h12M4.5 16h11M9 20h7"/>"#.into(),
        "bolt" => r#"<path d="M7 14h10a3.8 3.8 0 0 0 .5-7.56A5.2 5.2 0 0 0 7 6a4 4 0 0 0 0 8z"/><path d="M12.8 15l-2.3 3.6h3.2l-2.3 3.6"/>"#.into(),
        "droplet" => r#"<path d="M12 3.5c3.2 4 5.5 7.2 5.5 10.2a5.5 5.5 0 0 1-11 0c0-3 2.3-6.2 5.5-10.2z"/>"#.into(),
        "wind" => r#"<path d="M3.5 9h11a2.8 2.8 0 1 0-2.8-2.8M3.5 13.5h15a2.8 2.8 0 1 1-2.8 2.8M3.5 18h7"/>"#.into(),
        "sunset" => r#"<path d="M3.5 18h17M7 18a5 5 0 0 1 10 0M12 4v5M9.5 6.5L12 9l2.5-2.5M5 11.5l1.2 1.2M19 11.5l-1.2 1.2"/>"#.into(),
        "thermometer" => r#"<path d="M10 14.2V5.5a2 2 0 0 1 4 0v8.7a4 4 0 1 1-4 0z"/><path d="M12 9.5v6.5"/>"#.into(),
        "quote" => r#"<path d="M4 6h6v7H4zM14 6h6v7h-6zM10 13c0 3-2 5-5 5M20 13c0 3-2 5-5 5"/>"#.into(),
        "note" => r#"<path d="M14.5 3H7a2.5 2.5 0 0 0-2.5 2.5v13A2.5 2.5 0 0 0 7 21h10a2.5 2.5 0 0 0 2.5-2.5V8z"/><path d="M14.5 3v5h5M8.5 13h7M8.5 16.5h4.5"/>"#.into(),
        "list-check" => r#"<path d="M3.5 6.5l1.8 1.8 3.2-3.3M3.5 15.5l1.8 1.8 3.2-3.3M12 7h8.5M12 16h8.5"/>"#.into(),
        "circle" => r#"<circle cx="12" cy="12" r="8"/>"#.into(),
        "skip" => r#"<path d="M5.5 5.5l9 6.5-9 6.5zM18.5 5.5v13"/>"#.into(),
        "chevron-right" => r#"<path d="M9 6l6 6-6 6"/>"#.into(),
        // Mirror of chevron-right for right-to-left layouts (`bidi::dir_icon`).
        "chevron-left" => r#"<path d="M15 6l-6 6 6 6"/>"#.into(),
        // Read more / show less on folded reading cards.
        "chevron-down" => r#"<path d="M6 9l6 6 6-6"/>"#.into(),
        "chevron-up" => r#"<path d="M6 15l6-6 6 6"/>"#.into(),
        "refresh" => r#"<path d="M20.5 12a8.5 8.5 0 0 1-14.9 5.6M3.5 12A8.5 8.5 0 0 1 18.4 6.4"/><path d="M18.5 2.5v4h-4M5.5 21.5v-4h4"/>"#.into(),
        "translate" => r#"<path d="m5 8 6 6m-7 0 6-6 2-3M2 5h12M7 2h1m14 20-5-11-5 11m2-4h6"/>"#.into(),
        "lock-open" => r#"<rect x="4.5" y="10.5" width="15" height="10.5" rx="2.8"/><path d="M8 10.5V7a4 4 0 0 1 7.7-1.5"/>"#.into(),
        "camera" => r#"<path d="M3.5 8.5a2 2 0 0 1 2-2h2.2l1.6-2.5h5.4l1.6 2.5h2.2a2 2 0 0 1 2 2v9.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/><circle cx="12" cy="13" r="3.5"/>"#.into(),
        "globe" => r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/>"#.into(),
        // Three upright faders at different levels (the equalizer).
        "equalizer" => r#"<path d="M6 4v9M6 16v4M12 4v2.5M12 9.5V20M18 4v6M18 13v7"/><rect x="4" y="13" width="4" height="3" rx="1.2"/><rect x="10" y="6.5" width="4" height="3" rx="1.2"/><rect x="16" y="10" width="4" height="3" rx="1.2"/>"#.into(),
        "sliders" => r#"<path d="M4 7h10M18 7h2M4 17h4M12 17h8"/><circle cx="16" cy="7" r="2"/><circle cx="10" cy="17" r="2"/>"#.into(),
        "crosshair" => r#"<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="2.5"/><path d="M12 2v4M12 18v4M2 12h4M18 12h4"/>"#.into(),
        "text-scan" => r#"<path d="M3 8V5.5A2.5 2.5 0 0 1 5.5 3H8M16 3h2.5A2.5 2.5 0 0 1 21 5.5V8M21 16v2.5a2.5 2.5 0 0 1-2.5 2.5H16M8 21H5.5A2.5 2.5 0 0 1 3 18.5V16"/><path d="M8 8.5h8M12 8.5v7.5"/>"#.into(),
        "clipboard" => r#"<rect x="5" y="4.5" width="14" height="17" rx="2.5"/><rect x="8.5" y="2.5" width="7" height="4" rx="1.5"/><path d="M9 11.5h6M9 15.5h4"/>"#.into(),
        "crop" => r#"<path d="M6.5 2.5v14a1 1 0 0 0 1 1h14"/><path d="M2.5 6.5h14a1 1 0 0 1 1 1v14"/>"#.into(),
        "monitor" => r#"<rect x="2.5" y="3.5" width="19" height="13" rx="2.5"/><path d="M8.5 20.5h7M12 16.5v4"/>"#.into(),
        "trash" => r#"<path d="M4 7h16"/><path d="M9.5 7V4.5h5V7"/><path d="M6 7l1 13a1.5 1.5 0 0 0 1.5 1.4h7A1.5 1.5 0 0 0 17 20l1-13"/>"#.into(),
        "timer" => r#"<circle cx="12" cy="13.5" r="7.5"/><path d="M12 9.5v4l2.5 2M9.5 2.5h5"/>"#.into(),
        "pin" => r#"<path d="M9 3.5h6l-1 6 3.5 3.5H6.5L10 9.5z"/><path d="M12 13v7.5"/>"#.into(),
        "pin-off" => r#"<path d="M9 3.5h6l-1 6 3.5 3.5H6.5L10 9.5z" stroke-opacity="0.4"/><path d="M12 13v7.5" stroke-opacity="0.4"/><path d="M3 3l18 18"/>"#.into(),
        "close" | "window-close" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#.into(),
        "user" => r#"<circle cx="12" cy="8" r="4"/><path d="M4.5 20.5a7.5 7.5 0 0 1 15 0"/>"#.into(),
        "user-plus" => r#"<circle cx="10" cy="8" r="4"/><path d="M3 20.5a7 7 0 0 1 14 0"/><path d="M19 7.5v6M16 10.5h6"/>"#.into(),
        "key" => r#"<circle cx="8" cy="15" r="4.5"/><path d="M11.2 11.8L20 3M16.5 6.5l2.5 2.5M14 9l2 2"/>"#.into(),
        // System plugins (drives, containers, services, power, updates).
        "eject" => r#"<path d="M12 5l7 8H5z"/><path d="M5 18.5h14"/>"#.into(),
        "usb" => r#"<path d="M12 3v13.5"/><path d="M9.5 5.5L12 3l2.5 2.5"/><path d="M12 12.5L7.5 10V7.5"/><path d="M12 14.5l4.5-2.5V9.5"/><circle cx="7.5" cy="6.5" r="1"/><rect x="15.5" y="7.5" width="2" height="2" rx=".4"/><circle cx="12" cy="18.5" r="2"/>"#.into(),
        "box" => r#"<path d="M12 2.8l8 4.4v9.6l-8 4.4-8-4.4V7.2z"/><path d="M4 7.2l8 4.4 8-4.4"/><path d="M12 11.6v9.6"/>"#.into(),
        "package" => r#"<path d="M12 2.8l8 4.4v9.6l-8 4.4-8-4.4V7.2z"/><path d="M4 7.2l8 4.4 8-4.4"/><path d="M12 11.6v9.6"/><path d="M8 5l8 4.4"/>"#.into(),
        "gauge" => r#"<path d="M4.2 17.5a9 9 0 1 1 15.6 0"/><path d="M12 13.5l4-4.5"/><circle cx="12" cy="13.5" r="1.4"/>"#.into(),
        "leaf" => r#"<path d="M20 4C10 4 5 9 5 16v3h3c7 0 12-5 12-15z"/><path d="M5 19c3.5-4.5 7-7.5 10.5-9.5"/>"#.into(),
        "download" => r#"<path d="M12 4v11"/><path d="M7.5 10.5L12 15l4.5-4.5"/><path d="M5 19.5h14"/>"#.into(),
        "server" => r#"<rect x="3.5" y="4" width="17" height="7" rx="2"/><rect x="3.5" y="13" width="17" height="7" rx="2"/><path d="M7.5 7.5h.01M7.5 16.5h.01"/>"#.into(),
        "terminal" => r#"<rect x="3" y="4.5" width="18" height="15" rx="3"/><path d="M7.5 10l3 2.5-3 2.5"/><path d="M13 15.5h4"/>"#.into(),
        "battery" => r#"<rect x="2.5" y="7" width="16.5" height="10" rx="2.5"/><path d="M21.5 10.5v3"/>"#.into(),
        "plug" => r#"<path d="M9 3v4.5M15 3v4.5"/><path d="M6.5 7.5h11v3a5.5 5.5 0 0 1-11 0z"/><path d="M12 16v5"/>"#.into(),
        "external" => r#"<path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M18 14v4.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 18.5v-11A1.5 1.5 0 0 1 5.5 6H10"/>"#.into(),
        "github" => r#"<path d="M8 20.5v-3c-3 .8-3-1.5-4.3-2M16 21v-4.2c0-1-.3-1.6-.7-2 2.7-.3 5.5-1.3 5.5-6a4.8 4.8 0 0 0-1.3-3.3c.1-.5.6-2-.2-3.5 0 0-1.1-.3-3.6 1.3a12.3 12.3 0 0 0-6.5 0C6.7 1.7 5.6 2 5.6 2c-.8 1.5-.3 3-.2 3.5a4.8 4.8 0 0 0-1.3 3.3c0 4.7 2.8 5.7 5.5 6-.4.4-.7 1.2-.7 2V21"/>"#.into(),
        "rss" => r#"<path d="M5 4a15 15 0 0 1 15 15M5 10a9 9 0 0 1 9 9"/><circle cx="6" cy="18" r="2" fill="black" stroke="none"/>"#.into(),
        // A speech bubble: comments and replies.
        "message" => r#"<path d="M5.5 4.5h13a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H11l-4.5 3.5v-3.5h-1a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2z"/>"#.into(),
        // Two bubbles in conversation: discussion communities.
        "messages" => r#"<path d="M4.5 3.5h9a2 2 0 0 1 2 2v5.5a2 2 0 0 1-2 2H9l-3.5 3v-3h-1a2 2 0 0 1-2-2V5.5a2 2 0 0 1 2-2z"/><path d="M18 8.5h1.5a2 2 0 0 1 2 2V16a2 2 0 0 1-2 2h-1v3L15 18h-3.5a2 2 0 0 1-1.6-.8"/>"#.into(),
        "discord" => r#"<path d="M8 5.4a15 15 0 0 0-3.4 1.2C2.8 9.4 2.2 12.2 2.5 15.1a14 14 0 0 0 4.2 2.4l1.2-1.8M16 5.4a15 15 0 0 1 3.4 1.2c1.8 2.8 2.4 5.6 2.1 8.5a14 14 0 0 1-4.2 2.4l-1.2-1.8M6.8 14.7c3.5 1.8 6.9 1.8 10.4 0M8 5.4l.6-1.6M16 5.4l-.6-1.6M8 5.4a21 21 0 0 1 8 0"/><ellipse cx="8.6" cy="11.5" rx="1" ry="1.4" fill="black" stroke="none"/><ellipse cx="15.4" cy="11.5" rx="1" ry="1.4" fill="black" stroke="none"/>"#.into(),
        "folder" => r#"<path d="M3.5 7a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>"#.into(),
        "stop" => r#"<rect x="6" y="6" width="12" height="12" rx="2.5"/>"#.into(),
        "patreon" => r#"<circle cx="14.7" cy="9.4" r="5.8"/><path d="M4.5 3.6v16.8"/>"#.into(),
        "pet-cat" => r#"<path d="M5 10.5V4.2l4.2 2.6a10 10 0 0 1 5.6 0L19 4.2v6.3a7.6 7.6 0 0 1 .5 2.8c0 3.9-3.4 6.7-7.5 6.7s-7.5-2.8-7.5-6.7a7.6 7.6 0 0 1 .5-2.8z"/><path d="M9 12.2v.6M15 12.2v.6"/><path d="M10.4 16.1c.9.8 2.3.8 3.2 0"/>"#.into(),
        "pet-dog" => r#"<path d="M7.4 6.4C8.7 5.5 10.3 5 12 5s3.3.5 4.6 1.4c.9 1.2 1.4 2.9 1.4 5.1v2.3c0 3.5-2.7 6.2-6 6.2s-6-2.7-6-6.2v-2.3c0-2.2.5-3.9 1.4-5.1z"/><path d="M7.4 6.4C4.6 5.7 2.8 7.9 2.8 11c0 1.9.7 3.1 1.8 3.1.8 0 1.4-.6 1.4-1.7M16.6 6.4c2.8-.7 4.6 1.5 4.6 4.6 0 1.9-.7 3.1-1.8 3.1-.8 0-1.4-.6-1.4-1.7"/><path d="M9.7 11v.5M14.3 11v.5"/><path d="M11.3 15h1.4" stroke-width="2.8"/>"#.into(),
        "pet-rabbit" => r#"<path d="M9.6 11C7.3 9.2 6.3 6.5 6.6 3.8c.1-1.1 1.5-1.5 2.3-.6C10.4 4.8 11.3 7.3 11.5 10.2M14.4 11c2.3-1.8 3.3-4.5 3-7.2-.1-1.1-1.5-1.5-2.3-.6-1.5 1.6-2.4 4.1-2.6 7"/><path d="M12 10.2c3.7 0 6.2 2.3 6.2 5.3s-2.5 5.3-6.2 5.3-6.2-2.3-6.2-5.3 2.5-5.3 6.2-5.3z"/><path d="M9.7 14.8v.4M14.3 14.8v.4"/>"#.into(),
        "pet-fox" => r#"<path d="M4 4.5l4.8 2.7a9 9 0 0 1 6.4 0L20 4.5c.7 3 .5 5.7-.5 8.1L12 20.5l-7.5-7.9C3.5 10.2 3.3 7.5 4 4.5z"/><path d="M9.3 11.4v.3M14.7 11.4v.3"/><path d="M11 15.6h2l-1 1.2z"/>"#.into(),
        "heart" => r#"<path d="M12 20s-7.5-4.6-7.5-10A4.3 4.3 0 0 1 12 7.4 4.3 4.3 0 0 1 19.5 10c0 5.4-7.5 10-7.5 10z"/>"#.into(),
        "alert" => r#"<path d="M10.3 4.5a2 2 0 0 1 3.4 0l7.6 13a2 2 0 0 1-1.7 3H4.4a2 2 0 0 1-1.7-3z"/><path d="M12 10v4"/><path d="M12 17.2h.01"/>"#.into(),
        "zap" => r#"<path d="M13.5 2.5L5 13.5h6.5l-1 8 8.5-11h-6.5z"/>"#.into(),
        "eyedropper" => r#"<path d="M14.6 5.4l1.9-1.9a2.4 2.4 0 0 1 3.4 3.4l-1.9 1.9"/><path d="M12.4 6.6l5 5"/><path d="M15.9 10.1l-8.2 8.2a2 2 0 0 1-1 .5l-2.2.4.4-2.2a2 2 0 0 1 .5-1l8.2-8.2"/>"#.into(),
        "waves" => r#"<path d="M2.5 7.5c1.6 0 1.6-1.5 3.2-1.5s1.6 1.5 3.2 1.5 1.6-1.5 3.1-1.5 1.6 1.5 3.2 1.5 1.6-1.5 3.2-1.5 1.6 1.5 3.1 1.5"/><path d="M2.5 12.5c1.6 0 1.6-1.5 3.2-1.5s1.6 1.5 3.2 1.5 1.6-1.5 3.1-1.5 1.6 1.5 3.2 1.5 1.6-1.5 3.2-1.5 1.6 1.5 3.1 1.5"/><path d="M2.5 17.5c1.6 0 1.6-1.5 3.2-1.5s1.6 1.5 3.2 1.5 1.6-1.5 3.1-1.5 1.6 1.5 3.2 1.5 1.6-1.5 3.2-1.5 1.6 1.5 3.1 1.5"/>"#.into(),
        "arrow-down" => r#"<path d="M12 4.5v15M6.5 14l5.5 5.5 5.5-5.5"/>"#.into(),
        "arrow-up" => r#"<path d="M12 19.5v-15M6.5 10L12 4.5 17.5 10"/>"#.into(),
        "shield" => r#"<path d="M12 2.8l7.5 3v5.6c0 4.6-3.2 8.4-7.5 9.8-4.3-1.4-7.5-5.2-7.5-9.8V5.8z"/><path d="M9 12l2.2 2.2L15.5 10"/>"#.into(),
        "copy" => r#"<rect x="8.5" y="8.5" width="12" height="12" rx="2.5"/><path d="M15.5 8.5V6a2.5 2.5 0 0 0-2.5-2.5H6A2.5 2.5 0 0 0 3.5 6v7A2.5 2.5 0 0 0 6 15.5h2.5"/>"#.into(),
        "clock" => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#.into(),
        "flame" => r#"<path d="M12 21c-3.6 0-6.5-2.6-6.5-6.2 0-3.4 2.5-5.3 3.6-8.3.3 1.9 1.2 3 2.4 3.6.1-2.8 1.3-5.3 3.4-7.1-.2 2.9 1 4.9 2.3 6.6 1 1.4 1.3 2.8 1.3 4.6 0 3.4-2.9 6.4-6.5 6.4z"/>"#.into(),
        "eye" => r#"<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/>"#.into(),
        "eye-off" => r#"<path d="M9.9 5.8A9.6 9.6 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-2.6 3.4M6.6 6.6C4 8.3 2.5 12 2.5 12S6 18.5 12 18.5a9 9 0 0 0 5.4-1.9"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2"/><path d="M3.5 3.5l17 17"/>"#.into(),
        "pencil" => r#"<path d="M15.5 4.5l4 4L8.5 19.5l-5 1 1-5z"/><path d="M13.5 6.5l4 4"/>"#.into(),
        // The games: one Sudoku box with a filled cell; four tiles, one merged.
        "sudoku" => r#"<rect x="3.5" y="3.5" width="17" height="17" rx="3"/><path d="M9.2 3.5v17M14.8 3.5v17M3.5 9.2h17M3.5 14.8h17"/><rect x="15.6" y="4.4" width="4" height="4" rx="1" fill="black" stroke="none"/>"#.into(),
        "game-2048" => r#"<rect x="3.5" y="3.5" width="7.5" height="7.5" rx="2"/><rect x="13" y="3.5" width="7.5" height="7.5" rx="2"/><rect x="3.5" y="13" width="7.5" height="7.5" rx="2"/><rect x="13" y="13" width="7.5" height="7.5" rx="2" fill="black"/>"#.into(),
        // More games: an interlocking piece, a tile sliding into the gap, a
        // flag on a cell; the flag and the mine on the field.
        "jigsaw" => r#"<path d="M5.5 6.5H10.75C10.75 5.1 9.8 5.1 9.8 4.2C9.8 3.8 10.4 3.5 12 3.5C13.6 3.5 14.2 3.8 14.2 4.2C14.2 5.1 13.25 5.1 13.25 6.5H15.5Q17.5 6.5 17.5 8.5V10.75C18.9 10.75 18.9 9.8 19.8 9.8C20.2 9.8 20.5 10.4 20.5 12C20.5 13.6 20.2 14.2 19.8 14.2C18.9 14.2 18.9 13.25 17.5 13.25V18.5Q17.5 20.5 15.5 20.5H13.25C13.25 19.1 14.2 19.1 14.2 18.2C14.2 17.8 13.6 17.5 12 17.5C10.4 17.5 9.8 17.8 9.8 18.2C9.8 19.1 10.75 19.1 10.75 20.5H5.5Q3.5 20.5 3.5 18.5V13.25C4.9 13.25 4.9 14.2 5.8 14.2C6.2 14.2 6.5 13.6 6.5 12C6.5 10.4 6.2 9.8 5.8 9.8C4.9 9.8 4.9 10.75 3.5 10.75V8.5Q3.5 6.5 5.5 6.5Z"/>"#.into(),
        "number-slide" => r#"<rect x="3.5" y="3.5" width="17" height="17" rx="3"/><rect x="5.1" y="5.4" width="5.6" height="5.6" rx="1.2" fill="black" stroke="none"/><rect x="13.3" y="5.4" width="5.6" height="5.6" rx="1.2" fill="black" stroke="none"/><rect x="9.2" y="13" width="5.6" height="5.6" rx="1.2" fill="black" stroke="none"/>"#.into(),
        "minesweeper" => r#"<rect x="3.5" y="3.5" width="17" height="17" rx="3"/><path d="M8.25 6.5v10M7 16.5h2.5"/><path d="M8.25 6.6h.9l6.3 2.6q.7 .3 0 .6l-6.3 2.6h-.9z" fill="black" stroke="none"/>"#.into(),
        "flag" => r#"<path d="M7 4v16M5 20h4"/><path d="M7 4.5h1.2l9.1 3.7q1 .4 0 .8l-9.1 3.7H7z" fill="black" stroke="none"/>"#.into(),
        "mine" => r#"<path d="M12 4.3v2M12 17.7v2M4.3 12h2M17.7 12h2M6.5 6.5 8 8M16 16l1.5 1.5M17.5 6.5 16 8M8 16l-1.5 1.5"/><path d="M12 5.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4zM10 9.3a1.1 1.1 0 1 0 2.2 0a1.1 1.1 0 1 0-2.2 0z" fill="black" stroke="none" fill-rule="evenodd"/>"#.into(),
        "redo" => r#"<path d="M15 14l5-5-5-5"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13"/>"#.into(),
        "eraser" => r#"<path d="M9 19.5h11"/><path d="M5.2 15.3l9.6-9.6a2 2 0 0 1 2.8 0l2.2 2.2a2 2 0 0 1 0 2.8L12 18.5H8.4z"/><path d="M9.6 10.9l4.6 4.6"/>"#.into(),
        "lightbulb" => r#"<path d="M9.5 18h5M10.5 21h3"/><path d="M12 3a6 6 0 0 0-3.6 10.8c.6.5 1 1.2 1.1 2V16h5v-.2c.1-.8.5-1.5 1.1-2A6 6 0 0 0 12 3z"/>"#.into(),
        // A paint brush: making art (the wallpaper generator).
        "brush" => r#"<path d="M20 4l-8.2 8.2"/><path d="M15.6 7.1l1.3 1.3"/><path d="M11.8 12.2c-2.1-1.3-4.9-.1-5.3 2.6-.3 1.9-1.2 3-2.7 3.6 2.8 1.6 6.5 1.1 8.1-1.2 1-1.4 1-3.4-.1-5z"/>"#.into(),
        // A house: the main menu's home page.
        "home" => r#"<path d="M3.5 11L12 4l8.5 7"/><path d="M5.5 9.5V20h4.5v-5.5h4V20h4.5V9.5"/>"#.into(),
        "phone" => r#"<rect x="6" y="2.5" width="12" height="19" rx="3"/><path d="M10 5.5h4"/><circle cx="12" cy="18.2" r=".8" fill="black" stroke="none"/>"#.into(),
        // An artist's palette: colours and themes.
        "palette" => r#"<path d="M12 21a9 9 0 1 1 9-9c0 2.5-2 3.5-4 3.5h-1.8a1.7 1.7 0 0 0-1.2 2.9 1.6 1.6 0 0 1-1.1 2.6z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="14.5" cy="7" r="1"/><circle cx="17" cy="11" r="1"/>"#.into(),
        // A die: something chosen at random.
        "smile" => r#"<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14.5c1.8 2.3 5.2 2.3 7 0"/><path d="M9 9.8v.1M15 9.8v.1" stroke-width="2.2"/>"#.into(),
        "coins" => r#"<ellipse cx="9" cy="6.5" rx="6" ry="3"/><path d="M3 6.5v4.2c0 1.7 2.7 3 6 3M15 6.5v2.3M3 10.7v4.2c0 1.5 2 2.7 4.8 3"/><ellipse cx="15" cy="12.5" rx="6" ry="3"/><path d="M9 12.5v5c0 1.7 2.7 3 6 3s6-1.3 6-3v-5"/>"#.into(),
        "ruler" => r#"<rect x="1.6" y="7.6" width="20.8" height="8.8" rx="2.2" transform="rotate(-45 12 12)"/><path d="M8.1 11.9l2 2M11 9l2.8 2.8M13.9 6.1l2 2"/>"#.into(),
        "calculator" => r#"<rect x="5" y="3" width="14" height="18" rx="2.5"/><path d="M8.5 7.5h7"/><path d="M9 12v.1M12 12v.1M15 12v.1M9 16.5v.1M12 16.5v.1M15 16.5v.1" stroke-width="2"/>"#.into(),
        "dice" => r#"<rect x="4" y="4" width="16" height="16" rx="3.5"/><circle cx="8.8" cy="8.8" r="1.25" fill="black" stroke="none"/><circle cx="15.2" cy="8.8" r="1.25" fill="black" stroke="none"/><circle cx="12" cy="12" r="1.25" fill="black" stroke="none"/><circle cx="8.8" cy="15.2" r="1.25" fill="black" stroke="none"/><circle cx="15.2" cy="15.2" r="1.25" fill="black" stroke="none"/>"#.into(),
        // A page with lines and a version tag: release notes.
        "release-notes" => r#"<path d="M14.5 3H7a2.5 2.5 0 0 0-2.5 2.5v13A2.5 2.5 0 0 0 7 21h10a2.5 2.5 0 0 0 2.5-2.5V8z"/><path d="M14.5 3v5h5"/><path d="M8.5 12.5h7M8.5 16h4"/><path d="M8.5 7.5h2.5"/>"#.into(),
        "sparkles" => r#"<path d="M10.5 3.5l1.6 4.4a3 3 0 0 0 1.8 1.8l4.4 1.6-4.4 1.6a3 3 0 0 0-1.8 1.8l-1.6 4.4-1.6-4.4a3 3 0 0 0-1.8-1.8L2.7 11.3l4.4-1.6a3 3 0 0 0 1.8-1.8z"/><path d="M18.5 2.5v4M16.5 4.5h4M19 16.5v3M17.5 18h3"/>"#.into(),
        // A branch leaving a trunk: Git repositories.
        "git-branch" => r#"<path d="M6 3.5v12"/><circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="6" r="2.5"/><path d="M18 8.5c0 4.7-3.8 7-8.5 8.6"/>"#.into(),
        // Two linked jobs: CI workflows.
        "workflow" => r#"<rect x="3" y="3.5" width="7.5" height="7.5" rx="2.2"/><rect x="13.5" y="13" width="7.5" height="7.5" rx="2.2"/><path d="M6.75 11v2.5a3.25 3.25 0 0 0 3.25 3.25h3.5"/>"#.into(),
        // A beetle: crashes and bugs.
        "bug" => r#"<rect x="7" y="8" width="10" height="12.5" rx="5"/><path d="M9.5 8a2.5 2.5 0 0 1 5 0"/><path d="M12 11.5v9"/><path d="M7 13H3.5M20.5 13H17M7.4 17l-2.9 2M16.6 17l2.9 2M7.6 9.8L5 7.5M16.4 9.8L19 7.5"/>"#.into(),
        // A pointed (mihrab) arch with an inner doorway: Jannah.
        "arch" => r#"<path d="M5 21V11.6c0-3.9 3-6.8 7-8.6 4 1.8 7 4.7 7 8.6V21"/><path d="M3.5 21h17"/><path d="M9.5 21v-4.6c0-1.3 1-2.4 2.5-3.3 1.5.9 2.5 2 2.5 3.3V21"/>"#.into(),
        // An open book: reading (the Qur'an tab).
        "book" => r#"<path d="M12 6.5C10.2 5.1 7.4 4.5 4 4.5V18c3.4 0 6.2.6 8 2 1.8-1.4 4.6-2 8-2V4.5c-3.4 0-6.2.6-8 2z"/><path d="M12 6.5V20"/>"#.into(),
        "books" => r#"<rect x="2.5" y="4" width="4.6" height="16.5" rx="1.3"/><rect x="7.1" y="7" width="4.4" height="13.5" rx="1.3"/><rect x="16" y="5.4" width="4.4" height="14.8" rx="1.3" transform="rotate(-13 18.2 20.2)"/><path d="M2.5 8.2h4.6M7.1 11.2h4.4"/>"#.into(),
        "gamepad" => r#"<path d="M7.6 6.5h8.8a5 5 0 0 1 4.9 4.1l.9 5a2.6 2.6 0 0 1-4.6 2.1L15.4 15H8.6l-2.2 2.7a2.6 2.6 0 0 1-4.6-2.1l.9-5a5 5 0 0 1 4.9-4.1z"/><path d="M8.4 9.2v3M6.9 10.7h3"/><circle cx="14.7" cy="11.9" r="1.1" fill="black" stroke="none"/><circle cx="17" cy="9.7" r="1.1" fill="black" stroke="none"/>"#.into(),
        "ship" => r#"<path d="M4.7 17L3 12.5h18L19.3 17"/><path d="M6 12.5V8.3h12v4.2M10 8.3V3.8h4v4.5"/><path d="M2.5 20.6c1.6 0 1.6-1.4 3.2-1.4s1.6 1.4 3.1 1.4 1.6-1.4 3.2-1.4 1.6 1.4 3.2 1.4 1.5-1.4 3.1-1.4 1.6 1.4 3.2 1.4"/>"#.into(),
        // A bound manuscript with a lozenge medallion on its cover: the
        // Hadith library.
        "hadith" => r#"<path d="M6.5 3.5h12v14h-12A2 2 0 0 0 4.5 19.5V5.5a2 2 0 0 1 2-2z"/><path d="M4.5 19.5a2 2 0 0 0 2 2h12v-4"/><path d="M12.5 7.2l2.6 3.3-2.6 3.3-2.6-3.3z"/>"#.into(),
        // A ribbon marker: bookmarks.
        "bookmark" => r#"<path d="M7 3.5h10a1.5 1.5 0 0 1 1.5 1.5v15.5L12 16.2l-6.5 4.3V5A1.5 1.5 0 0 1 7 3.5z"/>"#.into(),
        // An "i" in a circle: more about something.
        "info" => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 11v5.5"/><path d="M12 7.6h.01"/>"#.into(),
        // A digital clock face: "10:0" in segment bars on a rounded screen.
        "clock-digital" => r#"<rect x="2.5" y="6" width="19" height="12" rx="3"/><path d="M6.5 10v4"/><path d="M9 10h2.5v4H9z"/><path d="M13.75 10.75h.01M13.75 13.25h.01"/><path d="M16 10h2.5v4H16z"/>"#.into(),
        // A record: the disc, its label and a highlight in the grooves.
        "vinyl" => r#"<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="2.5"/><path d="M12 6.5a5.5 5.5 0 0 1 5.5 5.5"/>"#.into(),
        // An hourglass: time counting down.
        "hourglass" => r#"<path d="M6.5 3.5h11M6.5 20.5h11"/><path d="M8 3.5v2.2a4 4 0 0 0 1.6 3.2L12 10.8l2.4-1.9A4 4 0 0 0 16 5.7V3.5"/><path d="M8 20.5v-2.2a4 4 0 0 1 1.6-3.2L12 13.2l2.4 1.9a4 4 0 0 1 1.6 3.2v2.2"/>"#.into(),
        _ => return None,
    })
}

/// Serves `icons/<name>.svg` from the embedded set.
pub struct MandaraAssets;

impl AssetSource for MandaraAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        // Plugin artwork (monochrome masks, tinted like icons).
        if let Some(name) = path.strip_prefix("art/").and_then(|p| p.strip_suffix(".svg")) {
            let svg = crate::plugins::jannah::art::asset(name).or_else(|| crate::plugins::hadith::art::asset(name)).or_else(|| crate::plugins::quran::art::asset(name)).or_else(|| crate::plugins::main_menu::ornament::asset(name));
            return Ok(svg.map(|svg| Cow::Owned(svg.into_bytes())));
        }
        // Masked password characters (built once, shared).
        if path.starts_with("password-symbols/") {
            return Ok(mandara_core::password_symbols::Symbol::from_asset_path(path).map(|s| Cow::Borrowed(s.svg().as_bytes())));
        }
        // The wavy plates behind icons.
        if path.starts_with("shapes/") {
            return Ok(crate::components::shapes::svg(path).map(|svg| Cow::Borrowed(svg.as_bytes())));
        }
        // The Material You login avatar's shape and its morph steps.
        if path.starts_with("login-shapes/") {
            return Ok(mandara_core::avatar_shape::Step::from_asset_path(path).map(|s| Cow::Borrowed(s.svg().as_bytes())));
        }
        if let Some(name) = path.strip_prefix(SYMBOLS_DIR).and_then(|p| p.strip_suffix(".svg")) {
            return Ok(symbol_source(name).map(|svg| Cow::Owned(svg.into_bytes())));
        }
        let Some(name) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")) else {
            return Ok(None);
        };
        Ok(icon_body(name).map(|body| Cow::Owned(format!("{HEAD}{body}</svg>").into_bytes())))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        if path.trim_end_matches('/') == "icons" {
            Ok(ICON_NAMES.iter().map(|n| SharedString::from(format!("icons/{n}.svg"))).collect())
        } else {
            Ok(Vec::new())
        }
    }
}

/// Every icon name in the set (also used by tests).
pub const ICON_NAMES: &[&str] = &[
    "wifi-0", "wifi-1", "wifi-2", "wifi-3", "wifi-4", "wifi-off", "ethernet", "bluetooth", "bluetooth-off",
    "volume-high", "volume-low", "volume-mute", "volume-off", "mic", "mic-off", "power", "restart", "logout", "lock", "lock-open",
    "moon", "sun", "hibernate", "play", "pause", "next", "previous", "music", "cpu", "memory", "disk", "crescent",
    "calendar", "grid", "search", "bell", "coffee", "window", "sidebar", "headphones", "check", "chevron-right", "chevron-left",
    "chevron-down", "chevron-up", "refresh", "translate", "camera", "clipboard", "crop", "monitor", "trash", "timer", "pin", "pin-off", "close", "plus", "note", "quote",
    "list-check", "circle", "skip", "cloud", "cloud-sun", "cloud-moon", "rain", "snow", "fog", "bolt", "droplet", "wind",
    "sunset", "thermometer", "image", "minus", "maximize", "expand", "arrow", "highlighter", "step", "blur", "undo", "pointer", "pointer-shown", "pointer-hidden", "keyboard", "text-scan", "crosshair", "sliders", "equalizer", "globe",
    "eject", "usb", "box", "package", "gauge", "leaf", "download", "server", "terminal", "battery", "plug", "external", "github", "discord", "patreon", "rss", "folder",
    "stop", "heart", "pet-cat", "pet-dog", "pet-rabbit", "pet-fox", "alert", "zap",
    "eyedropper", "waves", "arrow-down", "arrow-up", "shield", "copy", "clock", "flame",
    "user", "user-plus", "key", "tiles", "eye", "eye-off", "pencil", "sparkles", "brush", "dice", "smile", "calculator", "coins", "ruler", "release-notes", "home", "phone", "palette",
    "git-branch", "workflow", "bug",
    "arch", "book", "books", "gamepad", "ship", "info",
    "hadith", "bookmark", "message", "messages", "radio",
    "sudoku", "game-2048", "jigsaw", "number-slide", "minesweeper", "flag", "mine", "redo", "eraser", "lightbulb",
    "clock-digital", "vinyl", "hourglass",
    "stash", "list", "layers",
    "window-min", "window-max", "window-restore", "window-close",
];

/// An icon element tinted with `color`.
pub fn icon(name: &'static str, size: f32, color: Color) -> impl IntoElement {
    svg().path(path(name)).size(px(size)).flex_none().text_color(color.hsla())
}

fn circle_points(center: (f32, f32), r: f32, from: f32, sweep: f32) -> impl Iterator<Item = (f32, f32)> {
    // ~4° per segment keeps arcs smooth at bar sizes.
    let steps = ((sweep.abs() / TAU) * 90.0).ceil().max(2.0) as usize;
    (0..=steps).map(move |i| {
        let a = from + sweep * i as f32 / steps as f32;
        (center.0 + r * a.cos(), center.1 + r * a.sin())
    })
}

pub(crate) fn stroke_arc(window: &mut Window, bounds: Bounds<Pixels>, width: f32, from: f32, sweep: f32, color: Color) {
    stroke_arc_as(window, bounds, width, from, sweep, color, false);
}

/// [`stroke_arc`], its ends `round` or cut straight.
fn stroke_arc_as(window: &mut Window, bounds: Bounds<Pixels>, width: f32, from: f32, sweep: f32, color: Color, round: bool) {
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let r = (size - width) / 2.0;
    let c = (f32::from(bounds.origin.x) + size / 2.0, f32::from(bounds.origin.y) + size / 2.0);
    paint_line(window, width, round, color, circle_points(c, r, from, sweep));
}

/// A line `width` thick through `points`.
fn paint_line(window: &mut Window, width: f32, round: bool, color: Color, points: impl Iterator<Item = (f32, f32)>) {
    let options = gpui::StrokeOptions::default().with_line_width(width).with_line_cap(if round { gpui::LineCap::Round } else { gpui::LineCap::Butt });
    let mut builder = PathBuilder::stroke(px(width)).with_style(gpui::PathStyle::Stroke(options));
    for (i, (x, y)) in points.enumerate() {
        let p = point(px(x), px(y));
        if i == 0 { builder.move_to(p) } else { builder.line_to(p) }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color.hsla());
    }
}

/// A circular progress ring: faint track plus a value arc from 12 o'clock,
/// in the progress design picked under Themes → Components
/// (`style.progress_design`).
pub fn ring(value: f32, diameter: f32, stroke: f32, color: Color, track: Color) -> impl IntoElement {
    ring_as(crate::style::progress_design(), value, diameter, stroke, color, track)
}

/// [`ring`] in `design`: Classic's track with the arc over it, Material's
/// arc and track with a gap between them, Wavy's arc as a wave,
/// Segmented's twelve steps, Dots' sixteen dots or Rail's fill over a
/// hairline ring ([`paint_ring`]).
pub fn ring_as(design: crate::components::ProgressDesign, value: f32, diameter: f32, stroke: f32, color: Color, track: Color) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint_ring(window, bounds, design, value, stroke, color, track))
        .size(px(diameter))
        .flex_none()
}

/// Paints a progress ring in `design` at `value` into `bounds`: a `stroke`
/// thick band, the value in `color` over the `track` colour. Every ring in
/// the shell paints through here, so each design draws the same wherever
/// it appears ([`crate::components::progress::ring_marks`]).
pub(crate) fn paint_ring(window: &mut Window, bounds: Bounds<Pixels>, design: crate::components::ProgressDesign, value: f32, stroke: f32, color: Color, track: Color) {
    use crate::components::progress::{ArcKind, RING_DOTS, RingMark, rail_ink, ring_marks, ring_swing, round_ends};
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let r = (size - stroke) / 2.0;
    let c = (f32::from(bounds.origin.x) + size / 2.0, f32::from(bounds.origin.y) + size / 2.0);
    // The wave swings inside the ring's own box, and its track keeps to the
    // middle of it.
    let swing = ring_swing(design, r, stroke);
    let inner = Bounds::new(point(bounds.origin.x + px(swing), bounds.origin.y + px(swing)), gpui::size(px(size - 2.0 * swing), px(size - 2.0 * swing)));
    let round = round_ends(design);
    // A dot is as wide as the stroke, never so wide that neighbours touch
    // on a small ring.
    let d = stroke.min(TAU * r / RING_DOTS as f32 * RING_DOT_ROOM);
    for mark in ring_marks(design, value, stroke / (r - swing).max(stroke)) {
        match mark {
            RingMark::Arc(arc) => match arc.kind {
                // (All the way round it has no ends: two would show where they meet.)
                ArcKind::Track => stroke_arc_as(window, inner, stroke, arc.from, arc.sweep, track, round && arc.sweep < TAU),
                ArcKind::Fill => stroke_arc_as(window, inner, stroke, arc.from, arc.sweep, color, round),
                ArcKind::Wave => stroke_wave(window, inner, stroke, swing, arc.from, arc.sweep, color),
                ArcKind::Hairline => hairline_ring(window, bounds, stroke, rail_ink(track)),
            },
            RingMark::Dot { angle, lit } => {
                let dot = Bounds::new(point(px(c.0 + r * angle.cos() - d / 2.0), px(c.1 + r * angle.sin() - d / 2.0)), gpui::size(px(d), px(d)));
                window.paint_subpixel_quad(gpui::fill(dot, if lit { color } else { track }.hsla()).corner_radii(px(d / 2.0)));
            }
        }
    }
}

/// A whole hairline ring on the mid line of a ring whose stroke is `band`
/// thick: one SDF quad's border, so it is round and smooth at any size.
fn hairline_ring(window: &mut Window, bounds: Bounds<Pixels>, band: f32, color: Color) {
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let width = crate::components::progress::rail(band);
    let inset = (band - width) / 2.0;
    let side = (size - 2.0 * inset).max(0.0);
    let ring = Bounds::new(point(bounds.origin.x + px(inset), bounds.origin.y + px(inset)), gpui::size(px(side), px(side)));
    window.paint_quad(gpui::quad(ring, gpui::Corners::all(px(side / 2.0)), gpui::transparent_black(), px(width), color.hsla(), gpui::BorderStyle::Solid));
}

/// The share of a ring dot's room along the ring it may fill.
const RING_DOT_ROOM: f32 = 0.62;

/// A wavy arc `width` thick: the mid line of a ring that fills `bounds`,
/// swinging `swing` either side of it.
fn stroke_wave(window: &mut Window, bounds: Bounds<Pixels>, width: f32, swing: f32, from: f32, sweep: f32, color: Color) {
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let r = (size - width) / 2.0;
    let c = (f32::from(bounds.origin.x) + size / 2.0, f32::from(bounds.origin.y) + size / 2.0);
    let waves = crate::components::progress::ring_waves(r, width);
    let steps = ((sweep.abs() / TAU) * waves * POINTS_PER_WAVE).ceil().max(2.0) as usize;
    let points = (0..=steps).map(|i| {
        let turned = sweep * i as f32 / steps as f32;
        let (a, rr) = (from + turned, r + swing * (waves * turned).sin());
        (c.0 + rr * a.cos(), c.1 + rr * a.sin())
    });
    paint_line(window, width, true, color, points);
}

/// Points along one wave of a wavy ring.
const POINTS_PER_WAVE: f32 = 12.0;

/// Horizontal battery filled with `ink` in proportion to `value`.
pub fn battery(value: f32, ink: impl Fn() -> Color + 'static, outline: Color, breath: Option<Duration>) -> impl IntoElement {
    let value = value.clamp(0.0, 1.0);
    let fill = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut gpui::App| {
        let radius = px(crate::style::radius(1.8)).min(bounds.size.height / 2.0).min(bounds.size.width / 2.0);
        window.paint_quad(gpui::fill(bounds, ink().hsla()).corner_radii(radius));
        true
    };
    div()
        .flex()
        .items_center()
        .flex_none()
        .child(
            div()
                .w(px(19.0))
                .h(px(10.0))
                .rounded(px(crate::style::radius(3.0)))
                .bg(outline.with_alpha(outline.alpha() * 0.35).hsla())
                .p(px(1.5))
                .child(breathing(fill, breath).h_full().w(px(16.0 * value.max(0.1)))),
        )
        .child(div().ml(px(1.0)).w(px(1.5)).h(px(4.0)).rounded_r(px(crate::style::radius(1.0))).bg(outline.hsla()))
}

/// The bundled icon `name` in an `ink` that may change on its own.
pub fn breathing_icon(name: &'static str, size: f32, ink: impl Fn() -> Color + 'static, breath: Option<Duration>) -> impl IntoElement {
    let path = path(name);
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App| {
        let _ = window.paint_svg(bounds, path.clone(), None, gpui::TransformationMatrix::unit(), ink().hsla(), cx);
        true
    };
    breathing(paint, breath).size(px(size)).flex_none()
}

/// Paints once, or again `every` so often without drawing anything around it.
fn breathing(paint: impl Fn(Bounds<Pixels>, &mut Window, &mut gpui::App) -> bool + 'static, every: Option<Duration>) -> gpui::Canvas<()> {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| match every {
        Some(every) => window.paint_live(bounds, every, Rc::new(paint), cx),
        None => {
            paint(bounds, window, cx);
        }
    })
}

/// A tiny filled dot.
pub fn dot(color: Color, diameter: f32) -> impl IntoElement {
    div().size(px(diameter)).rounded_full().bg(color.hsla()).flex_none()
}

/// The spec that draws Mandara's full-colour logo (the launcher button's
/// default).
pub const BRAND_SPEC: &str = "mandara";

/// Renders a user-chosen icon spec: a bundled Mandara icon name, `distro`
/// (the os-release logo), an icon-theme name, or an image path. Symbolic
/// SVGs tint with `tint`; colour images render as they are. `mandara` is
/// Mandara's own logo, in colour.
pub fn any_icon(spec: &str, size: f32, tint: Color) -> gpui::AnyElement {
    any_icon_at(spec, size, size, tint)
}

/// An app's own icon, in colour, whether or not the app is installed.
pub fn partner_icon(app: &crate::launcher_art::PartnerApp, size: f32) -> gpui::AnyElement {
    embedded(app.path, size, size)
}

/// Artwork embedded in Mandara ([`crate::launcher_art`]).
fn embedded(path: &str, size: f32, decode_size: f32) -> gpui::AnyElement {
    use gpui::{ObjectFit, StyledImage as _, img};
    div().size(px(size)).flex_none().child(img(crate::icon_raster::source(std::path::Path::new(path), decode_size.max(size))).size_full().object_fit(ObjectFit::Contain)).into_any_element()
}

/// [`any_icon`] drawn at `size` from a bitmap decoded for `decode_size`:
/// an icon that grows or shrinks in an animation passes its final size, so
/// it never waits on a decode per frame.
pub fn any_icon_at(spec: &str, size: f32, decode_size: f32, tint: Color) -> gpui::AnyElement {
    use gpui::{ObjectFit, StyledImage as _, img};
    let spec = spec.trim();
    let bundled = if spec == BRAND_SPEC { Some(crate::launcher_art::PHOENIX_PATH) } else { crate::launcher_art::find(spec).map(|icon| icon.path) };
    // An app icon Mandara carries, by its path: the dock's install tile.
    let bundled = bundled.or_else(|| crate::launcher_art::PARTNER_APPS.iter().map(|app| app.path).find(|path| *path == spec));
    if let Some(path) = bundled {
        return embedded(path, size, decode_size);
    }
    if let Some(name) = ICON_NAMES.iter().find(|n| **n == spec) {
        return icon(name, size, tint).into_any_element();
    }
    let name = if spec == "distro" { crate::icon_theme::distro_logo().unwrap_or_else(|| "start-here".into()) } else { spec.to_string() };
    let resolved = if name.starts_with('~') || name.starts_with('/') {
        // Cached lookup (no per-render `stat`).
        let path = mandara_config::paths::expand_tilde(&name);
        crate::icon_theme::resolve(&path.to_string_lossy(), None, false)
            .map(|r| crate::icon_theme::ResolvedIcon { symbolic: r.path.to_string_lossy().contains("-symbolic"), ..r })
    } else {
        crate::icon_theme::resolve(&name, None, false)
    };
    match resolved {
        Some(r) if r.symbolic => svg().external_path(r.path.to_string_lossy().to_string()).size(px(size)).flex_none().text_color(tint.hsla()).into_any_element(),
        Some(r) if crate::icon_raster::handles(&r.path) => {
            div().size(px(size)).flex_none().child(img(crate::icon_raster::source(&r.path, decode_size.max(size))).size_full().object_fit(ObjectFit::Contain)).into_any_element()
        }
        Some(r) => div().size(px(size)).flex_none().child(img(r.path).size_full().object_fit(ObjectFit::Contain)).into_any_element(),
        None => icon("grid", size, tint).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_valid_svg() {
        for name in ICON_NAMES {
            let bytes = MandaraAssets.load(&format!("icons/{name}.svg")).unwrap().unwrap_or_else(|| panic!("{name} missing"));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg") && text.ends_with("</svg>"), "{name}");
            // Parse with the same usvg version GPUI renders with.
            let tree = usvg::Tree::from_data(&bytes, &usvg::Options::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(tree.root().has_children(), "{name} renders nothing");
        }
        assert!(MandaraAssets.load("icons/nope.svg").unwrap().is_none());
        assert!(MandaraAssets.load("other/x.png").unwrap().is_none());
        assert_eq!(MandaraAssets.list("icons").unwrap().len(), ICON_NAMES.len());
    }
}
