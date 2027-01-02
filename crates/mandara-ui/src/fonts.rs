//! Font resolution with graceful fallbacks, plus shared font features.

use std::sync::Arc;

use gpui::{App, FontFeatures, Global, SharedString};
use mandara_config::TypographyConfig;
use mandara_config::language::{M3_DISPLAY_FONT, M3_FONT};

/// Resolved font families (configured family if installed, else a fallback).
#[derive(Clone, Debug)]
pub struct Fonts {
    pub ui: SharedString,
    pub display: SharedString,
    pub arabic: SharedString,
    pub mono: SharedString,
    /// Installed user-configured fallback families (`typography.fallback_fonts`),
    /// in priority order.
    pub fallbacks: Vec<String>,
    /// Per-surface families (`typography.*_font`, else the UI font; the
    /// widgets font falls back to the display face).
    pub bar: SharedString,
    pub panels: SharedString,
    pub studio: SharedString,
    pub widgets: SharedString,
    /// Qur'anic Naskh for scripture (Jannah): Amiri Quran when installed,
    /// else Amiri, Noto Naskh Arabic, else the Arabic face.
    pub scripture: SharedString,
    /// Naskh for hadith (the Hadith plugin): Amiri when installed, else
    /// Amiri Quran, Noto Naskh Arabic, else the Arabic face.
    pub hadith: SharedString,
    /// An installed colour emoji family, for text made only of emoji (the
    /// fallback chain would pick a text font's flat symbol first).
    pub emoji: Option<SharedString>,
}

impl Global for Fonts {}

/// Colour emoji families, best first.
pub const EMOJI_FAMILIES: &[&str] = &["Noto Color Emoji", "Twemoji", "Twitter Color Emoji", "JoyPixels", "Apple Color Emoji", "Segoe UI Emoji", "EmojiOne Color"];

/// Whether `text` is only emoji (pictographs with their joiners,
/// presentation selectors, skin tones and spaces): drawn in
/// [`Fonts::emoji`]. Mixed text keeps the normal fallback.
pub fn emoji_only(text: &str) -> bool {
    let mut any = false;
    for c in text.chars() {
        match c as u32 {
            0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF => any = true,
            // ZWJ, variation selectors, skin tones, keycap, tags, spaces.
            0x200D | 0xFE0E | 0xFE0F | 0x20E3 | 0xE0020..=0xE007F | 0x20 => {}
            _ => return false,
        }
    }
    any
}

fn pick(installed: &[String], wanted: &str, fallbacks: &[&str]) -> SharedString {
    std::iter::once(wanted)
        .chain(fallbacks.iter().copied())
        .find(|name| installed.iter().any(|f| f.eq_ignore_ascii_case(name)))
        .or_else(|| installed.iter().map(String::as_str).find(|name| !never_picked(name)))
        .unwrap_or(wanted)
        .to_string()
        .into()
}

/// The family interface text is drawn in: `wanted` when installed, else the
/// first installed one of the usual interface fonts.
pub fn ui_family(installed: &[String], wanted: &str) -> SharedString {
    pick(installed, wanted, &["Inter", "Inter Display", "Cantarell", "Noto Sans", "DejaVu Sans"])
}

/// Resolve a display face for a preview without changing global font fallbacks.
pub fn display_family(installed: &[String], wanted: &str) -> SharedString {
    pick(installed, wanted, &["Alexandria", "Inter Display", "Inter", "Noto Sans", "DejaVu Sans"])
}

/// Arabic-capable families, best first, after the configured Arabic font.
/// Each must cover the whole Arabic block with real joining (GSUB
/// `init`/`medi`/`fina`); weights a family lacks are matched to its nearest
/// weight instead of escaping to an unrelated face (e.g. a decorative Kufi
/// that happens to ship a SemiBold).
pub const ARABIC_FALLBACKS: &[&str] = &[
    "Alexandria",
    "Noto Sans Arabic",
    "Noto Sans Arabic UI",
    "Noto Naskh Arabic",
    "Noto Kufi Arabic",
];

/// Other Arabic families a system may have, best first: one of them stands
/// in where none of [`ARABIC_FALLBACKS`] is installed.
const OTHER_ARABIC: &[&str] = &[
    "IBM Plex Sans Arabic",
    "Vazirmatn",
    "Readex Pro",
    "Tajawal",
    "Almarai",
    "DejaVu Sans",
    "Amiri",
];

/// Whether only you may choose the font `name`, never Mandara.
fn never_picked(name: &str) -> bool {
    gpui_wgpu::NEVER_FALLBACK.iter().any(|never| never.eq_ignore_ascii_case(name))
}

/// The Arabic face: `wanted` when installed, else the first Arabic font the
/// system has.
fn arabic_family(installed: &[String], wanted: &str) -> SharedString {
    pick(installed, wanted, &[ARABIC_FALLBACKS, OTHER_ARABIC].concat())
}

/// The fallback chain for glyphs a primary font lacks: the configured Arabic
/// font, then [`ARABIC_FALLBACKS`], keeping installed families only. When
/// that leaves none, the first installed one of [`OTHER_ARABIC`].
pub fn fallback_chain(arabic: &str, installed: &[String]) -> Vec<String> {
    let find = |name: &str| installed.iter().find(|f| f.eq_ignore_ascii_case(name));
    let mut chain: Vec<String> = Vec::new();
    for family in std::iter::once(arabic).chain(ARABIC_FALLBACKS.iter().copied()).filter_map(find) {
        if !chain.contains(family) {
            chain.push(family.clone());
        }
    }
    if chain.is_empty() {
        chain.extend(OTHER_ARABIC.iter().copied().find_map(find).cloned());
    }
    chain
}

/// Faces for the interface language's script, best first, tried after the
/// Arabic chain. Without them cosmic-text's own fallback takes a face only
/// at the exact weight asked for, so semibold Korean or Japanese escaped to
/// whatever installed face has a 600 (Noto Serif CJK), and Han characters
/// took the system locale's glyph forms (Simplified Chinese in a Japanese
/// interface). In the chain each family is asked for its nearest weight.
pub fn script_families(lang: mandara_i18n::Lang) -> &'static [&'static str] {
    use mandara_i18n::Lang;
    match lang {
        Lang::Ko => &["Noto Sans CJK KR", "Noto Sans KR", "Source Han Sans KR", "Source Han Sans K", "NanumGothic", "UnDotum"],
        Lang::Ja => &["Noto Sans CJK JP", "Noto Sans JP", "Source Han Sans JP", "Source Han Sans", "IPAexGothic", "IPAGothic"],
        Lang::Zh => &["Noto Sans CJK SC", "Noto Sans SC", "Source Han Sans SC", "Source Han Sans CN", "WenQuanYi Micro Hei", "WenQuanYi Zen Hei"],
        Lang::Hi | Lang::Mr => &["Noto Sans Devanagari", "Noto Sans Devanagari UI", "Lohit Devanagari"],
        Lang::Bn => &["Noto Sans Bengali", "Noto Sans Bengali UI", "Hind Siliguri", "Lohit Bengali"],
        Lang::Te => &["Noto Sans Telugu", "Noto Sans Telugu UI", "Lohit Telugu"],
        _ => &[],
    }
}

/// The process-wide fallback chain for an interface in `lang`: the Arabic
/// chain ([`fallback_chain`]), then any installed user-configured
/// `extra_fallbacks` (in order), then the language's script faces
/// ([`script_families`]). Installed families only, each once. The chain is
/// consulted by coverage, so the Arabic faces never draw Hangul and the CJK
/// faces never draw Arabic.
///
/// Persian and Urdu read in the Arabic font: Alexandria and the Noto
/// Arabic faces cover their letters (پ چ ژ گ ک ی, ٹ ڈ ڑ ں ے ھ ۃ) and the
/// Extended Arabic-Indic digits. Noto Nastaliq Urdu can't join the chain:
/// the text system loads only faces with a Latin `m` (it measures with it),
/// and Nastaliq's 1.9 em ascent would push every mixed row's baseline down.
pub fn language_chain(
    lang: mandara_i18n::Lang,
    arabic: &str,
    extra_fallbacks: &[String],
    installed: &[String],
) -> Vec<String> {
    language_chain_parts(lang, arabic, extra_fallbacks, installed).0
}

/// Same as [`language_chain`], also returning how many leading entries belong
/// to the Arabic fallback chain so renderers keep Arabic-chain membership
/// separate from user `extra_fallbacks` and automatic script fallbacks.
pub fn language_chain_parts(
    lang: mandara_i18n::Lang,
    arabic: &str,
    extra_fallbacks: &[String],
    installed: &[String],
) -> (Vec<String>, usize) {
    let find = |name: &str| {
        let name = name.trim();
        (!name.is_empty())
            .then(|| installed.iter().find(|f| f.eq_ignore_ascii_case(name)).cloned())
            .flatten()
    };
    let mut chain = fallback_chain(arabic, installed);
    let arabic_len = chain.len();
    for family in extra_fallbacks.iter().filter_map(|n| find(n)) {
        if !chain.contains(&family) {
            chain.push(family);
        }
    }
    for family in script_families(lang).iter().filter_map(|n| find(n)) {
        if !chain.contains(&family) {
            chain.push(family);
        }
    }
    (chain, arabic_len)
}

