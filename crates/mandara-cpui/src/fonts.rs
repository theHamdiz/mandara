//! System fonts for the CPU-rendered shell.
//!
//! CPUI already resolves `FontSpec::Name` through fontconfig on Linux. We
//! additionally look the CJK face up by path so a missing family still falls
//! back to a known installed file instead of silently losing Han glyphs.

use std::path::PathBuf;

use cpui::{FontSet, FontSpec};

/// System faces that cover the Latin, Arabic and Han text exercised by the
/// shell's localized surfaces. Use the Taiwan Traditional-Chinese face for
/// Han glyphs rather than falling back to Simplified-Chinese forms.
const UI_FAMILIES: [&str; 3] = ["Noto Sans", "Noto Sans Arabic", "Noto Sans CJK TC"];
/// CPUI uses this to pick the Han glyph forms on Linux.
const CJK_LANGUAGE: &str = "zh-Hant";

fn fontconfig_path(family: &str) -> Option<PathBuf> {
    let fc = fontconfig::Fontconfig::new()?;
    fc.find(family, None).ok().map(|font| font.path)
}

/// The interface font list, resolved to host-readable files before the sandbox
/// hides the user's font configuration.
pub fn font_set() -> FontSet {
    let mut fonts = FontSet::default();
    for family in UI_FAMILIES {
        if let Some(path) = fontconfig_path(family) {
            fonts.ui.push(FontSpec::Path(path));
        }
    }
    fonts.cjk_language = Some(CJK_LANGUAGE.into());
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_set_marks_the_traditional_chinese_fallback_language() {
        let fonts = font_set();
        assert_eq!(fonts.cjk_language.as_deref(), Some(CJK_LANGUAGE));
    }
}
