use mandara_i18n::with_language;

use super::*;
use crate::desktop_widgets::{DesktopWidgetsConfig, PrayerWidget};
use crate::looks::{self, LOOKS, LookOptions};
use crate::user_looks;
use crate::{ClockStyle, Locale};

fn clock(face: ClockFace) -> DesktopWidget {
    DesktopWidget { id: format!("clock-{}", face.id()), kind: WidgetKind::Clock(ClockWidget::with_face(face)), ..Default::default() }
}

fn as_clock(widget: &DesktopWidget) -> &ClockWidget {
    match &widget.kind {
        WidgetKind::Clock(clock) => clock,
        other => panic!("{}", other.id()),
    }
}

/// `widget` with the text settings version 1 gave it: written out, though
/// nobody had chosen them.
fn as_before(mut widget: DesktopWidget, of_look: bool) -> DesktopWidget {
    let face = match &mut widget.kind {
        WidgetKind::Clock(clock) => {
            clock.single_date = false;
            Some(clock.face)
        }
        _ => None,
    };
    let numerals = match face {
        _ if of_look => Numerals::Auto,
        Some(ClockFace::Arabic) => Numerals::EasternArabic,
        Some(_) => Numerals::Western,
        None => Numerals::Auto,
    };
    if let Some(text) = widget.kind.locale_mut() {
        let depth = face.is_some_and(|face| face.depth_style().is_some());
        let calendar = match text.calendar {
            Calendar::Auto if depth && !of_look => Calendar::Both,
            Calendar::Auto => Calendar::Gregorian,
            chosen => chosen,
        };
        *text = TextOptions { numerals, calendar, language: String::new(), hijri_in_arabic: Some(true) };
    }
    widget
}

fn installation(locale: Locale, items: Vec<DesktopWidget>) -> ShellConfig {
    let mut cfg = ShellConfig::default();
    cfg.general.locale = locale;
    cfg.desktop.widgets = DesktopWidgetsConfig { version: 1, migrated: true, items, ..Default::default() };
    cfg
}

fn text(widget: &DesktopWidget) -> &TextOptions {
    widget.kind.locale().unwrap()
}

#[test]
fn a_clock_nobody_set_up_has_the_languages_digits_and_dates() {
    for lang in Lang::ALL {
        for face in ClockFace::ALL {
            let clock = ClockWidget::with_face(face);
            let (depth, arabic) = (face.depth_style().is_some(), face == ClockFace::Arabic);
            let eastern = lang == Lang::Ar || arabic && matches!(lang, Lang::Fa | Lang::Ur);
            assert_eq!(clock.eastern(lang), eastern, "{lang:?} {}", face.id());
            let calendar = if depth && matches!(lang, Lang::Ar | Lang::Fa | Lang::Ur) { Calendar::Both } else { Calendar::Gregorian };
            assert_eq!(clock.calendar(lang), calendar, "{lang:?} {}", face.id());
            assert_eq!(clock.locale.hijri_arabic(lang), matches!(lang, Lang::Ar | Lang::Fa | Lang::Ur));
        }
    }
}

#[test]
fn every_built_in_look_leaves_digits_and_dates_to_the_language() {
    for look in LOOKS {
        for widget in look.widgets() {
            if let Some(text) = widget.kind.locale() {
                assert_eq!(*text, TextOptions::default(), "{}", look.id);
            }
            if let WidgetKind::Clock(clock) = &widget.kind {
                for lang in Lang::ALL {
                    // The Looks' clocks always had the one date.
                    assert_eq!(clock.calendar(lang), Calendar::Gregorian, "{} {lang:?}", look.id);
                    assert!(!clock.eastern(lang) || lang.is_rtl(), "{} {lang:?}", look.id);
                }
            }
        }
    }
}

#[test]
fn a_widget_follows_the_clock_plugin_unless_it_chooses() {
    let chosen = DateTimeConfig { desktop_numerals: Numerals::EasternArabic, desktop_calendar: Calendar::Hijri, ..Default::default() };
    for face in ClockFace::ALL {
        let shown = clock(face).following(&chosen);
        assert!(as_clock(&shown).eastern(Lang::En));
        assert_eq!(as_clock(&shown).calendar(Lang::En), Calendar::Hijri);
        assert!(!text(&shown).hijri_arabic(Lang::En), "still in the widget's language");
        let mut own = clock(face);
        *own.kind.locale_mut().unwrap() = TextOptions { numerals: Numerals::Western, calendar: Calendar::Gregorian, ..Default::default() };
        assert_eq!(own.clone().following(&chosen), own);
        assert_eq!(clock(face).following(&DateTimeConfig::default()), clock(face));
    }
    // The prayer widget is about the Hijri day.
    let prayer = DesktopWidget { kind: WidgetKind::Prayer(PrayerWidget::default()), ..Default::default() };
    let gregorian = DateTimeConfig { desktop_numerals: Numerals::Western, desktop_calendar: Calendar::Gregorian, ..Default::default() };
    let shown = prayer.following(&gregorian);
    assert_eq!(text(&shown).calendar, Calendar::Hijri);
    // Western digits in Arabic are Western in the Hijri date, too.
    assert!(!text(&shown).hijri_arabic(Lang::Ar));
}

