//! Keyboard badge labels are resolved only after the reported or custom name changes.

use gpui::SharedString;

/// Letters kept from an unknown layout's name.
const CODE_LEN: usize = 2;

/// "English (US)" → "EN", "Arabic" → "AR"; else the first two letters.
pub fn short_code(layout: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("english", "EN"),
        ("arabic", "AR"),
        ("french", "FR"),
        ("german", "DE"),
        ("spanish", "ES"),
        ("russian", "RU"),
        ("turkish", "TR"),
        ("japanese", "JA"),
        ("chinese", "ZH"),
        ("hindi", "HI"),
        ("persian", "FA"),
        ("hebrew", "HE"),
        ("italian", "IT"),
        ("portuguese", "PT"),
        ("dutch", "NL"),
        ("polish", "PL"),
        ("korean", "KO"),
        ("urdu", "UR"),
        ("greek", "EL"),
        ("ukrainian", "UK"),
    ];
    let lower = layout.to_lowercase();
    NAMES
        .iter()
        .find(|(name, _)| lower.starts_with(name))
        .map(|(_, code)| code.to_string())
        .unwrap_or_else(|| {
            layout
                .chars()
                .filter(|c| c.is_alphabetic())
                .take(CODE_LEN)
                .collect::<String>()
                .to_uppercase()
        })
}

#[derive(Default)]
pub(super) struct LayoutLabel {
    layout: String,
    custom: Option<SharedString>,
    shown: SharedString,
}

impl LayoutLabel {
    /// Compare borrowed inputs before deriving or copying their label.
    pub fn label(&mut self, layout: &str, custom: Option<&str>) -> SharedString {
        if self.layout != layout || self.custom.as_deref() != custom {
            self.layout.clear();
            self.layout.push_str(layout);
            self.custom = custom.map(|label| SharedString::from(label.to_owned()));
            self.shown = self
                .custom
                .clone()
                .unwrap_or_else(|| short_code(layout).into());
        }
        self.shown.clone()
    }
}

/// The custom bar label (Studio → Input) for the layout the compositor
/// reports, resolved once per reported layout and config instead of on
/// every render. A reported description ("English (US)") is matched to its
/// xkb name through the xkb catalog, which [`CustomLabel::resolve`] leaves
/// to a background read: the catalog is parsed there and dropped after.
#[derive(Default)]
pub(super) struct CustomLabel {
    layout: String,
    /// The config it was resolved under (weak: identity only).
    config: std::sync::Weak<mandara_config::ShellConfig>,
    label: Option<SharedString>,
    /// Bumped on every change, so a late catalog answer for an older
    /// layout or config is ignored.
    generation: u64,
}

impl CustomLabel {
    /// Brings the label up to date for `layout` under `config` (its
    /// snapshot taken only when it changed). `Some(generation)` when the
    /// layout's xkb name must be looked up in the catalog first: hand the
    /// answer to [`CustomLabel::answer`].
    pub fn resolve(&mut self, layout: &str, config: &mandara_config::ShellConfig, snapshot: impl FnOnce() -> std::sync::Arc<mandara_config::ShellConfig>) -> Option<u64> {
        if self.layout == layout && std::ptr::eq(self.config.as_ptr(), config) {
            return None;
        }
        self.layout.clear();
        self.layout.push_str(layout);
        self.config = std::sync::Arc::downgrade(&snapshot());
        self.generation = self.generation.wrapping_add(1);
        let keyboard = &config.compositor.input.keyboard;
        self.label = keyboard.label_for(layout).map(|label| SharedString::from(label.to_owned()));
        (self.label.is_none() && !keyboard.labels.is_empty()).then_some(self.generation)
    }

    /// The catalog lookup for `generation` finished with `label`; `true`
    /// when it is still the current one (the view redraws).
    pub fn answer(&mut self, generation: u64, label: Option<SharedString>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.label = label;
        true
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_labels_resolve_once_per_layout_and_config() {
        let mut config = mandara_config::ShellConfig::default();
        config.compositor.input.keyboard.labels = [("us".to_string(), "EN".to_string()), ("English (UK)".to_string(), "UK".to_string())].into();
        let config = std::sync::Arc::new(config);
        let mut custom = CustomLabel::default();
        // A label keyed by what the compositor reports needs no catalog.
        assert_eq!(custom.resolve("English (UK)", &config, || config.clone()), None);
        assert_eq!(custom.label(), Some("UK"));
        assert_eq!(custom.resolve("English (UK)", &config, || unreachable!("unchanged: no snapshot")), None);
        // A description needs its xkb name from the catalog.
        let generation = custom.resolve("English (US)", &config, || config.clone()).expect("a catalog lookup");
        assert_eq!(custom.label(), None, "no label until the catalog answers");
        assert!(custom.answer(generation, Some("EN".into())));
        assert_eq!(custom.label(), Some("EN"));
        assert_eq!(custom.resolve("English (US)", &config, || unreachable!()), None, "resolved once");
        // A late answer for an older layout is ignored.
        let stale = custom.resolve("German", &config, || config.clone()).expect("lookup");
        custom.resolve("English (UK)", &config, || config.clone());
        assert!(!custom.answer(stale, Some("DE".into())));
        assert_eq!(custom.label(), Some("UK"));
        // The cache holds the config weakly.
        assert_eq!(std::sync::Arc::strong_count(&config), 1);
    }

    /// A config label edit changes a warm badge even when the hardware layout stays put.
    #[test]
    fn label_cache_tracks_layout_override_and_removal() {
        let mut labels = LayoutLabel::default();
        assert_eq!(labels.label("English (US)", None).as_ref(), "EN");
        assert_eq!(labels.label("English (US)", Some("ع")).as_ref(), "ع");
        let authored = "تخطيط لوحة المفاتيح العربية المخصص";
        let custom = labels.label("English (US)", Some(authored));
        assert_eq!(custom.as_ref(), authored);
        assert_eq!(
            custom.as_ref().as_ptr(),
            labels.label("English (US)", Some(authored)).as_ref().as_ptr()
        );
        assert_eq!(labels.label("English (US)", Some("ENG")).as_ref(), "ENG");
        assert_eq!(labels.label("English (US)", None).as_ref(), "EN");
        assert_eq!(labels.label("Arabic (Egypt)", None).as_ref(), "AR");
        assert_eq!(labels.label("Esperanto", None).as_ref(), "ES");
    }
}
