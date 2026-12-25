//! Catalog checks: every catalog parses, placeholders survive translation,
//! and every string the code asks for is translated in every language.
//!
//! `MANDARA_I18N_DUMP=1 cargo test -p mandara-i18n` writes the full key
//! list to `locales/keys.txt` (one per line) for translators.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::*;

#[test]
fn terminal_language_obeys_locale_precedence_including_c_and_posix() {
    assert_eq!(Lang::from_locale_values([Some("C"), Some("id_ID.UTF-8"), Some("ar_EG.UTF-8")]), Lang::En);
    assert_eq!(Lang::from_locale_values([Some("POSIX"), None, Some("id")]), Lang::En);
    assert_eq!(Lang::from_locale_values([Some(""), Some("id_ID.UTF-8"), Some("ar")]), Lang::Id);
    assert_eq!(Lang::from_locale_values([None, None, Some("ar_EG.UTF-8")]), Lang::Ar);
    assert_eq!(Lang::from_locale_values([Some("unsupported"), None, Some("id")]), Lang::En);
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Reads a Rust string literal starting right after its opening quote.
fn literal(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '0' => out.push('\0'),
                'u' => {
                    let rest: String = chars.by_ref().take_while(|c| *c != '}').collect();
                    out.push(char::from_u32(u32::from_str_radix(rest.trim_start_matches('{'), 16).ok()?)?);
                }
                '\n' => {
                    // Line continuation: skip leading whitespace.
                    let rest: String = chars.clone().collect();
                    let trimmed = rest.trim_start();
                    let skip = rest.chars().count() - trimmed.chars().count();
                    for _ in 0..skip {
                        chars.next();
                    }
                }
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            c => out.push(c),
        }
    }
    None
}

/// Keys used through `t("…")`, `tf("…"`, `tr("…")`, `tk("…")` and, both of
/// them, `tn("…", "…"`.
fn keys_in(source: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for marker in ["t(", "tf(", "tr(", "tk(", "tn("] {
        let mut from = 0;
        while let Some(pos) = source[from..].find(marker) {
            let at = from + pos;
            let prev = source[..at].chars().next_back();
            let ident_before = prev.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let argument = source[at + marker.len()..].trim_start();
            if !ident_before && let Some(k) = argument.strip_prefix('"').and_then(literal) {
                if marker == "tn(" && let Some(other) = argument.split_once("\",").and_then(|(_, rest)| rest.trim_start().strip_prefix('"')).and_then(literal) {
                    keys.push(other);
                }
                keys.push(k);
            }
            from = at + marker.len();
        }
    }
    keys
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target" || n == "tests.rs") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && p.file_name().is_some_and(|n| n != "tests.rs") {
            out.push(p);
        }
    }
}

/// Built-in names and descriptions are runtime keys supplied by theme TOML.
fn theme_metadata_keys(source: &str) -> Option<[String; 2]> {
    let table = source.parse::<toml::Table>().ok()?;
    let field = |key| {
        table.get(key)?.as_str().filter(|value| !value.trim().is_empty()).map(str::to_owned)
    };
    Some([field("name")?, field("description")?])
}

/// Reads shipped metadata only; user-authored theme text is outside the catalogs.
fn builtin_theme_metadata() -> Vec<[String; 2]> {
    std::fs::read_dir(workspace().join("crates/mandara-theme/themes")).expect("built-in theme directory")
        .map(|entry| entry.expect("built-in theme entry").path())
        .filter(|path| {
            path.extension().is_some_and(|extension| extension == "toml")
        })
        .map(|path| {
            let source = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            theme_metadata_keys(&source).unwrap_or_else(|| panic!("{}: invalid theme metadata", path.display()))
        }).collect()
}

/// Every key the shell, Studio, built-in plugins and download command use.
pub(crate) fn source_keys() -> BTreeSet<String> {
    let mut files = Vec::new();
    rust_files(&workspace().join("crates"), &mut files);
    files.push(workspace().join("xtask/src/bootstrap.rs"));
    let mut keys = BTreeSet::new();
    for f in files {
        if f.starts_with(workspace().join("crates/mandara-i18n")) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&f) {
            keys.extend(keys_in(&text));
        }
    }
    keys.extend(builtin_theme_metadata().into_iter().flatten());
    keys
}