#[test]
fn an_installation_leaves_the_old_defaults_to_the_language_once() {
    let widgets = || ClockFace::ALL.into_iter().map(clock).chain([WidgetKind::Prayer(PrayerWidget::default()), WidgetKind::Date(Default::default())].map(|kind| DesktopWidget { kind, ..Default::default() }));
    for locale in [Locale::English, Locale::German, Locale::Persian, Locale::Urdu] {
        let mut cfg = installation(locale, widgets().map(|w| as_before(w, false)).collect());
        cfg.lock.widgets = crate::preauth::Widgets { version: 0, items: vec![as_before(clock(ClockFace::Arabic), false)], ..Default::default() };
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.desktop.widgets.items, widgets().collect::<Vec<_>>(), "{locale:?}");
        assert_eq!(cfg.lock.widgets.items, [clock(ClockFace::Arabic)]);
        // What is chosen from now on stays.
        let mine = as_before(clock(ClockFace::Arabic), false);
        cfg.desktop.widgets.items[2] = mine.clone();
        cfg.lock.widgets.items[0] = mine.clone();
        let read = crate::upgrade::upgrade(&mut toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap());
        assert!(!read && !upgrade(&mut cfg), "once");
        assert_eq!((&cfg.desktop.widgets.items[2], &cfg.lock.widgets.items[0]), (&mine, &mine));
    }
}

#[test]
fn an_arabic_installation_stays_as_it_is_until_its_language_changes() {
    let items: Vec<_> = ClockFace::ALL.into_iter().map(|face| as_before(clock(face), false)).collect();
    let mut cfg = installation(Locale::Arabic, items.clone());
    cfg.lock.widgets.version = 0;
    let before = cfg.clone();
    assert!(!upgrade(&mut cfg));
    assert_eq!(cfg, before);
    cfg.general.locale = Locale::English;
    assert!(upgrade(&mut cfg));
    assert_eq!(cfg.desktop.widgets.items, ClockFace::ALL.map(clock));
}

#[test]
fn what_differs_from_the_old_defaults_was_chosen_and_stays() {
    let set = |face, numerals, calendar, language: &str, hijri_in_arabic| {
        let mut widget = clock(face);
        *widget.kind.locale_mut().unwrap() = TextOptions { numerals, calendar, language: language.into(), hijri_in_arabic };
        widget
    };
    for mine in [
        set(ClockFace::Stacked, Numerals::EasternArabic, Calendar::Hijri, "", Some(false)),
        set(ClockFace::Classic, Numerals::EasternArabic, Calendar::Gregorian, "", None),
        set(ClockFace::Arabic, Numerals::Western, Calendar::None, "", None),
        set(ClockFace::Minimal, Numerals::EasternArabic, Calendar::Both, "", None),
        // One in Arabic on an English desktop is an Arabic one.
        set(ClockFace::Arabic, Numerals::EasternArabic, Calendar::Both, "ar", Some(true)),
        set(ClockFace::Classic, Numerals::Western, Calendar::Both, "ar", Some(true)),
    ] {
        let mut cfg = installation(Locale::English, vec![mine.clone()]);
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.desktop.widgets.items, [mine]);
    }
}

#[test]
fn a_plugins_widget_saved_with_the_old_calendar_follows_too() {
    let card = |calendar: &str| {
        let options = [("calendar", calendar), ("language", "de")].map(|(k, v)| (k.to_string(), toml::Value::from(v))).into();
        DesktopWidget { kind: WidgetKind::Card(dw::CardWidget { card: "plugin:moon/phase".into(), options }), ..Default::default() }
    };
    let mut cfg = installation(Locale::English, vec![card("gregorian"), card("hijri")]);
    assert!(upgrade(&mut cfg));
    let text = |i: usize| match &cfg.desktop.widgets.items[i].kind {
        WidgetKind::Card(card) => desktop_cards::options::<desktop_cards::PluginCardOptions>(card).text(),
        _ => unreachable!(),
    };
    assert_eq!((text(0).calendar, text(0).language.as_str()), (Calendar::Auto, "de"));
    assert_eq!(text(1).calendar, Calendar::Hijri);
}

