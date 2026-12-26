use mandara_i18n::with_language;

use super::*;
use crate::desktop_widgets::{DesktopWidgetsConfig, HadithWidget, JannahWidget, PrayerWidget, QuranWidget};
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
fn a_hijri_date_switched_back_is_left_to_the_language_again() {
    let western = DateTimeConfig { desktop_numerals: Numerals::Western, ..Default::default() };
    for (lang, chosen, by_itself) in [(Lang::En, DateTimeConfig::default(), false), (Lang::Ar, DateTimeConfig::default(), true), (Lang::Ar, western, false)] {
        let mut text = TextOptions::default();
        text.set_hijri_arabic(!by_itself, lang, &chosen);
        assert_eq!(text.hijri_in_arabic, Some(!by_itself), "{lang:?}");
        assert_eq!(text.following(&chosen).hijri_arabic(lang), !by_itself);
        text.set_hijri_arabic(by_itself, lang, &chosen);
        assert_eq!(text, TextOptions::default(), "{lang:?}");
    }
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

/// What a clock shows in `interface`: Eastern digits, its calendar and
/// whether a Hijri date is in Arabic.
fn seen(clock: &ClockWidget, interface: Lang) -> (bool, Calendar, bool) {
    let lang = clock.locale.lang(interface);
    (clock.eastern(lang), clock.calendar(lang), clock.locale.hijri_arabic(lang))
}

const AT_HOME: [Locale; 3] = [Locale::Arabic, Locale::Persian, Locale::Urdu];

#[test]
fn an_upgrade_changes_nothing_on_the_screen_where_hijri_dates_are_at_home() {
    for locale in AT_HOME {
        let interface = locale.lang();
        for face in ClockFace::ALL {
            for (numerals, calendar, hijri_in_arabic, language) in settings_of_version_1(&["", "ar", "en", "fa"]) {
                let mut old = clock(face);
                *old.kind.locale_mut().unwrap() = TextOptions { numerals, calendar, language: language.into(), hijri_in_arabic: Some(hijri_in_arabic) };
                // The Arabic face had Eastern digits unless Western ones were chosen.
                let mut before = seen(as_clock(&old), interface);
                before.0 |= face == ClockFace::Arabic && numerals == Numerals::Auto;
                for of_look in [false, true] {
                    let mut widget = old.clone();
                    widget.leave_to_language(interface, of_look);
                    assert_eq!(seen(as_clock(&widget), interface), before, "{locale:?} of a look: {of_look} {:?}", as_clock(&old));
                }
            }
        }
    }
}

/// Every setting a widget of version 1 could have.
fn settings_of_version_1<'a>(languages: &'a [&'a str]) -> impl Iterator<Item = (Numerals, Calendar, bool, &'a str)> {
    let calendars = Calendar::ALL.into_iter().filter(|calendar| *calendar != Calendar::Auto);
    Numerals::ALL.into_iter().flat_map(move |numerals| calendars.clone().flat_map(move |calendar| [true, false].into_iter().flat_map(move |arabic| languages.iter().map(move |language| (numerals, calendar, arabic, *language)))))
}

#[test]
fn an_upgraded_arabic_installation_follows_the_clock_plugin() {
    for locale in AT_HOME {
        let interface = locale.lang();
        let items: Vec<_> = ClockFace::ALL.into_iter().map(|face| as_before(clock(face), false)).collect();
        let mut cfg = installation(locale, items.clone());
        cfg.lock.widgets = crate::preauth::Widgets { version: 0, items, ..Default::default() };
        assert!(upgrade(&mut cfg));
        assert_eq!((cfg.desktop.widgets.version, cfg.lock.widgets.version), (WIDGETS_VERSION, WIDGETS_VERSION));
        assert_eq!(cfg.desktop.widgets.items, cfg.lock.widgets.items);
        let chosen = DateTimeConfig { desktop_numerals: Numerals::Western, desktop_calendar: Calendar::Hijri, ..Default::default() };
        for widget in &cfg.desktop.widgets.items {
            let shown = widget.clone().following(&chosen);
            assert_eq!(as_clock(&shown).calendar(interface), Calendar::Hijri, "{locale:?} {}", widget.id);
            assert!(!as_clock(&shown).eastern(interface), "{locale:?} {}", widget.id);
        }
    }
}

#[test]
fn what_is_chosen_after_the_upgrade_survives_another_language() {
    // The very values an older version wrote by itself.
    let mine: Vec<_> = ClockFace::ALL.into_iter().map(|face| as_before(clock(face), false)).collect();
    for (from, to) in [(Locale::Arabic, Locale::English), (Locale::Persian, Locale::German), (Locale::English, Locale::Arabic)] {
        let mut cfg = installation(from, mine.clone());
        cfg.lock.widgets = crate::preauth::Widgets { version: 0, items: mine.clone(), ..Default::default() };
        assert!(upgrade(&mut cfg));
        cfg.desktop.widgets.items = mine.clone();
        cfg.lock.widgets.items = mine.clone();
        // A profile saved now, and one of the person's own Looks.
        let profile = crate::profiles::Profile { name: "Mine".into(), description: String::new(), scope: Default::default(), saved: String::new(), paths: Vec::new(), config: toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap() };
        let parent = looks::find("montaza-crimson").unwrap();
        let file = with_language(Some(from.lang()), || user_looks::UserLook::child(parent, user_looks::delta_over(parent, &cfg), &[], "2026-12-25").to_text().unwrap());

        cfg.general.locale = to;
        assert!(!upgrade(&mut cfg), "{from:?} {to:?}");
        assert_eq!((&cfg.desktop.widgets.items, &cfg.lock.widgets.items), (&mine, &mine));
        let mut profile = profile;
        crate::profiles::set_path(&mut profile.config, "general.locale", Some(toml::Value::try_from(to).unwrap()));
        let back = crate::profiles::apply(&installation(to, Vec::new()), &profile).unwrap();
        assert_eq!((&back.desktop.widgets.items, &back.lock.widgets.items), (&mine, &mine));
        let look = with_language(Some(to.lang()), || user_looks::parse(&file).unwrap());
        let texts = |items: &[DesktopWidget]| items.iter().map(|w| text(w).clone()).collect::<Vec<_>>();
        assert_eq!(texts(&look.widgets.unwrap()), texts(&mine), "{from:?} {to:?}");
    }
}

#[test]
fn a_gregorian_prayer_widget_was_chosen_and_stays() {
    for locale in [Locale::English, Locale::Arabic, Locale::Urdu] {
        let mut prayer = PrayerWidget::default();
        prayer.locale.calendar = Calendar::Gregorian;
        let prayer = DesktopWidget { kind: WidgetKind::Prayer(prayer), ..Default::default() };
        let mut cfg = installation(locale, vec![as_before(prayer, false)]);
        assert!(upgrade(&mut cfg));
        assert_eq!(*text(&cfg.desktop.widgets.items[0]), TextOptions { calendar: Calendar::Gregorian, ..Default::default() });
    }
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
        // One in Arabic would have other digits by itself.
        set(ClockFace::Classic, Numerals::Western, Calendar::Gregorian, "ar", None),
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
        for locale in [Locale::English, Locale::Arabic, Locale::Persian] {
            let mut cfg = with_look(look.id, locale);
            assert!(upgrade(&mut cfg));
            let fresh = look.apply(&installation(locale, Vec::new()), LookOptions::default());
            assert_eq!(cfg.desktop.widgets.items, fresh.desktop.widgets.items, "{}", look.id);
            assert_eq!(user_looks::customized(&cfg, None), user_looks::Customized::No, "{}", look.id);
        }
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
    // In Arabic those digits stay Western, as they were.
    assert!(texts(Lang::Ar).iter().all(|text| text.calendar == Calendar::Auto && text.hijri_in_arabic.is_none()));
    assert!(texts(Lang::Ar).iter().any(|text| text.numerals == Numerals::Western));
    // What someone chooses and saves today comes back as chosen.
    with_language(Some(Lang::En), || {
        cfg.desktop.widgets.items = vec![as_before(clock(ClockFace::Classic), false)];
        let delta = user_looks::delta_over(looks::find("montaza-crimson").unwrap(), &cfg);
        let look = user_looks::UserLook::child(looks::find("montaza-crimson").unwrap(), delta, &[], "2026-12-24");
        let widgets = user_looks::parse(&look.to_text().unwrap()).unwrap().widgets.unwrap();
        assert_eq!(text(&widgets[0]).calendar, Calendar::Both);
    });
}

/// Config and Look file are brought forward each in the language of that
/// moment, which another one since must not make a change of the person's.
#[test]
fn another_language_after_the_upgrade_makes_no_copy_of_your_look() {
    let parent = looks::find("montaza-crimson").unwrap();
    for (from, to) in [(Locale::Arabic, Locale::English), (Locale::English, Locale::Arabic)] {
        let mut cfg = with_look(parent.id, from);
        cfg.desktop.widgets.items.push(as_before(clock(ClockFace::Classic), false));
        let mut look = user_looks::UserLook::child(parent, user_looks::delta_over(parent, &cfg), &[], "2026-12-01");
        look.format = 1;
        let file = look.to_text().unwrap();
        cfg.looks.active = look.id.clone();
        cfg.looks.print = user_looks::owned_print(&cfg);
        assert!(upgrade(&mut cfg));
        cfg.general.locale = to;
        let active = with_language(Some(to.lang()), || user_looks::parse(&file).unwrap());
        assert_eq!(user_looks::customized(&cfg, Some(&active)), user_looks::Customized::No, "{from:?} {to:?}");
        // One that had been changed before is still seen as changed.
        cfg.desktop.widgets.version = 1;
        cfg.looks.print = "older".into();
        upgrade(&mut cfg);
        assert_eq!(cfg.looks.print, "older");
    }
}

/// The Hadith, Qur'an and Jannah widgets as version 1 saved them, each with
/// something chosen: its size, digits and language.
fn verses_and_hadith() -> Vec<DesktopWidget> {
    let kinds = [
        WidgetKind::Hadith(HadithWidget { width: 612.0, collection: dw::HadithCollection::Muslim, ..Default::default() }),
        WidgetKind::Hadith(HadithWidget { layout: dw::HadithLayout::Collection, ..Default::default() }),
        WidgetKind::Quran(QuranWidget { text_size: 21.0, mark: false, ..Default::default() }),
        WidgetKind::Quran(QuranWidget { layout: dw::QuranLayout::Progress, ..Default::default() }),
        WidgetKind::Jannah(JannahWidget { layout: dw::JannahLayout::Quote, width: 540.0, ..Default::default() }),
        WidgetKind::Jannah(JannahWidget { mark: false, ..Default::default() }),
    ];
    let texts = Numerals::ALL.into_iter().flat_map(|numerals| ["", "ar", "en", "fa"].map(|language| (numerals, language)));
    texts
        .flat_map(|(numerals, language)| {
            kinds.clone().map(|kind| {
                let id = format!("{}-{numerals:?}-{language}", kind.id());
                let mut widget = as_before(DesktopWidget { id, kind, ..Default::default() }, false);
                let text = widget.kind.locale_mut().unwrap();
                (text.numerals, text.language) = (numerals, language.into());
                widget
            })
        })
        .collect()
}

/// `after` is `before`, to the eye and in all that was chosen.
fn assert_same_scripture(before: &[DesktopWidget], after: &[DesktopWidget], interface: Lang) {
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(after) {
        let (was, is) = (text(before), text(after));
        let lang = was.lang(interface);
        assert_eq!((is.numerals, &is.language), (was.numerals, &was.language), "{interface:?} {}", before.id);
        assert_eq!(is.calendar.or_of(lang, false), was.calendar.or_of(lang, false), "{interface:?} {}", before.id);
        let mut rest = after.clone();
        *rest.kind.locale_mut().unwrap() = was.clone();
        assert_eq!(&rest, before, "{interface:?}");
    }
}

/// They show no clock and no date: what is chosen for those would put
/// Western digits beside a reference in Arabic ones.
#[test]
fn verse_and_hadith_widgets_dont_take_the_clocks_digits() {
    for desktop_numerals in Numerals::ALL {
        let chosen = DateTimeConfig { desktop_numerals, desktop_calendar: Calendar::Hijri, ..Default::default() };
        for widget in verses_and_hadith() {
            assert_eq!(widget.clone().following(&chosen), widget, "{desktop_numerals:?}");
        }
    }
}

#[test]
fn verse_and_hadith_widgets_pass_through_the_upgrade_unchanged() {
    let before = verses_and_hadith();
    for locale in [Locale::English, Locale::German, Locale::Arabic, Locale::Persian, Locale::Urdu] {
        // Through the file an older version wrote.
        let old = toml::to_string(&installation(locale, before.clone())).unwrap();
        let mut cfg: ShellConfig = toml::from_str(&old).unwrap();
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.desktop.widgets.version, WIDGETS_VERSION);
        assert_same_scripture(&before, &cfg.desktop.widgets.items, locale.lang());
        let mut again: ShellConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
        assert!(!upgrade(&mut again), "once");
        assert_eq!(again.desktop.widgets.items, cfg.desktop.widgets.items);
    }
}