/// Both metadata fields keep escaped/non-Latin text and reject missing values.
#[test]
fn theme_metadata_keys_require_nonempty_string_names_and_descriptions() {
    assert_eq!(theme_metadata_keys("name = \"Night Citrine\"\ndescription = \"Mint and lavender.\""), Some(["Night Citrine".into(), "Mint and lavender.".into()]));
    assert_eq!(theme_metadata_keys("name = \"ألوان \\\"البحر\\\"\"\ndescription = \"أزرق هادئ.\""), Some(["ألوان \"البحر\"".into(), "أزرق هادئ.".into()]));
    for source in ["name = 3\ndescription = \"Blue.\"", "name = \"\"\ndescription = \"Blue.\"", "name = \"Custom\"", "name = \"Custom\"\ndescription = 3", "name = \"Custom\"\ndescription = \" \"", "name = ["] {
        assert_eq!(theme_metadata_keys(source), None);
    }
}

/// Metadata lookup must return translated descriptions, not the English fallback.
#[test]
fn builtin_theme_metadata_is_translated_in_every_catalog() {
    let metadata = builtin_theme_metadata();
    for lang in Lang::ALL.into_iter().filter(|lang| *lang != Lang::En) {
        let catalog = source_catalog(lang);
        for [name, description] in &metadata {
            assert!(catalog.get(name).is_some(), "{}: missing theme name {name:?}", lang.code());
            let translated = catalog.get(description).unwrap_or_else(|| {
                panic!("{}: missing theme description {description:?}", lang.code())
            });
            assert!(!translated.trim().is_empty());
            assert_ne!(translated, description.as_str(), "{}: untranslated theme description {description:?}", lang.code());
        }
    }
}

#[test]
fn scanner_reads_literals() {
    let src = r#"a(t("Hello")); tf("{n} items", &[]); format(t("Line\nTwo")); not_t("x"); tk("Mark")"#;
    assert_eq!(keys_in(src), vec!["Hello".to_string(), "Line\nTwo".to_string(), "{n} items".to_string(), "Mark".to_string()
        ]
    );
}

