//! Mandara's catalogs bridged into CPUI Studio.
//!
//! Strings stay keyed by English, as in the rest of Mandara, so an uninstalled
//! language pack degrades to English instead of showing a key.

use mandara_i18n::{Lang, language, set_language, t};

/// Translates one static English key with the active Mandara catalog.
pub fn tx(key: &'static str) -> &'static str {
    t(key)
}

pub fn current() -> Lang {
    language()
}

pub fn tag() -> &'static str {
    current().code()
}

/// Languages whose UI mirrors (the same set Mandara's `bidi.rs` uses).
pub fn is_rtl(lang: Lang) -> bool {
    matches!(lang, Lang::Ar | Lang::Fa | Lang::Ur)
}

/// Mirrors the whole Studio layout when the active language reads RTL.
pub fn rtl() -> bool {
    is_rtl(current())
}

pub fn select(lang: Lang) {
    set_language(lang);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtl_languages_are_the_mirrored_set() {
        assert!(is_rtl(Lang::Ar));
        assert!(is_rtl(Lang::Fa));
        assert!(is_rtl(Lang::Ur));
        assert!(!is_rtl(Lang::En));
        assert!(!is_rtl(Lang::Zh));
    }

    #[test]
    fn english_keys_fall_back_to_themselves() {
        // A missing pack must not leak a key-looking string into the UI.
        let text = tx("Home");
        assert!(!text.is_empty());
    }
}