/// A Look holds clocks and the like, never these: applying one, saved now or
/// by an older version, leaves them on the desktop as they are.
#[test]
fn a_look_leaves_verse_and_hadith_widgets_as_they_are() {
    let parent = looks::find("montaza-crimson").unwrap();
    let ours = verses_and_hadith();
    for locale in [Locale::English, Locale::Arabic] {
        with_language(Some(locale.lang()), || {
            let mut cfg = installation(locale, ours.clone());
            upgrade(&mut cfg);
            let ours = std::mem::take(&mut cfg.desktop.widgets.items);
            cfg.desktop.widgets.items = [vec![clock(ClockFace::Classic)], ours.clone()].concat();
            let mut look = user_looks::UserLook::child(parent, user_looks::delta_over(parent, &cfg), &[], "2026-12-25");
            assert_eq!(look.format, user_looks::FORMAT, "with widgets it is written in the newest format");
            for format in [user_looks::FORMAT, 2, 1] {
                look.format = format;
                let look = user_looks::parse(&look.to_text().unwrap()).unwrap();
                assert_eq!(look.format, user_looks::FORMAT);
                assert_eq!(look.widgets.as_deref().map(|w| w.iter().map(|w| w.id.as_str()).collect::<Vec<_>>()), Some(vec!["clock-classic"]));
                let applied = look.apply(&cfg, LookOptions::default()).unwrap();
                let kept: Vec<_> = applied.desktop.widgets.items.into_iter().filter(|w| !user_looks::portable_kind(&w.kind)).collect();
                assert_eq!(kept, ours, "{locale:?} {format}");
            }
        });
    }
}