#[test]
fn scanner_reads_both_texts_of_a_count() {
    assert_eq!(keys_in(r#"tn("1 file", "{n} files", n, &[]); column("x", "y")"#), vec!["{n} files", "1 file"]);
}

#[test]
fn scanner_keeps_translation_coverage_after_multiline_formatting() {
    assert_eq!(
        keys_in(
            "mandara_i18n::t(\n  \"A long help sentence\",\n); tf( \"{n} apps\", &[]); not_t(\n\"ignored\");"
        ),
        vec!["A long help sentence", "{n} apps"]);
}

#[test]
fn scoped_languages_nest_and_end() {
    assert_eq!(t_in(Lang::Ar, "Settings"), "الإعدادات");
    assert_eq!(t_in(Lang::En, "Settings"), "Settings");
    {
        let _ar = scoped(Some(Lang::Ar));
        assert_eq!(language(), Lang::Ar);
        assert_eq!(t("Settings"), "الإعدادات");
        // `None` keeps the override around it.
        with_language(None, || assert_eq!(language(), Lang::Ar));
        with_language(Some(Lang::De), || assert_eq!(language(), Lang::De));
        assert_eq!(language(), Lang::Ar);
        // Other threads keep the shell's language.
        assert_eq!(std::thread::spawn(|| language() == shell_language()).join().ok(), Some(true));
    }
    assert_eq!(language(), shell_language());
}

#[test]
fn lists_use_the_comma_of_their_language() {
    for (lang, wanted) in [(Lang::En, "a, b, c"), (Lang::De, "a, b, c"), (Lang::Ar, "a\u{60C}\u{200F} b\u{60C}\u{200F} c"), (Lang::Ur, "a\u{60C}\u{200F} b\u{60C}\u{200F} c"), (Lang::Ja, "a、b、c")] {
        with_language(Some(lang), || {
            assert_eq!(list(&["a", "b", "c"]), wanted);
            assert_eq!(list(&["a"]), "a");
            assert_eq!(list::<&str>(&[]), "");
        });
    }
}

/// Arabic has a singular, a dual, and one form for 3 to 10 and another for
/// 11 to 99; Russian goes by the last digits, except for 11 to 14. An Arabic
/// text that opens with the number starts with a right-to-left mark.
#[test]
fn counts_agree_with_their_number() {
    let say = |lang, n: usize| with_language(Some(lang), || tn("1 notification", "{n} notifications", n, &[("n", &n)]));
    assert_eq!([1, 2, 21].map(|n| say(Lang::En, n)), ["1 notification", "2 notifications", "21 notifications"]);
    assert_eq!(
        [1, 2, 3, 10, 11, 99, 100, 102, 103, 111].map(|n| say(Lang::Ar, n)),
        ["إشعار واحد", "إشعاران", "\u{200f}3 إشعارات", "\u{200f}10 إشعارات", "\u{200f}11 إشعارًا", "\u{200f}99 إشعارًا", "\u{200f}100 إشعار", "\u{200f}102 إشعار", "\u{200f}103 إشعارات", "\u{200f}111 إشعارًا"]
    );
    assert_eq!(
        [1, 2, 5, 11, 12, 21, 22, 25, 111, 121].map(|n| say(Lang::Ru, n)),
        ["1 уведомление", "2 уведомления", "5 уведомлений", "11 уведомлений", "12 уведомлений", "21 уведомление", "22 уведомления", "25 уведомлений", "111 уведомлений", "121 уведомление"]
    );
    for (lang, one, more) in [(Lang::De, "1 Benachrichtigung", "3 Benachrichtigungen"), (Lang::Fr, "1 notification", "3 notifications"), (Lang::Ja, "1 件の通知", "3 件の通知")] {
        assert_eq!([say(lang, 1), say(lang, 3)], [one, more]);
    }
    let apps = |n: usize| with_language(Some(Lang::Ar), || tn("1 app", "{n} apps", n, &[("n", &n)]));
    assert_eq!([1, 2, 3, 31, 100].map(apps), ["تطبيق واحد", "تطبيقان", "\u{200f}3 تطبيقات", "\u{200f}31 تطبيقًا", "\u{200f}100 تطبيق"]);
    // A text without forms of its own keeps the one it has.
    assert_eq!(with_language(Some(Lang::Ar), || tn("1 verse", "{n} verses", 6, &[("n", &6)])), "الآيات: 6");
    assert_eq!(with_language(Some(Lang::Ar), || tn("1 verse", "{n} verses", 2, &[("n", &2)])), "آيتان");
}

#[test]
fn language_codes() {
    assert_eq!(Lang::from_code("ar_EG.UTF-8"), Some(Lang::Ar));
    assert_eq!(Lang::from_code("zh-CN"), Some(Lang::Zh));
    assert_eq!(Lang::from_code("pt_BR"), Some(Lang::Pt));
    assert!(Lang::Ar.is_rtl() && !Lang::Ja.is_rtl());
    assert_eq!(placeholders("{a} and {b} {c d}"), vec!["a", "b"]);
}

#[test]
fn persian_korean_urdu_and_bengali() {
    // The desktop's locale picks them; Persian and Urdu read right to left.
    for (env, lang, rtl, posix) in [("fa_IR.UTF-8", Lang::Fa, true, "fa_IR"), ("ko_KR.UTF-8", Lang::Ko, false, "ko_KR"), ("ur_PK.UTF-8", Lang::Ur, true, "ur_PK"), ("bn_BD.UTF-8", Lang::Bn, false, "bn_BD"), ("bn_IN", Lang::Bn, false, "bn_BD"), ("ur-IN", Lang::Ur, true, "ur_PK")] {
        assert_eq!(Lang::from_code(env), Some(lang), "{env}");
        assert_eq!(lang.is_rtl(), rtl, "{env}");
        assert_eq!(lang.posix(), posix);
    }
    assert_eq!([Lang::Fa, Lang::Ko, Lang::Ur, Lang::Bn].map(Lang::native_name), ["فارسی", "한국어", "اردو", "বাংলা"]);
}

#[test]
fn portuguese_marathi_vietnamese_telugu_and_swahili() {
    // One locale code each. Portuguese is Brazilian (`pt_BR`); European
    // Portuguese still selects it. Swahili is Kiswahili sanifu (`sw_KE`).
    for (env, lang, posix) in [
        ("pt_BR.UTF-8", Lang::Pt, "pt_BR"),
        ("pt_PT", Lang::Pt, "pt_BR"),
        ("pt-PT", Lang::Pt, "pt_BR"),
        ("mr_IN.UTF-8", Lang::Mr, "mr_IN"),
        ("vi_VN.UTF-8", Lang::Vi, "vi_VN"),
        ("te_IN", Lang::Te, "te_IN"),
        ("sw_KE.UTF-8", Lang::Sw, "sw_KE"),
        ("sw_TZ", Lang::Sw, "sw_KE"),
    ] {
        assert_eq!(Lang::from_code(env), Some(lang), "{env}");
        assert!(!lang.is_rtl(), "{env}");
        assert_eq!(lang.posix(), posix, "{env}");
    }
    assert_eq!([Lang::Pt, Lang::Mr, Lang::Vi, Lang::Te, Lang::Sw].map(Lang::native_name), ["Português", "मराठी", "Tiếng Việt", "తెలుగు", "Kiswahili"]);
    // Every language has its own catalog slot, code and sample.
    let mut codes: Vec<&str> = Lang::ALL.iter().map(|l| l.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), Lang::ALL.len());
    for lang in Lang::ALL {
        assert!((lang as usize) < Lang::ALL.len() && !lang.sample().is_empty(), "{lang:?}");
    }
}

#[test]
fn italian() {
    // Italy's and Switzerland's Italian both select it; dates follow `it_IT`.
    for env in ["it_IT.UTF-8", "it_CH", "it-IT", "it"] {
        assert_eq!(Lang::from_code(env), Some(Lang::It), "{env}");
    }
    assert!(!Lang::It.is_rtl());
    assert_eq!((Lang::It.posix(), Lang::It.native_name()), ("it_IT", "Italiano"));
}

/// `lang`'s source catalog (`locales/<code>.toml`).
fn source_catalog(lang: Lang) -> Catalog {
    let path = packs::source_catalog(lang);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Catalog::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", lang.code()))
}

#[test]
fn catalogs_parse_and_keep_placeholders() {
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let c = source_catalog(lang);
        for k in c.keys() {
            let v = c.get(k).unwrap();
            // A dual says the number in the word itself, and only that.
            if let Some(counted) = k.strip_prefix("two:") {
                let (all, said) = (placeholders(counted), placeholders(v));
                assert!(c.get(counted).is_some() && said.len() + 1 == all.len() && said.iter().all(|p| all.contains(p)), "{}: {k:?} → {v:?}", lang.code());
                assert!(!said.iter().any(|p| matches!(p.as_str(), "n" | "count")), "{}: {k:?} → {v:?}", lang.code());
                continue;
            }
            assert_eq!(placeholders(k), placeholders(v), "{}: placeholders differ in {k:?} → {v:?}", lang.code());
        }
    }
}

