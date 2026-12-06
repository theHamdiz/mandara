//! Reading-direction helpers for CPUI, mirroring Mandara's `bidi.rs` vocabulary.
//!
//! CPUI 0.1 has shaping and bidi text but no RTL layout direction, so the
//! framework-facing part is small: call sites declare children in reading
//! order and use the `*_start`/`*_end` helpers instead of left/right.

use cpui::{Align, Style};

const RTL_RANGES: [std::ops::RangeInclusive<u32>; 3] = [0x0590..=0x08FF, 0xFB1D..=0xFDFF, 0xFE70..=0xFEFF];

pub fn is_rtl_char(c: char) -> bool {
    RTL_RANGES.iter().any(|range| range.contains(&(c as u32)))
}

/// Whether `text` reads right to left, falling back to the UI language.
pub fn text_is_rtl(text: &str, rtl: bool) -> bool {
    text.chars().find(|c| c.is_alphabetic()).map_or(rtl, is_rtl_char)
}

pub fn dir_icon(name: &'static str, rtl: bool) -> &'static str {
    if !rtl {
        return name;
    }
    match name {
        "chevron-right" => "chevron-left",
        "chevron-left" => "chevron-right",
        other => other,
    }
}

const LRI: char = '\u{2066}';
const PDI: char = '\u{2069}';

/// Keeps a number, path or command left to right inside an RTL sentence.
pub fn ltr_isolate(text: &str, rtl: bool) -> String {
    if rtl { format!("{LRI}{text}{PDI}") } else { text.to_string() }
}

/// A row in reading order: RTL call sites reverse the child declarations.
pub fn row_style(rtl: bool) -> Style {
    Style::row().when(rtl, |style| style.justify_end())
}

/// A row that stays left to right in every language (times, key chords).
pub fn ltr_row_style() -> Style {
    Style::row()
}

pub fn text_start(rtl: bool) -> Align {
    if rtl { Align::End } else { Align::Start }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_and_isolates_follow_the_direction() {
        assert_eq!(dir_icon("chevron-right", true), "chevron-left");
        assert_eq!(dir_icon("chevron-left", true), "chevron-right");
        assert_eq!(dir_icon("check", true), "check");
        assert_eq!(dir_icon("chevron-right", false), "chevron-right");
        assert_eq!(ltr_isolate("30 px", true), "\u{2066}30 px\u{2069}");
        assert_eq!(ltr_isolate("30 px", false), "30 px");
    }

    #[test]
    fn text_direction_uses_the_first_letter() {
        assert!(text_is_rtl("مرحبا world", true));
        assert!(!text_is_rtl("~/Downloads/وثائق", true));
        assert!(text_is_rtl("مرحبا world", false));
    }

    #[test]
    fn row_and_alignment_reflect_reading_order() {
        assert_eq!(row_style(true).main, Align::End);
        assert_eq!(row_style(false).main, Align::Start);
        assert_eq!(ltr_row_style().main, Align::Start);
        assert_eq!(text_start(true), Align::End);
    }
}