/// Resolves user-configured `extra_fallbacks` to installed canonical family
/// names, preserving priority order and dropping empty/uninstalled/duplicate
/// entries.
pub fn resolved_fallbacks(extra_fallbacks: &[String], installed: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in extra_fallbacks {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(found) = installed.iter().find(|f| f.eq_ignore_ascii_case(name))
            && !out.contains(found)
        {
            out.push(found.clone());
        }
    }
    out
}

/// Installs the fallback chain for `lang` with the Arabic-chain prefix kept
/// distinct from user `extra_fallbacks` and automatic script fallbacks.
fn install_fallbacks(lang: mandara_i18n::Lang, arabic: &str, extra_fallbacks: &[String], installed: &[String]) {
    let (chain, arabic_len) = language_chain_parts(lang, arabic, extra_fallbacks, installed);
    gpui_wgpu::set_default_font_fallbacks_with_arabic_len(chain, arabic_len);
}

/// Installs the fallback chain for the current interface language. Called
/// when fonts are resolved and again when the language or fallback fonts change.
pub fn sync_fallbacks(arabic: &str, extra_fallbacks: &[String], cx: &App) {
    install_fallbacks(
        mandara_i18n::language(),
        arabic,
        extra_fallbacks,
        &cx.text_system().all_font_names(),
    );
}

/// Whether `text` has the Qur'an's pause signs (`ۖ` to `ۜ`): the fonts set
/// them high above the letters, so its lines need more room.
pub fn has_pause_signs(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{06D6}'..='\u{06DC}'))
}

/// Scripture faces, best first: Studio downloads the two Amiri families
/// on demand (Maintenance → Fonts); until then a Naskh, then the Arabic
/// face, sets the verses.
pub const SCRIPTURE_FAMILIES: &[&str] = &["Amiri Quran", "Amiri", "Noto Naskh Arabic"];

/// The first installed [`SCRIPTURE_FAMILIES`] face, else `arabic`.
pub fn pick_scripture(installed: &[String], arabic: &SharedString) -> SharedString {
    SCRIPTURE_FAMILIES.iter().find_map(|name| installed.iter().find(|f| f.eq_ignore_ascii_case(name))).map(|f| SharedString::from(f.clone())).unwrap_or_else(|| arabic.clone())
}

/// Hadith faces, best first (the same downloads as scripture).
pub const HADITH_FAMILIES: &[&str] = &["Amiri", "Amiri Quran", "Noto Naskh Arabic"];

/// The first installed [`HADITH_FAMILIES`] face, else `arabic`.
pub fn pick_hadith(installed: &[String], arabic: &SharedString) -> SharedString {
    HADITH_FAMILIES.iter().find_map(|name| installed.iter().find(|f| f.eq_ignore_ascii_case(name))).map(|f| SharedString::from(f.clone())).unwrap_or_else(|| arabic.clone())
}

/// Monospace families tried after the configured one, best first. GPUI
/// resolves fonts by family *name*, so a generic `monospace` never matches:
/// without one of these the code would fall back to the UI's sans font.
///
/// Prefer other Nerd Font monospace faces when CaskaydiaCove is missing, then
/// Cascadia / JetBrains, so icons and code keep a close substitute until
/// Maintenance downloads the Mandara default.
pub const MONO_FALLBACKS: &[&str] = &[
    "CaskaydiaCove Nerd Font Mono",
    "CaskaydiaCove Nerd Font",
    "CaskaydiaCove NF",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono Nerd Font",
    "MesloLGS Nerd Font Mono",
    "MesloLGM Nerd Font Mono",
    "SauceCodePro Nerd Font Mono",
    "FiraCode Nerd Font Mono",
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Fira Code",
    "Source Code Pro",
    "Hack",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Adwaita Mono",
];

/// The configured monospace family when installed, else the first
/// installed [`MONO_FALLBACKS`] family, else any installed family whose
/// faces are fixed-pitch (`fixed_pitch`, asked only then).
fn pick_mono(installed: &[String], wanted: &str, fixed_pitch: impl FnOnce() -> Option<String>) -> SharedString {
    let has = |name: &str| installed.iter().find(|f| f.eq_ignore_ascii_case(name));
    if let Some(found) = std::iter::once(wanted).chain(MONO_FALLBACKS.iter().copied()).find_map(has) {
        return found.clone().into();
    }
    fixed_pitch().unwrap_or_else(|| wanted.to_string()).into()
}

/// The first fixed-pitch family among the system's fonts (scans the font
/// database: only used when no known monospace family is installed).
fn system_fixed_pitch_family() -> Option<String> {
    let mut db = fontdb::Database::new();
    mandara_services::system_fonts::load(&mut db);
    let mut families: Vec<String> = db.faces().filter(|f| f.monospaced).filter_map(|f| f.families.first().map(|(name, _)| name.clone())).collect();
    families.sort();
    families.into_iter().next()
}

/// Google Sans Flex (SIL Open Font License 1.1, `assets/fonts/OFL.txt`):
/// Latin letters, rounded, weights 400 to 700.
static M3_FACE: &[u8] = include_bytes!("../assets/fonts/GoogleSansFlex.ttf");
/// Its display cut: one wide, heavy weight, drawn a tenth smaller so that a
/// line takes the room it takes in other faces.
static M3_DISPLAY_FACE: &[u8] = include_bytes!("../assets/fonts/GoogleSansFlexDisplay.ttf");
/// The typefaces that come with Mandara.
const BUNDLED: [(&str, &[u8]); 2] = [(M3_FONT, M3_FACE), (M3_DISPLAY_FONT, M3_DISPLAY_FACE)];

/// The bundled typeface called `family`.
pub(crate) fn bundled(family: &str) -> Option<&'static [u8]> {
    BUNDLED.into_iter().find(|(name, _)| *name == family).map(|(_, face)| face)
}

/// Whether `cfg` names `bundled` and the system hasn't got it.
fn wants(bundled: &str, cfg: &TypographyConfig, installed: &[String]) -> bool {
    let is = |family: &str| family.trim().eq_ignore_ascii_case(bundled);
    [&cfg.ui_font, &cfg.display_font, &cfg.bar_font, &cfg.panels_font, &cfg.studio_font, &cfg.widgets_font].into_iter().any(|f| is(f)) && !installed.iter().any(|f| is(f))
}

impl Fonts {
    /// Resolves the configured families and installs the process-wide
    /// fallback chain, so Arabic in any font (Inter, JetBrains Mono, …) and
    /// at any weight renders in an Arabic face.
    pub fn resolve(cfg: &TypographyConfig, cx: &App) -> Self {
        let mut installed = cx.text_system().all_font_names();
        for (name, face) in BUNDLED {
            if !wants(name, cfg, &installed) {
                continue;
            }
            match cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(face)]) {
                Ok(()) => installed.push(name.into()),
                Err(e) => tracing::warn!("{name}: {e:#}"),
            }
        }
        Self::resolve_from_installed(cfg, &installed)
    }

    fn resolve_from_installed(cfg: &TypographyConfig, installed: &[String]) -> Self {
        install_fallbacks(mandara_i18n::language(), &cfg.arabic_font, &cfg.fallback_fonts, installed);
        let ui = ui_family(installed, &cfg.ui_font);
        let surface = |family: &str| if family.trim().is_empty() { ui.clone() } else { ui_family(installed, family.trim()) };
        let display = display_family(installed, &cfg.display_font);
        let arabic = arabic_family(installed, &cfg.arabic_font);
        let fallbacks = resolved_fallbacks(&cfg.fallback_fonts, installed);
        Self {
            bar: surface(&cfg.bar_font),
            panels: surface(&cfg.panels_font),
            studio: surface(&cfg.studio_font),
            // Desktop widgets were designed in the display face: it is
            // theirs until a widgets font is chosen.
            widgets: if cfg.widgets_font.trim().is_empty() { display.clone() } else { ui_family(installed, cfg.widgets_font.trim()) },
            ui: ui.clone(),
            display,
            scripture: pick_scripture(installed, &arabic),
            hadith: pick_hadith(installed, &arabic),
            arabic,
            mono: pick_mono(installed, &cfg.mono_font, system_fixed_pitch_family),
            fallbacks,
            emoji: EMOJI_FAMILIES.iter().find(|name| installed.iter().any(|f| f.eq_ignore_ascii_case(name))).map(|f| SharedString::from(*f)),
        }
    }
}

pub fn fonts(cx: &App) -> Fonts {
    cx.global::<Fonts>().clone()
}