/// The same for a reading put into a sentence: "25°" stays "25°" after a
/// right-to-left word.
#[test]
fn the_days_high_and_low_keep_their_degree_sign_in_right_to_left_languages() {
    for lang in Lang::ALL.into_iter().filter(|l| l.is_rtl()) {
        let text = source_catalog(lang).get("H {high}  L {low}").unwrap().to_string();
        assert!(text.contains("\u{200E}{high}") && text.contains("\u{200E}{low}"), "{}: {text}", lang.code());
    }
}

/// A number form belongs to a counted text the code asks for, in a language
/// that has such forms: a typo would never be shown.
#[test]
fn number_forms_belong_to_a_counted_text() {
    let keys = source_keys();
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let used: BTreeSet<&str> = (0..200).filter_map(|n| form(lang, n)).collect();
        for key in source_catalog(lang).keys() {
            if let Some((form, counted)) = FORMS.iter().find_map(|form| Some((*form, key.strip_prefix(form)?))) {
                assert!(keys.contains(counted) && used.contains(form), "{}: {key}", lang.code());
            }
        }
    }
}

/// Signs have no direction: between a right-to-left word and "C" a degree
/// sign goes with the word, to the far side of what follows, and so do the
/// quotes that end a command. A left-to-right mark keeps them in place.
#[test]
fn degrees_and_commands_stay_whole_in_right_to_left_languages() {
    let stray = |text: &str| text.match_indices('°').any(|(i, _)| text[i..].chars().nth(1).is_some_and(|c| c.is_ascii_alphabetic()) && !text[..i].ends_with('\u{200E}'));
    assert!(stray("(°C)") && !stray("(\u{200E}°C)") && !stray("90°"));
    for lang in Lang::ALL.into_iter().filter(|l| l.is_rtl()) {
        let catalog = source_catalog(lang);
        for text in catalog.keys().filter_map(|key| catalog.get(key)) {
            assert!(!stray(text), "{}: {text}", lang.code());
            assert!(!text.replace("'…'\u{200E}", "").contains("'…'"), "{}: {text}", lang.code());
        }
    }
}

