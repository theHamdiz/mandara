//! Keyboard badge labels are resolved only after the reported or custom name changes.

// AI agents: follow the rules for plugin code in docs/performance.md.

use gpui::SharedString;

/// Letters kept from an unknown layout's name.
const CODE_LEN: usize = 2;
/// Reported layouts whose xkb name is kept, so switching back to one is
/// labelled at once (people switch between a handful).
const KNOWN_LAYOUTS: usize = 8;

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
/// xkb name through the xkb catalog once per layout, which
/// [`CustomLabel::resolve`] leaves to a background read: the catalog is
/// parsed there and dropped after. Config edits reuse the name found.
#[derive(Default)]
pub(super) struct CustomLabel {
    layout: String,
    /// The config it was resolved under (weak: identity only).
    config: std::sync::Weak<mandara_config::ShellConfig>,
    label: Option<SharedString>,
    /// The layout's xkb name from the catalog: `None` until looked up,
    /// `Some(None)` when the catalog has none.
    name: Option<Option<String>>,
    /// The names already found, by reported layout (oldest first, at most
    /// [`KNOWN_LAYOUTS`]): a layout switched back to needs no lookup.
    known: Vec<(String, Option<String>)>,
    /// A catalog lookup for this layout is running.
    pending: bool,
    /// Bumped per reported layout, so a late catalog answer for an older
    /// layout is ignored.
    generation: u64,
}

impl CustomLabel {
    /// Brings the label up to date for `layout` under `config` (its
    /// snapshot taken only when it changed). `Some(generation)` when the
    /// layout's xkb name must be looked up in the catalog first: hand the
    /// answer to [`CustomLabel::answer`].
    pub fn resolve(&mut self, layout: &str, config: &mandara_config::ShellConfig, snapshot: impl FnOnce() -> std::sync::Arc<mandara_config::ShellConfig>) -> Option<u64> {
        if self.layout != layout {
            self.layout.clear();
            self.layout.push_str(layout);
            self.name = self.known.iter().find(|(known, _)| known == layout).map(|(_, name)| name.clone());
            self.pending = false;
            self.generation = self.generation.wrapping_add(1);
        } else if std::ptr::eq(self.config.as_ptr(), config) {
            return None;
        }
        self.config = std::sync::Arc::downgrade(&snapshot());
        let keyboard = &config.compositor.input.keyboard;
        self.label = keyboard.label_for(layout).map(|label| SharedString::from(label.to_owned()));
        if self.label.is_some() || keyboard.labels.is_empty() {
            return None;
        }
        match &self.name {
            Some(name) => {
                self.label = name.as_deref().and_then(|name| keyboard.label_for(name)).map(|label| SharedString::from(label.to_owned()));
                None
            }
            None if self.pending => None,
            None => {
                self.pending = true;
                Some(self.generation)
            }
        }
    }

    /// The catalog lookup for `generation` found `name`; `true` when it is
    /// still the current layout (the view redraws and the next
    /// [`CustomLabel::resolve`] labels it).
    pub fn answer(&mut self, generation: u64, name: Option<String>) -> bool {
        if generation != self.generation {
            return false;
        }
        if self.known.len() >= KNOWN_LAYOUTS {
            self.known.remove(0);
        }
        self.known.push((self.layout.clone(), name.clone()));
        self.name = Some(name);
        self.pending = false;
        self.config = std::sync::Weak::new();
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
        let labels = |pairs: &[(&str, &str)]| {
            let mut config = mandara_config::ShellConfig::default();
            config.compositor.input.keyboard.labels = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            std::sync::Arc::new(config)
        };
        let config = labels(&[("us", "EN"), ("English (UK)", "UK")]);
        let mut custom = CustomLabel::default();
        // A label keyed by what the compositor reports needs no catalog.
        assert_eq!(custom.resolve("English (UK)", &config, || config.clone()), None);
        assert_eq!(custom.label(), Some("UK"));
        assert_eq!(custom.resolve("English (UK)", &config, || unreachable!("unchanged: no snapshot")), None);
        // A description needs its xkb name from the catalog, asked once.
        let generation = custom.resolve("English (US)", &config, || config.clone()).expect("a catalog lookup");
        assert_eq!(custom.label(), None, "no label until the catalog answers");
        let edited = labels(&[("us", "EN"), ("de", "DE")]);
        assert_eq!(custom.resolve("English (US)", &edited, || edited.clone()), None, "one lookup in flight");
        assert!(custom.answer(generation, Some("us".into())));
        assert_eq!(custom.resolve("English (US)", &edited, || edited.clone()), None);
        assert_eq!(custom.label(), Some("EN"));
        assert_eq!(custom.resolve("English (US)", &edited, || unreachable!()), None, "resolved once");
        // A config edit relabels from the name found, without the catalog.
        let renamed = labels(&[("us", "US")]);
        assert_eq!(custom.resolve("English (US)", &renamed, || renamed.clone()), None);
        assert_eq!(custom.label(), Some("US"));
        // A late answer for an older layout is ignored.
        let stale = custom.resolve("German", &renamed, || renamed.clone()).expect("lookup");
        custom.resolve("English (UK)", &config, || config.clone());
        assert!(!custom.answer(stale, Some("de".into())));
        assert_eq!(custom.label(), Some("UK"));
        // The cache holds the config weakly.
        assert_eq!(std::sync::Arc::strong_count(&config), 1);
    }

    /// Switching back and forth between layouts asks the catalog once per
    /// layout: the badge shows the custom label at once, never the derived
    /// code first.
    #[test]
    fn a_layout_switched_back_to_is_labelled_without_a_lookup() {
        let mut config = mandara_config::ShellConfig::default();
        config.compositor.input.keyboard.labels = [("ara", "ع"), ("us", "EN")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let config = std::sync::Arc::new(config);
        let mut custom = CustomLabel::default();
        let arabic = custom.resolve("Arabic", &config, || config.clone()).expect("first time: a lookup");
        assert!(custom.answer(arabic, Some("ara".into())));
        let english = custom.resolve("English (US)", &config, || config.clone()).expect("first time: a lookup");
        assert!(custom.answer(english, Some("us".into())));
        custom.resolve("English (US)", &config, || config.clone());
        assert_eq!(custom.label(), Some("EN"));
        for _ in 0..3 {
            assert_eq!(custom.resolve("Arabic", &config, || config.clone()), None, "known: no lookup");
            assert_eq!(custom.label(), Some("ع"));
            assert_eq!(custom.resolve("English (US)", &config, || config.clone()), None);
            assert_eq!(custom.label(), Some("EN"));
        }
        // Bounded: the oldest layout goes first.
        for i in 0..KNOWN_LAYOUTS {
            let layout = format!("Layout {i}");
            let generation = custom.resolve(&layout, &config, || config.clone()).expect("a lookup");
            custom.answer(generation, None);
        }
        assert_eq!(custom.known.len(), KNOWN_LAYOUTS);
        assert!(custom.resolve("Arabic", &config, || config.clone()).is_some(), "forgotten: looked up again");
    }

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