/// OpenType `tnum`: tabular figures so clocks and counters never jitter.
pub fn tabular_nums() -> FontFeatures {
    static FEATURES: std::sync::LazyLock<FontFeatures> = std::sync::LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    FEATURES.clone()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::{FontRun, FontWeight, PlatformTextSystem, px};
    use gpui_wgpu::CosmicTextSystem;

    #[test]
    fn unavailable_preview_fonts_resolve_to_an_installed_face_without_global_changes() {
        let installed = vec!["Cairo".into(), "Inter".into()];
        assert_eq!(display_family(&installed, "Bangers").as_ref(), "Inter");
        assert_eq!(display_family(&installed, "Cairo").as_ref(), "Cairo", "a font you picked");
        assert_eq!(display_family(&["Liberation Sans".into()], "Missing").as_ref(), "Liberation Sans");
    }

    /// Section headings and nav rows that rendered in Reem Kufi at 600.
    const ARABIC_SAMPLE: &str = "الساعة المظهر والإحساس سطح المكتب";
    const SAMPLE_PX: f32 = 16.0;
    /// Every weight the UI uses for text.
    const WEIGHTS: [FontWeight; 5] =
        [FontWeight::LIGHT, FontWeight::NORMAL, FontWeight::MEDIUM, FontWeight::SEMIBOLD, FontWeight::BOLD];
    /// The word space the renderer guarantees in Arabic fallback text
    /// (`FALLBACK_MIN_WORD_SPACE_EM` in the vendored text system), less a
    /// rounding margin.
    const MIN_ARABIC_SPACE_EM: f32 = 0.33;
    /// Arabic joining forms: without them letters render isolated.
    const JOINING: [&str; 3] = ["init", "medi", "fina"];

    /// The process-wide chain is shared by every test here: each one holds
    /// this lock from setting it until its last layout.
    static CHAIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock_chain() -> std::sync::MutexGuard<'static, ()> {
        CHAIN_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn system_with_chain() -> Option<(std::sync::MutexGuard<'static, ()>, CosmicTextSystem, Vec<String>)> {
        let lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        let installed = system.all_font_names();
        let chain = fallback_chain("Alexandria", &installed);
        if chain.is_empty() {
            eprintln!("no Arabic-capable family installed; skipping");
            return None;
        }
        gpui_wgpu::set_default_font_fallbacks(chain.clone());
        Some((lock, system, chain))
    }

    /// [`system_with_chain`] for a test whose expectations rest on `faces`.
    pub(crate) fn system_with_faces(faces: &[&str]) -> Option<(std::sync::MutexGuard<'static, ()>, CosmicTextSystem, Vec<String>)> {
        system_with_chain().filter(|(_, system, _)| installed_all(system, faces))
    }

    fn installed_all(system: &CosmicTextSystem, faces: &[&str]) -> bool {
        let installed = system.all_font_names();
        let missing = faces.iter().find(|face| !installed.iter().any(|f| f == *face));
        if let Some(face) = missing {
            eprintln!("{face} not installed; skipping");
        }
        missing.is_none()
    }

    /// Lays out the sample in `family` at `weight`; returns the faces
    /// (family, weight, GSUB features) its Arabic glyphs draw with.
    fn arabic_faces(system: &CosmicTextSystem, family: &str, weight: FontWeight) -> Vec<(String, u16, Vec<String>)> {
        let font = gpui::Font { weight, ..gpui::font(family.to_string()) };
        let id = system.font_id(&font).expect("font resolves");
        let layout = system.layout_line(ARABIC_SAMPLE, px(SAMPLE_PX), &[FontRun { len: ARABIC_SAMPLE.len(), font_id: id }]);
        let mut faces = Vec::new();
        for run in &layout.runs {
            assert!(run.glyphs.iter().all(|g| g.id.0 != 0), "{family} {weight:?}: .notdef glyph");
            let arabic = run.glyphs.iter().any(|g| !ARABIC_SAMPLE[g.index..].starts_with(' '));
            if arabic {
                faces.push(system.face_summary(run.font_id).expect("face"));
            }
        }
        faces
    }

    #[test]
    fn mono_resolves_to_an_installed_monospace_family() {
        let installed: Vec<String> = ["Inter", "DejaVu Sans Mono", "Noto Sans Mono"].iter().map(|s| s.to_string()).collect();
        // The configured family wins when installed (any case).
        assert_eq!(pick_mono(&installed, "dejavu sans mono", || None).as_ref(), "DejaVu Sans Mono");
        // A missing CaskaydiaCove falls to another Nerd Font when present.
        let with_nerd: Vec<String> = ["Inter", "JetBrainsMono Nerd Font Mono"].iter().map(|s| (*s).to_string()).collect();
        assert_eq!(pick_mono(&with_nerd, "CaskaydiaCove Nerd Font Mono", || panic!("not needed")).as_ref(), "JetBrainsMono Nerd Font Mono");
        // Else an installed monospace family, never a name GPUI can't load
        // (which would draw the sans UI font).
        assert_eq!(pick_mono(&installed, "CaskaydiaCove Nerd Font Mono", || panic!("not needed")).as_ref(), "Noto Sans Mono");
        let bare: Vec<String> = vec!["Inter".into()];
        assert_eq!(pick_mono(&bare, "CaskaydiaCove Nerd Font Mono", || Some("Terminus".into())).as_ref(), "Terminus");
        assert_eq!(pick_mono(&bare, "CaskaydiaCove Nerd Font Mono", || None).as_ref(), "CaskaydiaCove Nerd Font Mono");
    }

    #[test]
    fn arabic_in_a_latin_font_uses_the_arabic_chain_at_every_weight() {
        let Some((_chain_lock, system, chain)) = system_with_chain() else { return };
        for family in ["Inter", "JetBrains Mono"] {
            if !system.all_font_names().iter().any(|f| f == family) {
                continue;
            }
            for weight in WEIGHTS {
                let faces = arabic_faces(&system, family, weight);
                assert!(!faces.is_empty(), "{family} {weight:?}: no Arabic runs");
                for (face, _, substitutions) in faces {
                    assert_eq!(face, chain[0], "{family} {weight:?}: Arabic escaped to {face}");
                    for feature in JOINING {
                        assert!(substitutions.iter().any(|s| s == feature), "{face} lacks GSUB {feature}");
                    }
                }
            }
        }
    }

    /// #323: GPUI's line wrapper measures `、` `，` `。` one character at a
    /// time. They are script `Common` and Inter lacks them; cosmic-text's own
    /// fallback then tried every face in the database (mapping each file for
    /// good) until Noto Sans Mongolian. The common fallback now ends with the
    /// CJK faces, so a CJK face draws them after a handful of files.
    #[test]
    fn cjk_punctuation_alone_maps_a_handful_of_font_files() {
        let Some((_chain_lock, system, _)) = system_with_chain() else { return };
        let installed = system.all_font_names();
        if !installed.iter().any(|f| f == "Inter") || !installed.iter().any(|f| f.starts_with("Noto Sans CJK")) {
            eprintln!("Inter or Noto Sans CJK not installed; skipping");
            return;
        }
        let id = system.font_id(&gpui::font("Inter")).expect("font");
        // The primary face and the Arabic chain load with the first line.
        system.layout_line("m", px(SAMPLE_PX), &[FontRun { len: 1, font_id: id }]);
        let before = system.mapped_font_files();
        for mark in ["、", "，", "。"] {
            let layout = system.layout_line(mark, px(SAMPLE_PX), &[FontRun { len: mark.len(), font_id: id }]);
            let run = layout.runs.first().expect("a run");
            assert!(run.glyphs.iter().all(|g| g.id.0 != 0), "{mark}: .notdef glyph");
            let (face, _, _) = system.face_summary(run.font_id).expect("face");
            assert!(face.starts_with("Noto Sans CJK"), "{mark} drawn by {face}");
        }
        let mapped = system.mapped_font_files() - before;
        // cosmic-text's common list (at most nine families) plus one CJK collection.
        assert!(mapped <= 10, "{mapped} font files mapped for three punctuation marks");
    }

    #[test]
    fn variable_faces_draw_at_the_requested_weight() {
        let Some((_chain_lock, system, _)) = system_with_chain() else { return };
        let variable = "Alexandria";
        if !system.all_font_names().iter().any(|n| n == variable) {
            return;
        }
        for weight in WEIGHTS {
            for (face, drawn, _) in arabic_faces(&system, variable, weight) {
                // Static families snap to their nearest weight; variable ones are exact.
                if face == "Alexandria" {
                    assert_eq!(drawn, weight.0 as u16, "{face} drawn at {drawn} for {weight:?}");
                }
            }
        }
    }

    #[test]
    fn punctuation_inside_arabic_keeps_its_place() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        // RTL: the colon sits left of "مجدول" (its logical predecessor) and
        // right of "التبديل", never past either end of the line.
        let text = "مجدول: التبديل";
        let id = system.font_id(&gpui::font("Inter")).expect("font");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let x_of = |index: usize| {
            layout.runs.iter().flat_map(|r| &r.glyphs).find(|g| g.index == index).map(|g| f32::from(g.position.x)).expect("glyph")
        };
        let colon = x_of(text.find(':').expect("colon"));
        let first = x_of(0);
        let last = x_of(text.char_indices().last().expect("char").0);
        assert!(last < colon && colon < first, "colon at {colon} outside {last}..{first}");
    }

    /// Quotes, dots and the ellipsis are drawn in the Arabic run, so they are
    /// mirrored and ordered with it, not left to right on their own.
    #[test]
    fn marks_beyond_ascii_join_the_arabic_run() {
        let Some((_chain_lock, system, chain)) = system_with_faces(&["Inter"]) else { return };
        let text = "خيار «سكون» · النوم…";
        let glyphs = positions(&system, text);
        let at = |c: char| {
            let index = text.find(c).expect("mark");
            glyphs.iter().find(|g| g.0 == index).copied().expect("glyph")
        };
        for (mark, mirrored) in [('«', '»'), ('»', '«')] {
            let (_, _, font, glyph) = at(mark);
            assert_eq!(system.face_summary(font).expect("face").0, chain[0]);
            assert_eq!(system.glyph_for_char(font, mirrored).map(|g| g.0), Some(glyph), "{mark} points outward");
        }
        let (word, last) = (at('س').1, at('م').1);
        assert!(at('»').1 < word && word < at('«').1, "the quotes sit around the word");
        assert!(at('…').1 < last, "the ellipsis ends the line, at the left");
    }

    /// A mark touching an Arabic word stays at that word's end even when a
    /// number or a Latin word shares the rest of its run.
    #[test]
    fn marks_touching_an_arabic_word_stay_beside_it() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        let at = |text: &str, c: char| {
            let index = text.find(c).expect("mark");
            positions(&system, text).iter().find(|g| g.0 == index).expect("glyph").1
        };
        let text = "عدد الاختصارات: 81 · المندرة";
        assert!(at(text, '8') < at(text, ':') && at(text, ':') < at(text, 'ت'), "the colon ends the word");
        let text = "عدد Jay (المركب) 3";
        assert!(at(text, 'م') < at(text, '(') && at(text, ')') < at(text, 'ب'), "the brackets hold the word");
    }

    /// Fonts say how far from its place in the line a glyph is drawn: a mark
    /// sits on its letter, and a kerned letter moves with its pair. Without
    /// it the shadda of "معيَّن" stood beside its letter and "في" ran into the
    /// word before it.
    #[test]
    fn glyphs_are_drawn_where_their_font_puts_them() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter", "Alexandria"]) else { return };
        // Vowel marks count as alphabetic, so letters are told apart by range.
        let is_letter = |c: &char| !('\u{064B}'..='\u{0652}').contains(c);
        for text in ["معيَّن", "المُضمَّن"] {
            let glyphs = drawn_from(&system, text);
            let shadda = text.find('\u{0651}').expect("shadda");
            let letter = text[..shadda].char_indices().rev().find(|(_, c)| is_letter(c)).expect("its letter").0;
            let next = text[shadda..].char_indices().find(|(_, c)| is_letter(c)).expect("the next letter").0 + shadda;
            let marks: Vec<_> = glyphs.iter().filter(|g| (letter..next).contains(&g.0) && g.2 != (0.0, 0.0)).collect();
            assert!(!marks.is_empty(), "{text}: no mark is moved onto its letter: {glyphs:?}");
            let left = glyphs.iter().filter(|g| (letter..next).contains(&g.0)).map(|g| g.1).fold(f32::MAX, f32::min);
            let right = glyphs.iter().filter(|g| g.0 < letter).map(|g| g.1).fold(f32::MAX, f32::min);
            for (_, x, (dx, _)) in marks {
                assert!((left..right).contains(&(x + dx)), "{text}: a mark drawn at {} for the letter from {left} to {right}", x + dx);
            }
        }
    }

    /// Byte index, line position and drawing offset of every glyph.
    fn drawn_from(system: &CosmicTextSystem, text: &str) -> Vec<(usize, f32, (f32, f32))> {
        let id = system.font_id(&gpui::font("Inter")).expect("font");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let glyphs = layout.runs.iter().flat_map(|r| &r.glyphs);
        glyphs.map(|g| (g.index, f32::from(g.position.x), (f32::from(g.offset.x), f32::from(g.offset.y)))).collect()
    }

    /// Quotes and other marks Inter also has stay where Arabic reads them.
    #[test]
    fn quotes_and_dashes_inside_arabic_keep_their_place() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        for text in ["عند ضغط «تطبيق»، وتعود", "«المندرة»، أو", "اختر صورة…", "صورة – لعبة"] {
            let mut glyphs: Vec<(usize, f32)> = positions(&system, text).iter().map(|g| (g.0, g.1)).collect();
            glyphs.sort_by(|a, b| b.1.total_cmp(&a.1));
            let order: Vec<usize> = glyphs.iter().map(|g| g.0).collect();
            assert!(order.is_sorted(), "{text}: read from the right as {order:?}");
        }
    }

    /// Lays out `text` in Inter with `family` for the letters, right to
    /// left: the characters in the order they are read, and for each its
    /// glyph and the font that drew it.
    fn read_from_the_right(system: &CosmicTextSystem, text: &str) -> Vec<(char, u32, gpui::FontId)> {
        let mut glyphs = positions(system, text);
        glyphs.sort_by(|a, b| b.1.total_cmp(&a.1));
        glyphs.dedup_by_key(|g| g.0);
        glyphs.iter().map(|&(index, _, font, glyph)| (text[index..].chars().next().expect("a character"), glyph, font)).collect()
    }

    /// Brackets, quotes and guillemets hold the word they are typed around
    /// whichever font draws them. Alexandria has them all. Noto Sans Arabic
    /// has no brackets, so another font draws those: they were put on each
    /// other's side, `)تابع(`.
    #[test]
    fn brackets_and_quotes_hold_their_word_in_every_font() {
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        let installed = system.all_font_names();
        // (family, whether it has brackets); Cairo is in none of the chains.
        for (family, has_brackets) in [("Alexandria", true), ("Noto Sans Arabic", false)] {
            if !installed.iter().any(|f| f == family) || !installed.iter().any(|f| f == "Inter") {
                eprintln!("{family} or Inter not installed; skipping");
                continue;
            }
            gpui_wgpu::set_default_font_fallbacks(vec![family.to_string()]);
            // Arabic, Persian and Urdu.
            for word in ["تابع", "پنجره‌ها", "ترتیبات"] {
                for (open, close, mirrored) in
                    [('(', ')', true), ('[', ']', true), ('{', '}', true), ('«', '»', true), ('‹', '›', true), ('“', '”', false), ('‘', '’', false)]
                {
                    for text in [format!("{open}{word}{close}"), format!("{word} {open}{word}{close}، {word}…"), format!("{word} {open}{word} {word}{close}: 5")] {
                        let read = read_from_the_right(&system, &text);
                        let place = |c: char| read.iter().position(|g| g.0 == c).unwrap_or_else(|| panic!("{family}: {c} is missing in {text}"));
                        let (from, to) = (place(open), place(close));
                        let held: String = read[from + 1..to].iter().map(|g| g.0).collect();
                        let wanted: String = text[text.find(open).expect("open") + open.len_utf8()..text.rfind(close).expect("close")].chars().filter(|c| held.contains(*c)).collect();
                        assert_eq!(held, wanted, "{family}: {text}");
                        assert!(held.chars().count() >= word.chars().filter(|c| c.is_alphabetic()).count() - 1, "{family}: {text} holds {held}");
                        for (at, other) in [(from, close), (to, open)] {
                            let (mark, glyph, font) = read[at];
                            let shape = if mirrored { other } else { mark };
                            assert_eq!(system.glyph_for_char(font, shape).map(|g| g.0), Some(glyph), "{family}: {mark} faces the wrong way in {text}");
                        }
                        let drawn_by = system.face_summary(read[from].2).expect("face").0;
                        assert_eq!(drawn_by == family, has_brackets || open == '«', "{family}: {open} drawn by {drawn_by}");
                    }
                }
            }
        }
    }

    /// A word with a bold part, such as a search match or a name between
    /// brackets, is shaped in pieces. They still read from the right.
    #[test]
    fn a_word_that_is_partly_bold_reads_in_order() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        let regular = system.font_id(&gpui::font("Inter")).expect("font");
        let bold = system.font_id(&gpui::Font { weight: FontWeight::BOLD, ..gpui::font("Inter") }).expect("font");
        // Right-to-left lines, then a word in a left-to-right one.
        for (text, part) in [("شغّل (تابع)، ثم", "تابع"), ("«پنجره‌ها»", "پنجره‌ها"), ("ترتیبات", "تیب"), ("Open «تابع» now", "تابع")] {
            let from = text.find(part).expect("part");
            let runs = [(from, regular), (part.len(), bold), (text.len() - from - part.len(), regular)];
            let runs: Vec<FontRun> = runs.into_iter().filter(|r| r.0 > 0).map(|(len, font_id)| FontRun { len, font_id }).collect();
            let layout = system.layout_line(text, px(SAMPLE_PX), &runs);
            let mut glyphs: Vec<(usize, f32)> = layout.runs.iter().flat_map(|r| &r.glyphs).map(|g| (g.index, f32::from(g.position.x))).collect();
            assert!(glyphs.iter().all(|g| (-0.01..f32::from(layout.width)).contains(&g.1)), "{text}: {glyphs:?}");
            glyphs.retain(|g| text[g.0..].chars().next().is_some_and(|c| !c.is_ascii_alphabetic() && c != ' '));
            glyphs.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut order: Vec<usize> = glyphs.iter().map(|g| g.0).collect();
            if !text.starts_with('O') {
                assert!(order.is_sorted(), "{text}: read from the right as {order:?}");
                continue;
            }
            // The quotes belong to the English sentence and stand left to right.
            order.retain(|&at| text[at..].starts_with(|c: char| c.is_alphabetic()));
            assert!(order.is_sorted(), "{text}: read from the right as {order:?}");
        }
    }

    /// Punctuation that touches an Arabic word stays on its own side of it
    /// when a number or a Latin word is next.
    #[test]
    fn punctuation_between_arabic_and_numbers_stays_with_its_word() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        // (text, the mark, a letter of its word, the mark reads before it)
        for (text, mark, letter, before) in [("عادةً 6500 (دون تلوين)", '(', 'د', true), ("عادةً 6500 K (دون تلوين)", '(', 'د', true), ("الأفضل: 0:06", ':', 'ل', false)] {
            let glyphs = positions(&system, text);
            let mark_at = text.find(mark).expect("mark");
            let letter_at = if before { text[mark_at..].find(letter).expect("letter") + mark_at } else { text[..mark_at].rfind(letter).expect("letter") };
            let x = |index: usize| glyphs.iter().find(|g| g.0 == index).expect("glyph").1;
            assert_eq!(x(mark_at) > x(letter_at), before, "{text}: {mark} on the wrong side");
        }
    }

    #[test]
    fn numbers_before_arabic_are_laid_out() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        // "5 min" in Arabic: the digit run differs from the line's direction.
        let text = "5 د";
        let id = system.font_id(&gpui::font("Inter")).expect("font");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let indices: Vec<usize> = layout.runs.iter().flat_map(|r| &r.glyphs).map(|g| g.index).collect();
        assert!(indices.contains(&0), "the digit was dropped: {indices:?}");
        let digit = layout.runs.iter().flat_map(|r| &r.glyphs).find(|g| g.index == 0).map(|g| f32::from(g.position.x)).expect("digit");
        let letter = layout.runs.iter().flat_map(|r| &r.glyphs).find(|g| g.index == 2).map(|g| f32::from(g.position.x)).expect("letter");
        assert!(digit > letter, "RTL: the number reads first, at the right");
    }

    /// ﷺ is in neither Inter nor Alexandria, so another face draws it: a word in
    /// two faces must still read in order, its comma after the sign.
    #[test]
    fn a_word_in_two_arabic_faces_reads_in_order() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter", "Alexandria", "Noto Sans Arabic"]) else { return };
        for text in ["قال النبي ﷺ، ثم", "قال النبي ﷺ. ثم", "ﷺ، ثم", "قال (ﷺ) ثم", "قال ﷺ؛ ثم", "(ﷺ)،", "وﷺ"] {
            let mut glyphs = positions(&system, text);
            glyphs.sort_by_key(|g| g.0);
            assert!(glyphs.iter().all(|g| g.3 != 0), "{text}: a sign its word's face lacks is drawn by another: {glyphs:?}");
            assert!(glyphs.windows(2).all(|w| w[0].0 == w[1].0 || w[1].1 <= w[0].1), "{text}: a letter stands right of the one before it: {glyphs:?}");
        }
    }

    /// Vowel marks stand where the font puts them: the fatha of بَّ over its
    /// shadda, and the small meem of تٌۢ beside the tanween, not on it.
    #[test]
    fn vowel_marks_stand_where_the_font_puts_them() {
        let _lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        if !system.all_font_names().iter().any(|f| f == "Amiri Quran") {
            eprintln!("Amiri Quran not installed; skipping");
            return;
        }
        let id = system.font_id(&gpui::font("Amiri Quran")).expect("font");
        let glyphs = |text: &str| -> Vec<(f32, f32, f32)> {
            let layout = system.layout_line(text, px(100.0), &[FontRun { len: text.len(), font_id: id }]);
            layout.runs.iter().flat_map(|r| &r.glyphs).map(|g| (f32::from(g.position.x), f32::from(g.offset.x), f32::from(g.offset.y))).collect()
        };
        for text in ["بَّ", "تٌۢ"] {
            let glyphs = glyphs(text);
            assert!(glyphs.iter().any(|g| g.1 != 0.0 || g.2 != 0.0), "{text}: every mark is at the pen: {glyphs:?}");
        }
        // The painter adds the offset; carets and wrapping go by the pen,
        // which a mark never moves.
        assert_eq!(glyphs("ب")[0].0, glyphs("بَّ")[0].0);
    }

    /// Glyph x positions by source byte index.
    pub(crate) fn positions(system: &CosmicTextSystem, text: &str) -> Vec<(usize, f32, gpui::FontId, u32)> {
        let id = system.font_id(&gpui::font("Inter")).expect("font");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        layout.runs.iter().flat_map(|r| r.glyphs.iter().map(|g| (g.index, f32::from(g.position.x), r.font_id, g.id.0))).collect()
    }

    #[test]
    fn arabic_glued_to_latin_is_shaped_and_ordered() {
        let Some((_chain_lock, system, chain)) = system_with_faces(&["Inter"]) else { return };
        // (text, the word before و, the word after it, right-to-left paragraph)
        let cases = [
            ("الشبكة وBluetooth", "الشبكة", "Bluetooth", true),
            ("MangoWM وHyprland", "MangoWM", "Hyprland", false),
            ("Alt+Tab وAlt+Shift+Tab", "Alt+Tab", "Alt+Shift+Tab", false),
        ];
        for (text, before, after, rtl) in cases {
            let glyphs = positions(&system, text);
            let waw_at = text.find('و').expect("waw");
            let &(_, waw_x, waw_font, waw_glyph) = glyphs.iter().find(|g| g.0 == waw_at).expect("waw glyph");
            // و is its own Arabic run, in the Arabic face, in its isolated form.
            let (face, _, _) = system.face_summary(waw_font).expect("face");
            assert_eq!(face, chain[0], "{text}: و drawn with {face}");
            assert_eq!(system.glyph_for_char(waw_font, 'و').map(|g| g.0), Some(waw_glyph), "{text}: و not in its isolated form");
            // Bidi order: the word before و is on its reading-start side.
            let span_x = |word: &str, from: usize| {
                let start = text[from..].find(word).expect("word") + from;
                let xs: Vec<f32> = glyphs.iter().filter(|g| (start..start + word.len()).contains(&g.0)).map(|g| g.1).collect();
                (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max))
            };
            let (before_min, before_max) = span_x(before, 0);
            let (after_min, after_max) = span_x(after, waw_at);
            if rtl {
                assert!(after_max < waw_x && waw_x < before_min, "{text}: expected {after} | و | {before} left to right");
            } else {
                assert!(before_max < waw_x && waw_x < after_min, "{text}: expected {before} | و | {after} left to right");
            }
        }
    }

    /// What the weather panel, its sidebar card, the bar and the main menu
    /// write, in every right-to-left language and both kinds of digits.
    #[test]
    fn weather_signs_stay_at_their_numbers() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        let mut faults = Vec::new();
        for lang in mandara_i18n::Lang::ALL.into_iter().filter(|l| l.is_rtl()) {
            mandara_i18n::with_language(Some(lang), || {
                for (high, low) in [(27.0, 19.0), (-3.0, -11.0)] {
                    let units = mandara_config::Units::Metric;
                    let line = crate::plugins::main_menu::weather_line(units, low, mandara_services::weather::Condition::Clear);
                    for text in [crate::plugins::weather::high_low(units, high, low).to_string(), units.format_degrees(low), "58%".into(), line] {
                        for text in [crate::widgets::clock::arabic_numerals(&text), text] {
                            let glyphs: Vec<(usize, f32)> = positions(&system, &text).into_iter().map(|g| (g.0, g.1)).collect();
                            if !crate::bidi::stray_signs(&text, &glyphs).is_empty() {
                                faults.push(format!("{}: {text}", lang.code()));
                            }
                        }
                    }
                }
            });
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }

    #[test]
    fn arabic_word_spaces_stay_open() {
        let Some((_chain_lock, system, _)) = system_with_faces(&["Inter"]) else { return };
        // «البحث في الإعدادات»: a font's narrow space made the first two words touch.
        let text = "البحث في الإعدادات";
        let glyphs = positions(&system, text);
        let x_of = |index: usize| glyphs.iter().find(|g| g.0 == index).map(|g| g.1).expect("glyph");
        let space = text.find(' ').expect("space");
        // Right to left: the space's advance runs from its x to the last
        // letter of the word before it (ث), drawn just right of it.
        let tha = text[..space].char_indices().last().map(|(i, _)| i).expect("letter");
        let advance = x_of(tha) - x_of(space);
        assert!(advance >= SAMPLE_PX * MIN_ARABIC_SPACE_EM, "word space only {advance}px at {SAMPLE_PX}px");
    }

    /// Lays out `text` in Inter at `weight` under `lang`'s chain; returns
    /// each run's face (family, drawn weight) and whether a glyph is missing.
    fn script_runs(system: &CosmicTextSystem, text: &str, weight: FontWeight) -> Vec<(String, u16, bool)> {
        let font = gpui::Font { weight, ..gpui::font("Inter") };
        let id = system.font_id(&font).expect("font resolves");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        layout
            .runs
            .iter()
            .map(|r| {
                let (family, drawn, _) = system.face_summary(r.font_id).expect("face");
                (family, drawn, r.glyphs.iter().any(|g| g.id.0 == 0))
            })
            .collect()
    }

    #[test]
    fn the_chain_follows_the_interface_language() {
        use mandara_i18n::Lang;
        let installed: Vec<String> = ["Inter", "Alexandria", "Noto Sans Arabic", "Noto Nastaliq Urdu", "Noto Sans CJK KR", "Noto Sans CJK JP", "Noto Sans Bengali", "Noto Sans Devanagari", "Noto Sans Telugu"].map(String::from).to_vec();
        // Persian and Urdu read in the Arabic font, like Arabic.
        assert_eq!(language_chain(Lang::Ur, "Alexandria", &[], &installed), ["Alexandria", "Noto Sans Arabic"]);
        assert_eq!(language_chain(Lang::Fa, "Alexandria", &[], &installed), language_chain(Lang::Ar, "Alexandria", &[], &installed));
        assert_eq!(language_chain(Lang::Fa, "Alexandria", &[], &installed), fallback_chain("Alexandria", &installed));
        // Korean and Bengali add their script after the Arabic chain.
        assert_eq!(language_chain(Lang::Ko, "Alexandria", &[], &installed), ["Alexandria", "Noto Sans Arabic", "Noto Sans CJK KR"]);
        assert_eq!(language_chain(Lang::Ja, "Alexandria", &[], &installed).last().map(String::as_str), Some("Noto Sans CJK JP"));
        assert_eq!(language_chain(Lang::Bn, "Alexandria", &[], &installed).last().map(String::as_str), Some("Noto Sans Bengali"));
        // Marathi shares Hindi's Devanagari faces. Telugu has its own.
        assert_eq!(language_chain(Lang::Mr, "Alexandria", &[], &installed).last().map(String::as_str), Some("Noto Sans Devanagari"));
        assert_eq!(language_chain(Lang::Hi, "Alexandria", &[], &installed).last().map(String::as_str), Some("Noto Sans Devanagari"));
        assert_eq!(language_chain(Lang::Te, "Alexandria", &[], &installed).last().map(String::as_str), Some("Noto Sans Telugu"));
        // Nothing installed for a script: the Arabic chain alone.
        let bare: Vec<String> = ["Inter", "Alexandria"].map(String::from).to_vec();
        assert_eq!(language_chain(Lang::Ko, "Alexandria", &[], &bare), ["Alexandria"]);
    }

    #[test]
    fn user_fallback_fonts_precede_automatic_script_fallbacks() {
        use mandara_i18n::Lang;
        let installed: Vec<String> = [
            "Geist",
            "Alexandria",
            "Noto Sans Arabic",
            "IBM Plex Sans JP",
            "Pretendard",
            "Noto Sans CJK KR",
            "Noto Sans CJK JP",
        ]
        .map(String::from)
        .to_vec();
        let extra: Vec<String> = [
            "  ibm plex sans jp ",
            "",
            "NotInstalled",
            "Pretendard",
            "pretendard",
            "Alexandria",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            language_chain(Lang::Ko, "Alexandria", &extra, &installed),
            ["Alexandria", "Noto Sans Arabic", "IBM Plex Sans JP", "Pretendard", "Noto Sans CJK KR"]
        );
        assert_eq!(
            resolved_fallbacks(&extra, &installed),
            ["IBM Plex Sans JP", "Pretendard", "Alexandria"]
        );
    }

    #[test]
    fn user_fallback_font_renders_korean_in_configured_face() {
        use mandara_i18n::Lang;
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        let installed = system.all_font_names();
        let Some(primary) = ["Geist", "Inter"].into_iter().find(|f| installed.iter().any(|n| n == f)) else {
            return;
        };
        if !installed.iter().any(|n| n == "Pretendard") {
            return;
        }
        let extra = vec!["Pretendard".to_string()];
        let (chain, arabic_len) = language_chain_parts(Lang::Ko, "Alexandria", &extra, &installed);
        gpui_wgpu::set_default_font_fallbacks_with_arabic_len(chain, arabic_len);
        let id = system.font_id(&gpui::font(primary.to_string())).expect("primary font");
        let text = "Mandara 설정";
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let mut saw_primary = false;
        let mut saw_pretendard = false;
        for run in &layout.runs {
            assert!(run.glyphs.iter().all(|g| g.id.0 != 0), "missing glyph in {run:?}");
            let (face, _, _) = system.face_summary(run.font_id).expect("face");
            if face == primary {
                saw_primary = true;
            }
            if face == "Pretendard" {
                saw_pretendard = true;
            }
        }
        assert!(saw_primary && saw_pretendard, "expected Latin in {primary} and Hangul in Pretendard");
    }

    /// Builds a minimal valid TrueType font covering `ranges` (sorted,
    /// non-overlapping BMP inclusive ranges) so font-selection tests run
    /// deterministically without depending on host system fonts.
    pub(crate) fn test_ttf(family: &str, ranges: &[(u16, u16)]) -> Vec<u8> {
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();

        let mut os2 = vec![0u8; 78];
        os2[0..2].copy_from_slice(&1u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes());
        os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes());
        tables.push((*b"OS/2", os2));

        let seg_count = ranges.len() + 1;
        let seg_bytes = seg_count * 2;
        let search_range = (1usize << (seg_count.ilog2() as usize)) * 2;
        let entry_selector = seg_count.ilog2() as u16;
        let range_shift = ((seg_count * 2) - search_range) as u16;

        let mut fmt4 = Vec::new();
        fmt4.extend_from_slice(&4u16.to_be_bytes());
        fmt4.extend_from_slice(&((16 + seg_bytes * 4) as u16).to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes());
        fmt4.extend_from_slice(&((seg_count * 2) as u16).to_be_bytes());
        fmt4.extend_from_slice(&(search_range as u16).to_be_bytes());
        fmt4.extend_from_slice(&entry_selector.to_be_bytes());
        fmt4.extend_from_slice(&range_shift.to_be_bytes());
        for &(_, end) in ranges {
            fmt4.extend_from_slice(&end.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes());
        for &(start, _) in ranges {
            fmt4.extend_from_slice(&start.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        let mut next_gid = 1u32;
        for &(start, end) in ranges {
            let delta = (next_gid as i32 - i32::from(start)) as i16;
            fmt4.extend_from_slice(&delta.to_be_bytes());
            next_gid += (u32::from(end) - u32::from(start)) + 1;
        }
        fmt4.extend_from_slice(&1i16.to_be_bytes());
        for _ in 0..seg_count {
            fmt4.extend_from_slice(&0u16.to_be_bytes());
        }
        let num_glyphs = u16::try_from(next_gid).expect("minimal TTF glyph count fits u16");

        let mut cmap = Vec::new();
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&3u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&12u32.to_be_bytes());
        cmap.extend_from_slice(&fmt4);
        tables.push((*b"cmap", cmap));
        tables.push((*b"glyf", vec![0u8; 4]));

        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[40..42].copy_from_slice(&1000i16.to_be_bytes());
        head[42..44].copy_from_slice(&1000i16.to_be_bytes());
        tables.push((*b"head", head));

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());
        tables.push((*b"hhea", hhea));

        let mut hmtx = Vec::with_capacity(usize::from(num_glyphs) * 4);
        for _ in 0..num_glyphs {
            hmtx.extend_from_slice(&500u16.to_be_bytes());
            hmtx.extend_from_slice(&0i16.to_be_bytes());
        }
        tables.push((*b"hmtx", hmtx));
        tables.push((*b"loca", vec![0u8; (usize::from(num_glyphs) + 1) * 2]));

        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
        tables.push((*b"maxp", maxp));

        let records = [(1u16, family), (2, "Regular"), (4, family), (6, family)];
        let mut strings = Vec::new();
        let mut recs = Vec::new();
        for (id, val) in records {
            let off = strings.len() as u16;
            for code in val.encode_utf16() {
                strings.extend_from_slice(&code.to_be_bytes());
            }
            let len = (strings.len() as u16) - off;
            recs.push((id, len, off));
        }
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&(recs.len() as u16).to_be_bytes());
        name.extend_from_slice(&((6 + recs.len() * 12) as u16).to_be_bytes());
        for (id, len, off) in recs {
            name.extend_from_slice(&3u16.to_be_bytes());
            name.extend_from_slice(&1u16.to_be_bytes());
            name.extend_from_slice(&0x0409u16.to_be_bytes());
            name.extend_from_slice(&id.to_be_bytes());
            name.extend_from_slice(&len.to_be_bytes());
            name.extend_from_slice(&off.to_be_bytes());
        }
        name.extend_from_slice(&strings);
        tables.push((*b"name", name));

        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        tables.push((*b"post", post));

        tables.sort_by_key(|(tag, _)| *tag);
        let num_tables = tables.len() as u16;
        let entry_sel = num_tables.ilog2() as u16;
        let search_r = (1u16 << entry_sel) * 16;
        let range_s = num_tables * 16 - search_r;

        let mut sfnt = Vec::new();
        sfnt.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        sfnt.extend_from_slice(&num_tables.to_be_bytes());
        sfnt.extend_from_slice(&search_r.to_be_bytes());
        sfnt.extend_from_slice(&entry_sel.to_be_bytes());
        sfnt.extend_from_slice(&range_s.to_be_bytes());

        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in &tables {
            sfnt.extend_from_slice(tag);
            sfnt.extend_from_slice(&0u32.to_be_bytes());
            sfnt.extend_from_slice(&(offset as u32).to_be_bytes());
            sfnt.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            sfnt.extend_from_slice(&data);
            while sfnt.len() % 4 != 0 {
                sfnt.push(0);
            }
        }
        sfnt
    }

    #[test]
    fn arabic_stays_in_arabic_font_when_primary_is_also_in_fallback_fonts() {
        use mandara_i18n::Lang;
        let _chain_lock = lock_chain();
        // Deterministic in-memory fonts: primary covers both Latin and Arabic,
        // Alexandria is the configured Arabic fallback, and primary is also
        // listed in `fallback_fonts`.
        let system = CosmicTextSystem::new_without_system_fonts("DejaVu Sans");
        system
            .add_fonts(vec![
                std::borrow::Cow::Owned(test_ttf("DejaVu Sans", &[(0x0020, 0x007E), (0x0600, 0x06FF)])),
                std::borrow::Cow::Owned(test_ttf("Alexandria", &[(0x0020, 0x007E), (0x0600, 0x06FF)])),
            ])
            .expect("load synthetic fonts");
        let installed = system.all_font_names();
        let cfg = TypographyConfig {
            ui_font: "DejaVu Sans".into(),
            arabic_font: "Alexandria".into(),
            fallback_fonts: vec!["DejaVu Sans".into()],
            ..TypographyConfig::default()
        };
        let (chain, arabic_len) = language_chain_parts(Lang::En, &cfg.arabic_font, &cfg.fallback_fonts, &installed);
        assert_eq!(chain, ["Alexandria", "DejaVu Sans"]);
        assert_eq!(arabic_len, 1);
        // Exercise the exact `Fonts::resolve` installation path so typography
        // reloads keep the Arabic prefix separate from `fallback_fonts`.
        mandara_i18n::with_language(Some(Lang::En), || {
            let resolved = Fonts::resolve_from_installed(&cfg, &installed);
            assert_eq!(resolved.ui.as_ref(), "DejaVu Sans");
            assert_eq!(resolved.arabic.as_ref(), "Alexandria");
            assert_eq!(resolved.fallbacks, vec!["DejaVu Sans"]);
        });
        let id = system.font_id(&gpui::font("DejaVu Sans")).expect("DejaVu Sans");
        let text = "Hi العربية";
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let arabic_faces: Vec<String> = layout
            .runs
            .iter()
            .filter(|run| run.glyphs.iter().any(|g| text[g.index..].chars().next().is_some_and(|c| matches!(c, '\u{0600}'..='\u{06FF}'))))
            .map(|run| system.face_summary(run.font_id).expect("face").0)
            .collect();
        assert!(!arabic_faces.is_empty() && arabic_faces.iter().all(|f| f == "Alexandria"), "Arabic drew in {arabic_faces:?}");
    }

    #[test]
    fn user_fallback_priority_holds_across_adjacent_characters() {
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new_without_system_fonts("TestPrimary");
        system
            .add_fonts(vec![
                std::borrow::Cow::Owned(test_ttf("TestPrimary", &[(0x0020, 0x007E)])),
                std::borrow::Cow::Owned(test_ttf("TestFallbackA", &[(0x5B57, 0x5B57)])),
                std::borrow::Cow::Owned(test_ttf("TestFallbackB", &[(0x5B57, 0x5B57), (0xD55C, 0xD55C)])),
            ])
            .expect("load synthetic fonts");
        let primary_id = system.font_id(&gpui::font("TestPrimary")).expect("TestPrimary");
        gpui_wgpu::set_default_font_fallbacks_with_arabic_len(vec!["TestFallbackA".into(), "TestFallbackB".into()], 0);
        let text = "한字";
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: primary_id }]);
        let face_at = |byte_offset: usize| -> String {
            layout
                .runs
                .iter()
                .find(|run| run.glyphs.iter().any(|g| g.index == byte_offset))
                .and_then(|run| system.face_summary(run.font_id).map(|(f, _, _)| f))
                .expect("glyph face")
        };
        assert_eq!(face_at(0), "TestFallbackB");
        assert_eq!(face_at('한'.len_utf8()), "TestFallbackA");
    }

    /// Persian and Urdu letters beyond Arabic's (and Persian digits), Hangul
    /// and Bengali render with real glyphs at every weight, in the Arabic
    /// font or the language's own script face.
    #[test]
    fn persian_urdu_korean_and_bengali_render_in_their_faces() {
        use mandara_i18n::Lang;
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        if !installed_all(&system, &["Inter"]) {
            return;
        }
        let installed = system.all_font_names();
        let cases = [
            (Lang::Fa, "تنظیمات پچژگکی ۰۱۲۳۴۵۶۷۸۹"),
            (Lang::Ur, "ترتیبات کھولیں ٹڈڑںےھۃ"),
            (Lang::Ko, "설정 열기"),
            (Lang::Bn, "সেটিংস খুলুন"),
        ];
        for (lang, text) in cases {
            let chain = language_chain(lang, "Alexandria", &[], &installed);
            let Some(script_face) = (match lang {
                // Another Arabic font may lack their letters.
                Lang::Fa | Lang::Ur => chain.first().filter(|first| *first == "Alexandria").cloned(),
                _ => script_families(lang).iter().find_map(|n| chain.iter().find(|c| c.eq_ignore_ascii_case(n)).cloned()),
            }) else {
                eprintln!("{lang:?}: no face for its script installed; skipping");
                continue;
            };
            gpui_wgpu::set_default_font_fallbacks(chain.clone());
            for weight in WEIGHTS {
                let runs = script_runs(&system, text, weight);
                assert!(runs.iter().all(|(_, _, missing)| !missing), "{lang:?} {weight:?}: missing glyphs in {runs:?}");
                let scripted: Vec<_> = runs.iter().filter(|(family, _, _)| family != "Inter").collect();
                assert!(!scripted.is_empty(), "{lang:?} {weight:?}: drawn in Inter only");
                for (family, _, _) in scripted {
                    assert_eq!(family, &script_face, "{lang:?} {weight:?}: escaped to {family}: {runs:?}");
                }
            }
        }
    }

    /// Even the text engine's own last resort leaves Cairo out; asked for by
    /// name it is drawn.
    #[test]
    fn cairo_is_drawn_only_where_it_was_picked() {
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        if !system.all_font_names().iter().any(|f| f == "Cairo") {
            eprintln!("Cairo not installed; skipping");
            return;
        }
        gpui_wgpu::set_default_font_fallbacks(Vec::new());
        for weight in WEIGHTS {
            let picked = arabic_faces(&system, "Cairo", weight);
            assert!(picked.iter().all(|(face, _, _)| face == "Cairo"), "{weight:?}: {picked:?}");
            let left_to_itself = arabic_faces(&system, "Inter", weight);
            assert!(left_to_itself.iter().all(|(face, _, _)| face != "Cairo"), "{weight:?}: {left_to_itself:?}");
        }
    }

    /// Every Arabic, Persian and Urdu text Mandara has is drawn in
    /// Alexandria; what it lacks takes the system's font for that letter
    /// alone.
    #[test]
    fn whole_words_stay_in_alexandria() {
        use mandara_i18n::Lang;
        /// The blessing's one-letter ligature, and a mark on a name.
        const LACKING: [char; 2] = ['\u{FDFA}', '\u{0611}'];
        let _chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        let installed = system.all_font_names();
        if !installed.iter().any(|f| f == "Alexandria") {
            eprintln!("Alexandria not installed; skipping");
            return;
        }
        let is_arabic = |c: char| matches!(c, '\u{0600}'..='\u{06FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}');
        for lang in [Lang::Ar, Lang::Fa, Lang::Ur] {
            gpui_wgpu::set_default_font_fallbacks(language_chain(lang, "Alexandria", &[], &installed));
            let id = system.font_id(&gpui::font("Inter")).expect("font");
            let mut words: Vec<&str> = mandara_i18n::packs::pack(lang).expect("pack").iter().flat_map(|(_, text)| text.split_whitespace()).filter(|w| w.contains(is_arabic)).collect();
            words.sort_unstable();
            words.dedup();
            assert!(words.len() > 1000, "{lang:?}: {} words", words.len());
            for word in words {
                let layout = system.layout_line(word, px(SAMPLE_PX), &[FontRun { len: word.len(), font_id: id }]);
                for run in &layout.runs {
                    let (face, _, _) = system.face_summary(run.font_id).expect("face");
                    for glyph in &run.glyphs {
                        let mut letter = word[glyph.index..].chars();
                        let first = letter.next().expect("letter");
                        let marked = letter.next().is_some_and(|mark| LACKING.contains(&mark));
                        assert!(glyph.id.0 != 0, "{lang:?} {word}: no glyph for {first:?}");
                        // The comma of "ﷺ،" is drawn in one piece with the sign.
                        let beside = !first.is_alphabetic() && word.contains(LACKING);
                        assert!(!is_arabic(first) || face == "Alexandria" || LACKING.contains(&first) || marked || beside, "{lang:?} {word}: {first:?} drawn in {face}");
                    }
                }
            }
        }
    }

    /// The characters that only set a direction.
    fn direction_controls() -> impl Iterator<Item = char> {
        ['\u{061C}', '\u{200E}', '\u{200F}'].into_iter().chain('\u{202A}'..='\u{202E}').chain('\u{2066}'..='\u{2069}')
    }

    /// Inter with Alexandria and Noto Sans Arabic behind it, if all three are
    /// installed: only the last has marks of direction.
    fn alexandria_before_noto() -> Option<(std::sync::MutexGuard<'static, ()>, CosmicTextSystem)> {
        let chain_lock = lock_chain();
        let system = CosmicTextSystem::new("IBM Plex Sans");
        if !installed_all(&system, &["Inter", "Alexandria", "Noto Sans Arabic"]) {
            return None;
        }
        gpui_wgpu::set_default_font_fallbacks(vec!["Alexandria".into(), "Noto Sans Arabic".into()]);
        Some((chain_lock, system))
    }

    /// An invisible mark of direction took the Arabic word beside it out of
    /// Alexandria.
    #[test]
    fn direction_controls_leave_words_in_alexandria() {
        let Some((_chain_lock, system)) = alexandria_before_noto() else { return };
        let mut texts: Vec<String> = ["و\u{200E}--category", "stereo/\u{200E}، أو", "\u{200F}الأحاديث: 5", "في \u{200E}~/.config/\u{200E}، ثم", "الحرارة \u{2066}-5°\u{2069}، والرطوبة \u{2066}58%\u{2069}", "الحرارة \u{2066}-٥°\u{2069}"].map(String::from).to_vec();
        for control in direction_controls() {
            for word in ["الرئيسية", "پنجره‌ها", "ترتیبات", "ٹیکسٹ", "گزینه"] {
                let middle = word.char_indices().nth(3).expect("letters").0;
                texts.extend([format!("{control}{word}"), format!("{}{control}{}", &word[..middle], &word[middle..]), format!("{word}{control}"), format!("{control}{word} {word}{control}، ok")]);
            }
        }
        for weight in WEIGHTS {
            let id = system.font_id(&gpui::Font { weight, ..gpui::font("Inter") }).expect("font");
            for text in &texts {
                let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
                for run in &layout.runs {
                    let face = system.face_summary(run.font_id).expect("face").0;
                    for glyph in &run.glyphs {
                        let c = text[glyph.index..].chars().next().expect("char");
                        assert!(glyph.id.0 != 0, "{text:?}: no glyph for {c:?}");
                        assert!(!(c.is_alphabetic() && !c.is_ascii() || c == '،') || face == "Alexandria", "{text:?}: {c:?} drawn in {face}");
                    }
                }
            }
        }
    }

    /// A mark of direction has no picture and no width in a font that lacks
    /// it, and the shaper looks for no other font.
    #[test]
    fn direction_controls_draw_nothing() {
        let Some((_chain_lock, system)) = alexandria_before_noto() else { return };
        for (family, words) in [("Alexandria", ["خطوط", "باب"]), ("Inter", ["fonts", "door"])] {
            let id = system.font_id(&gpui::font(family)).expect("font");
            let lay_out = |text: &str| system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
            for control in direction_controls() {
                assert!(system.glyph_for_char(id, control).is_none(), "{family} has {control:?}; the test needs a font without it");
                let [one, two] = words;
                let mut cases = vec![(control.to_string(), String::new()), (format!("{one}{control}"), one.to_string())];
                // An override turns the letters after it around, and they
                // join differently: only what is before it can be compared.
                if !matches!(control, '\u{202D}' | '\u{202E}') {
                    cases.extend([
                        (format!("{control}{one}"), one.to_string()),
                        (format!("{one}{control} {two}"), format!("{one} {two}")),
                        (format!("{one} {control}{two}"), format!("{one} {two}")),
                    ]);
                }
                for (text, bare) in cases {
                    let layout = lay_out(&text);
                    let wanted = if bare.is_empty() { 0.0 } else { f32::from(lay_out(&bare).width) };
                    assert!((f32::from(layout.width) - wanted).abs() < 0.01, "{family} {text:?}: {:?} wide, {wanted} without the mark", layout.width);
                    for run in &layout.runs {
                        assert_eq!(system.face_summary(run.font_id).expect("face").0, family, "{text:?}: another font was used");
                        for glyph in run.glyphs.iter().filter(|g| text[g.index..].starts_with(control)) {
                            let params = gpui::RenderGlyphParams { font_id: run.font_id, glyph_id: glyph.id, font_size: px(SAMPLE_PX), subpixel_variant: Default::default(), scale_factor: 1.0, is_emoji: glyph.is_emoji, subpixel_rendering: false, dilation: 0 };
                            let drawn = system.glyph_raster_bounds(&params).expect("bounds");
                            assert!(drawn.size.width.0 == 0 || drawn.size.height.0 == 0, "{family} {text:?}: {control:?} is drawn, {drawn:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn css_weight_matching() {
        let static_weights = [200, 300, 400, 600, 700, 900];
        assert_eq!(gpui_wgpu::css_nearest_weight(500, &static_weights), Some(400));
        assert_eq!(gpui_wgpu::css_nearest_weight(600, &static_weights), Some(600));
        assert_eq!(gpui_wgpu::css_nearest_weight(800, &static_weights), Some(900));
        assert_eq!(gpui_wgpu::css_nearest_weight(450, &[400, 500, 700]), Some(500));
        assert_eq!(gpui_wgpu::css_nearest_weight(100, &[400, 700]), Some(400));
        assert_eq!(gpui_wgpu::css_nearest_weight(600, &[400]), Some(400));
        assert_eq!(gpui_wgpu::css_nearest_weight(600, &[]), None);
    }

    #[test]
    fn chain_puts_the_configured_font_first_and_skips_missing() {
        let installed: Vec<String> = ["Inter", "Noto Sans Arabic", "Cairo", "Alexandria"].map(String::from).to_vec();
        assert_eq!(fallback_chain("alexandria", &installed), ["Alexandria", "Noto Sans Arabic"]);
        assert_eq!(fallback_chain("Missing", &installed), ["Alexandria", "Noto Sans Arabic"]);
        assert_eq!(fallback_chain("Cairo", &installed), ["Cairo", "Alexandria", "Noto Sans Arabic"], "a font you picked");
    }

    /// Without Alexandria the system's own Arabic font is used, and Cairo
    /// is never taken unless you picked it.
    #[test]
    fn without_alexandria_the_system_font_is_used_but_never_cairo() {
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<Vec<String>>();
        let arabic = |installed: &[&str]| arabic_family(&names(installed), "Alexandria").to_string();
        assert_eq!(arabic(&["Cairo", "Inter", "Noto Naskh Arabic", "Noto Sans Arabic"]), "Noto Sans Arabic");
        assert_eq!(arabic(&["Cairo", "Inter", "Vazirmatn"]), "Vazirmatn");
        assert_eq!(fallback_chain("Alexandria", &names(&["Cairo", "DejaVu Sans", "Vazirmatn"])), ["Vazirmatn"]);
        assert_eq!(fallback_chain("Alexandria", &names(&["Cairo", "Inter"])), [""; 0]);
        assert_eq!(arabic(&["Cairo", "Liberation Sans"]), "Liberation Sans", "not the first name in the list");
        assert_eq!(display_family(&names(&["Cairo", "Liberation Sans"]), "Alexandria").as_ref(), "Liberation Sans");
        for lang in mandara_i18n::Lang::ALL {
            assert!(!language_chain(lang, "Alexandria", &[], &names(&["Alexandria", "Cairo", "Noto Sans Arabic"])).contains(&"Cairo".to_string()), "{lang:?}");
        }
    }

    #[test]
    fn only_emoji_text_takes_the_emoji_font() {
        assert!(emoji_only("🌕\u{FE0F}"));
        assert!(emoji_only("👩\u{200D}💻 🌑"));
        assert!(!emoji_only("Full moon 🌕"), "mixed text keeps the normal fallback");
        assert!(!emoji_only("42"), "digits are text, not keycaps");
        assert!(!emoji_only(""));
    }

    /// Emoji-only text asked for in the colour emoji family is shaped with
    /// it and drawn as colour glyphs (vendored patch 8), not a text font's
    /// flat symbol.
    #[test]
    fn emoji_text_draws_with_the_colour_emoji_font() {
        let system = CosmicTextSystem::new("IBM Plex Sans");
        let installed = system.all_font_names();
        let Some(family) = EMOJI_FAMILIES.iter().find(|name| installed.iter().any(|f| f.eq_ignore_ascii_case(name))) else {
            eprintln!("no colour emoji font installed; skipping");
            return;
        };
        let text = "🌕\u{FE0F}";
        let id = system.font_id(&gpui::font(family.to_string())).expect("the emoji family loads as a primary font");
        let layout = system.layout_line(text, px(SAMPLE_PX), &[FontRun { len: text.len(), font_id: id }]);
        let glyphs: Vec<_> = layout.runs.iter().flat_map(|r| r.glyphs.iter()).collect();
        assert!(!glyphs.is_empty() && glyphs.iter().all(|g| g.is_emoji && g.id.0 != 0), "drawn as colour emoji: {glyphs:?}");
    }
}