/// "184 MB" read "MB 184" and "/home/you" lost its first slash to the other
/// end; a name at the start turned the whole sentence around.
#[test]
fn filled_in_values_keep_their_order_in_right_to_left_texts() {
    let size = |text: &str, v: &str| fill(text, &[("v", &v)]);
    assert_eq!(size("الحجم {v}", "184 MB"), "الحجم \u{200E}184 MB");
    assert_eq!(size("في {v}، ثم", "/home/you/plugins/"), "في \u{200E}/home/you/plugins/\u{200E}، ثم");
    assert_eq!(size("\u{200F}{v} لا يتضمن", "~/.config/x.conf"), "\u{200F}\u{200E}~/.config/x.conf لا يتضمن");
    assert_eq!(size("تعذّرت القراءة ({v}). تابع", "bad \"x\"\n"), "تعذّرت القراءة (bad \"x\"\u{200E}\n). تابع");
    // A list goes on to the left: the number after a Latin name would stay
    // in the name's own row and change places with it.
    let card = |text: &str| fill(text, &[("author", &"tekwiz99"), ("n", &0)]);
    assert_eq!(card("بواسطة {author}، {n}"), "بواسطة tekwiz99\u{200F}، 0");
    assert_eq!(card("{n}، {author}، خط"), "0، tekwiz99، خط");
    // Numbers, Arabic values and names inside a sentence need no mark.
    assert_eq!(size("العائلات: {v}", "2070"), "العائلات: 2070");
    assert_eq!(size("غير موجود: {v}", "خط"), "غير موجود: خط");
    assert_eq!(size("الخط {v} مثبّت", "Inter"), "الخط Inter مثبّت");
    // Left-to-right texts stay exactly as they are.
    assert_eq!(size("Size {v}", "184 MB"), "Size 184 MB");
    assert_eq!(size("{v} · {v}", "/home"), "/home · /home");
}

/// Whether a path, a file ending or an option follows a right-to-left word
/// directly: its first signs go with the word, to its far end.
fn begins_a_command_part_after_a_right_to_left_word(text: &str) -> bool {
    let (mut before, mut left_to_right) = (' ', false);
    text.char_indices().any(|(i, c)| {
        let next = text[i + c.len_utf8()..].chars().next();
        let letter = next.is_some_and(|n| n.is_ascii_alphabetic());
        let sign = match c {
            '~' => next == Some('/'),
            '-' => letter || next == Some('-'),
            '/' | '.' => letter,
            _ => false,
        };
        let begins = sign && !left_to_right && !before.is_ascii_alphanumeric() && !"/.~-_}>$@#%:=\\".contains(before);
        if c.is_alphabetic() || c == '\u{200E}' {
            left_to_right = c.is_ascii() || c == '\u{200E}';
        }
        before = c;
        begins
    })
}

#[test]
fn paths_and_options_stay_whole_in_right_to_left_languages() {
    let stray = begins_a_command_part_after_a_right_to_left_word;
    assert!(stray("في ~/.local") && stray("(--demo يعاين)") && stray("ملف .zip"));
    assert!(!stray("في \u{200E}~/.local") && !stray("ffmpeg -i clip") && !stray("next / prev") && !stray("كلمة - كلمة"));
    for lang in Lang::ALL.into_iter().filter(|l| l.is_rtl()) {
        let catalog = source_catalog(lang);
        let all: Vec<&str> = catalog.keys().filter_map(|key| catalog.get(key)).filter(|text| text.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) && stray(text)).collect();
        assert!(all.is_empty(), "{}: {all:#?}", lang.code());
    }
}

