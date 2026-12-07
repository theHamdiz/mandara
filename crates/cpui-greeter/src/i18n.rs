//! Login-screen translations, copied from `mandara-greeter` (GPUI-free).

use std::fmt::Display;

use mandara_i18n::{Lang, fill, language, lookup};

/// Translates a login key from the shared external pack, then the shell catalog.
pub fn tl(key: &str) -> String {
    match language() {
        Lang::En => key.to_string(),
        lang => mandara_i18n::bundle::greeter(lang, key).or_else(|| lookup(lang, key)).unwrap_or(key).to_string(),
    }
}

/// `tl` with `{name}` placeholders.
pub fn tlf(key: &str, args: &[(&str, &dyn Display)]) -> String {
    fill(&tl(key), args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_keys_fall_back_to_the_key() {
        assert_eq!(tl("Sleep"), "Sleep");
        assert_eq!(tlf("{n} sessions", &[("n", &2)]), "2 sessions");
    }
}