#[test]
fn a_new_installation_shows_its_own_language() {
    for (locale, style, eastern, calendar) in [
        (Locale::English, ClockStyle::Arabic, false, Calendar::Gregorian),
        (Locale::German, ClockStyle::Stacked, false, Calendar::Gregorian),
        (Locale::Arabic, ClockStyle::Arabic, true, Calendar::Both),
        (Locale::Arabic, ClockStyle::Stacked, false, Calendar::Both),
        (Locale::Urdu, ClockStyle::Arabic, true, Calendar::Both),
    ] {
        let mut cfg = ShellConfig::default();
        cfg.general.locale = locale;
        cfg.wallpaper.clock_style = style;
        dw::migrate(&mut cfg);
        assert!(!upgrade(&mut cfg));
        let clock = as_clock(&cfg.desktop.widgets.items[0]);
        assert_eq!((clock.eastern(locale.lang()), clock.calendar(locale.lang())), (eastern, calendar), "{locale:?} {style:?}");
        assert_eq!(clock.locale.hijri_arabic(locale.lang()), locale.is_rtl());
    }
}

/// The active Look of an older installation, as that wrote it.
fn with_look(id: &str, locale: Locale) -> ShellConfig {
    let mut cfg = installation(locale, Vec::new());
    cfg = looks::find(id).unwrap().apply(&cfg, LookOptions::default());
    cfg.desktop.widgets.version = 1;
    let items = std::mem::take(&mut cfg.desktop.widgets.items);
    cfg.desktop.widgets.items = items.into_iter().map(|w| as_before(w, true)).collect();
    cfg.looks.print = user_looks::owned_print(&cfg);
    cfg
}

#[test]
fn an_active_look_is_brought_forward_and_still_counts_as_untouched() {
    for look in LOOKS {
        let mut cfg = with_look(look.id, Locale::English);
        assert!(upgrade(&mut cfg));
        let fresh = look.apply(&installation(Locale::English, Vec::new()), LookOptions::default());
        assert_eq!(cfg.desktop.widgets.items, fresh.desktop.widgets.items, "{}", look.id);
        assert!(matches!(user_looks::customized(&cfg, None), user_looks::Customized::No | user_looks::Customized::Restamp(_)), "{}", look.id);
    }
}

#[test]
fn saved_looks_and_profiles_dont_bring_the_old_dates_back() {
    let mut cfg = with_look("montaza-crimson", Locale::English);
    cfg.desktop.widgets.items.push(as_before(clock(ClockFace::Classic), false));
    let old = toml::to_string(&cfg).unwrap();
    let profile = crate::profiles::Profile { name: "Old".into(), description: String::new(), scope: Default::default(), saved: String::new(), paths: Vec::new(), config: toml::from_str(&old).unwrap() };
    let back = crate::profiles::apply(&installation(Locale::English, Vec::new()), &profile).unwrap();
    assert!(back.desktop.widgets.items.iter().filter_map(|w| w.kind.locale()).all(|text| *text == TextOptions::default()));

    let delta = user_looks::delta_over(looks::find("montaza-crimson").unwrap(), &cfg);
    let mut look = user_looks::UserLook::child(looks::find("montaza-crimson").unwrap(), delta, &[], "2026-12-01");
    look.format = 1;
    let file = look.to_text().unwrap();
    let texts = |lang| {
        with_language(Some(lang), || {
            let look = user_looks::parse(&file).unwrap();
            let again = user_looks::parse(&look.to_text().unwrap()).unwrap();
            assert_eq!(look, again);
            look.widgets.unwrap().iter().filter_map(|w| w.kind.locale().cloned()).collect::<Vec<_>>()
        })
    };
    assert!(texts(Lang::En).iter().all(|text| *text == TextOptions::default()));
    assert!(texts(Lang::Ar).iter().any(|text| text.calendar == Calendar::Both), "in Arabic they are what they were");
    // What someone chooses and saves today comes back as chosen.
    with_language(Some(Lang::En), || {
        cfg.desktop.widgets.items = vec![as_before(clock(ClockFace::Classic), false)];
        let delta = user_looks::delta_over(looks::find("montaza-crimson").unwrap(), &cfg);
        let look = user_looks::UserLook::child(looks::find("montaza-crimson").unwrap(), delta, &[], "2026-12-24");
        let widgets = user_looks::parse(&look.to_text().unwrap()).unwrap().widgets.unwrap();
        assert_eq!(text(&widgets[0]).calendar, Calendar::Both);
    });
}