#[test]
fn every_key_is_translated() {
    let keys = source_keys();
    if std::env::var_os("MANDARA_I18N_DUMP").is_some() {
        let list: Vec<&str> = keys.iter().map(String::as_str).collect();
        std::fs::write(Path::new(env!("CARGO_MANIFEST_DIR")).join("locales/keys.txt"), list.join("\n") + "\n").unwrap();
    }
    let mut report = Vec::new();
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let c = source_catalog(lang);
        let missing: Vec<&String> = keys.iter().filter(|k| c.get(k).is_none()).collect();
        if !missing.is_empty() {
            report.push(format!("{}: {} of {} missing, e.g. {:?}", lang.code(), missing.len(), keys.len(), &missing[..missing.len().min(5)]));
        }
    }
    assert!(report.is_empty(), "untranslated strings:\n{}", report.join("\n"));
}

/// The Config doctor names an option of a person's config between the
/// quotation marks of their language, never between backticks.
#[test]
fn the_config_doctor_quotes_names_as_each_language_does() {
    let keys: Vec<String> = source_keys().into_iter().filter(|key| key.contains("{compositor}") && (key.contains("{key}") || key.contains("quote or"))).collect();
    assert_eq!(keys.len(), 6, "{keys:?}");
    for lang in Lang::ALL {
        let quoted = |name: &str| match lang {
            Lang::Ar | Lang::Fa | Lang::Ru => format!("«{name}»"),
            Lang::Fr => format!("« {name} »"),
            Lang::De => format!("„{name}“"),
            Lang::Ja => format!("「{name}」"),
            _ => format!("“{name}”"),
        };
        let catalog = (lang != Lang::En).then(|| source_catalog(lang));
        for key in &keys {
            let text = catalog.as_ref().map_or(key.as_str(), |catalog| catalog.get(key).unwrap_or_default());
            let name = if key.contains("{key}") { "{key}" } else { "=" };
            assert!(!text.contains('`') && text.contains(&quoted(name)), "{}: {text}", lang.code());
        }
    }
}

#[test]
fn fill_replaces_known_placeholders_in_one_pass() {
    use super::fill;
    assert_eq!(fill("{a} and {b}, {a}!", &[("a", &1), ("b", &"two")]), "1 and two, 1!");
    // Unknown names, stray and unclosed braces are copied verbatim.
    assert_eq!(fill("{x} {a} { {", &[("a", &"ok")]), "{x} ok { {");
    // A value containing braces is not re-expanded.
    assert_eq!(fill("{a}{b}", &[("a", &"{b}"), ("b", &"B")]), "{b}B");
}

#[test]
fn every_catalog_compiles_into_a_pack_that_answers_like_it() {
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let c = source_catalog(lang);
        let bytes = pack::build(lang, "9.9.9", c.iter()).unwrap_or_else(|e| panic!("{}: {e}", lang.code()));
        let p = pack::Pack::parse(&bytes, "9.9.9", lang).unwrap();
        assert_eq!(p.len(), c.len(), "{}", lang.code());
        for (k, v) in c.iter() {
            assert_eq!(p.get(k), Some(pack::directed(lang, v).as_ref()), "{}: {k:?}", lang.code());
        }
    }
}

#[test]
fn lookups_and_untranslate_go_through_the_pack() {
    // Debug builds compile the source catalog when no pack is installed.
    assert!(packs::is_available(Lang::Ar));
    assert_eq!(lookup(Lang::Ar, "Settings"), Some("الإعدادات"));
    assert_eq!(lookup(Lang::En, "Settings"), None);
    assert_eq!(tr_in(Lang::Ar, "Not a key at all"), "Not a key at all");
    // Several keys may share a translation; any of them translates back.
    with_language(Some(Lang::Ar), || {
        assert_eq!(tr_in(Lang::Ar, &untranslate("الإعدادات")), "الإعدادات")
    });
    with_language(Some(Lang::Ar), || {
        assert_eq!(untranslate("unknown"), "unknown")
    });
}
