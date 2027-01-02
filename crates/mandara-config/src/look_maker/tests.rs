use super::*;
use crate::user_looks as ul;
use std::collections::HashSet;

const MOODS: [Option<Mood>; 7] =
    [None, Some(Mood::Calm), Some(Mood::Lively), Some(Mood::Focused), Some(Mood::Elegant), Some(Mood::Playful), Some(Mood::Retro)];

fn seeds(n: u64) -> impl Iterator<Item = u64> {
    (0..n).map(|i| variation(7, i))
}

/// Wishes drawn at random too, so odd combinations are tried.
fn some_wishes(seed: u64) -> Wishes {
    let mut d = Dice::new(seed, "test wishes");
    let mut w = Wishes { mood: d.pick(&MOODS), ..Wishes::default() };
    w.dark = d.pick(&[None, Some(true), Some(false)]);
    w.colors = d.pick(&[None, Some(Colors::Blues), Some(Colors::Golds), Some(Colors::Grays), Some(Colors::Wallpaper)]);
    w.wallpaper = Some((0.1, 200.0));
    w.place = d.pick(&[None, Some(Place::Top), Some(Place::Bottom), Some(Place::Side), Some(Place::Hidden)]);
    w.amount = d.pick(&[None, Some(Amount::Nothing), Some(Amount::Clock), Some(Amount::Few), Some(Amount::Everything)]);
    w.corners = d.pick(&[None, Some(Corners::Sharp), Some(Corners::Round)]);
    w.feel = d.pick(&[None, Some(Feel::Quick), Some(Feel::Bouncy)]);
    if d.chance(0.4) {
        w.own.bar = Some(d.pick(&Bar::ALL));
        w.own.position = d.pick(&[None, Some(BarPosition::Bottom), Some(BarPosition::Right)]);
        w.own.chroma = Some(d.within((0.0, CHROMA_MAX)));
        w.own.visualizer = d.pick(&[None, Some(LookVisualizer::Wave), Some(LookVisualizer::Framed)]);
        w.own.monitor = d.pick(&[None, Some(true)]);
    }
    w
}

#[test]
fn a_seed_always_gives_the_same_look_and_every_seed_another() {
    let open = Wishes::default();
    let mut all = HashSet::new();
    for seed in seeds(2000) {
        let made = make(seed, &open);
        assert_eq!(made, make(seed, &open));
        all.insert(format!("{:?}", made.def));
    }
    assert_eq!(all.len(), 2000, "no two seeds share a look");
}

#[test]
fn answers_are_kept_and_leave_the_rest_alone() {
    for seed in seeds(300) {
        for mood in MOODS {
            let open = Wishes { mood, ..Wishes::default() };
            let free = make(seed, &open).def;
            let mut w = open;
            w.answer_colors(Some(Colors::Blues));
            let blue = make(seed, &w).def;
            assert!((195.0..=262.0).contains(&blue.seed.2));
            assert!(!matches!(blue.variant, SchemeVariant::Expressive | SchemeVariant::FruitSalad), "these turn the hue away");
            assert_eq!((blue.bar, blue.clock, blue.components, blue.motion, blue.dark), (free.bar, free.clock, free.components, free.motion, free.dark));

            let mut w = open;
            w.answer_place(Some(Place::Side));
            assert!(make(seed, &w).def.position().is_vertical());
            w.answer_place(Some(Place::Bottom));
            assert_eq!(make(seed, &w).def.position(), BarPosition::Bottom);
            w.answer_place(Some(Place::Hidden));
            assert!(make(seed, &w).def.auto_hide.is_some());
            w.answer_place(Some(Place::Top));
            let top = make(seed, &w).def;
            assert_eq!((top.position(), top.auto_hide), (BarPosition::Top, None));

            let mut w = open;
            w.answer_amount(Some(Amount::Nothing));
            let bare = make(seed, &w).def;
            assert_eq!((bare.clock, bare.now_playing, bare.calendar, bare.monitor, bare.visualizer), (None, None, None, None, LookVisualizer::None));
            w.dark = Some(false);
            assert!(!make(seed, &w).def.dark);
        }
    }
}

#[test]
fn what_you_set_wins_over_the_answers_before_it() {
    let mut w = Wishes::default();
    w.answer_colors(Some(Colors::Reds));
    w.answer_corners(Some(Corners::Round));
    w.answer_place(Some(Place::Top));
    w.own = Own {
        hue: Some(200.0),
        chroma: Some(0.12),
        bar: Some(Bar::Plain(BarLayout::Notch)),
        position: Some(BarPosition::Bottom),
        radius: Some(0.0),
        components: Some(ComponentPreset::Glass),
        motion: Some(Motion::Tide),
        clock: Some(Some(ClockFace::Arabic)),
        display_font: Some("Inter"),
        music: Some(true),
        calendar: Some(false),
        monitor: Some(false),
        visualizer: Some(LookVisualizer::None),
        ..Own::default()
    };
    for seed in seeds(50) {
        let l = make(seed, &w).def;
        assert_eq!((l.seed.1, l.seed.2, l.variant), (0.12, 200.0, SchemeVariant::Fidelity));
        assert_eq!((l.layout(), l.position()), (BarLayout::Notch, BarPosition::Bottom));
        assert_eq!((l.radius_scale, l.components, l.motion), (0.0, ComponentPreset::Glass, Some(Motion::Tide)));
        assert_eq!((l.clock.map(|c| c.0), l.display_font), (Some(ClockFace::Arabic), "Inter"));
        assert!(l.now_playing.is_some() && l.calendar.is_none());
    }
    // Answering again takes them back.
    w.answer_corners(Some(Corners::Round));
    assert_eq!((w.own.radius, w.own.components), (None, None));
    assert!(make(1, &w).def.radius_scale > 1.2);
}

#[test]
fn parts_of_the_desktop_never_cover_each_other() {
    for seed in seeds(3000) {
        for mood in MOODS {
            let w = Wishes { mood, ..Wishes::default() };
            let desk = draw_desk(seed, &w, &Voice::draw(seed, &w));
            let at = arrange(&desk, false);
            assert!(at.fits(&desk), "{desk:?} → {at:?}");
            assert_eq!((at.clock.is_some(), at.music.is_some(), at.calendar.is_some(), at.monitor.is_some()), (desk.clock.is_some(), desk.music, desk.calendar, desk.monitor));
        }
    }
    // Every combination you can set by hand has a place for each part too.
    for face in clock_faces().map(Some).chain([None]) {
        for n in 0..8u8 {
            for visualizer in [LookVisualizer::None, LookVisualizer::Wave, LookVisualizer::Mirrored, LookVisualizer::Framed] {
                let desk = Desk { clock: face, music: n & 1 > 0, calendar: n & 2 > 0, monitor: n & 4 > 0, visualizer };
                for centred in [false, true] {
                    let at = arrange(&desk, centred);
                    assert!(at.fits(&desk), "{desk:?} → {at:?}");
                }
            }
        }
    }
}

#[test]
fn a_made_look_passes_every_check_and_shows_what_was_made() {
    for seed in seeds(120) {
        let made = make(seed, &some_wishes(seed));
        let mut look = made.look(&made.name, false, "2026-12-28");
        look.id = "made".into();
        let text = look.to_text().unwrap();
        let read = ul::parse(&text).unwrap_or_else(|e| panic!("{made:?}: {e:#}\n{text}"));
        assert_eq!(read, look, "nothing is lost in the file");

        // On a setup with choices of its own.
        let mut mine = ShellConfig::default();
        mine.motion.damping = 99.0;
        mine.bar_mut().height = 61.0;
        let c = read.apply(&mine, LookOptions::default()).unwrap();
        let l = &made.def;
        assert_eq!((c.bar().layout, c.bar().position), (l.layout(), l.position()), "{made:?}");
        // As a file holds it: a color in eight bits a channel.
        let written = |source: &mandara_theme::ThemeSource| toml::Value::try_from(source).unwrap();
        assert_eq!(written(&c.theme.source), written(&l.theme_source(&mine, LookOptions::default())));
        assert_eq!(c.theme.mode.is_dark(), l.dark);
        assert_eq!((c.typography.display_font.as_str(), c.style.radius_scale), (l.display_font, l.radius_scale));
        let motion = l.motion.unwrap().values();
        assert_eq!((c.motion.stiffness, c.motion.damping, c.motion.mass, c.motion.speed), (motion.stiffness, motion.damping, motion.mass, motion.speed), "{made:?}");
        let kinds = |c: &[crate::desktop_widgets::DesktopWidget]| c.iter().map(|w| format!("{:?} {:?}", w.kind.id(), w.place.anchor)).collect::<Vec<_>>();
        let look_ids: Vec<&str> = c.looks.widgets.iter().map(|w| w.id.as_str()).collect();
        let placed: Vec<_> = c.desktop.widgets.items.iter().filter(|w| look_ids.contains(&w.id.as_str())).cloned().collect();
        let mut want = made.widgets.clone();
        if mine.general.locale.is_rtl() {
            want.iter_mut().for_each(looks::mirror);
        }
        assert_eq!(kinds(&placed), kinds(&want), "{made:?}");
        // The items made for it are on the bar, their plugins on.
        assert_eq!([&c.bar().left, &c.bar().center, &c.bar().right].map(|z| z.iter().map(String::as_str).collect::<Vec<_>>()), made.items, "{made:?}");
        for id in made.items.iter().flatten().filter(|id| looks::OPT_IN_ITEMS.contains(id)) {
            assert!(c.plugins.enabled.iter().any(|e| e == id) && !c.plugins.disabled.iter().any(|d| d == id), "{id}: {made:?}");
        }
    }
}

/// Other items leave the rest of the Look alone, and the ones you placed on
/// the bar yourself stay with whatever a made Look brings.
#[test]
fn the_bars_items_change_alone_and_yours_stay() {
    let mut mine = ShellConfig::default();
    mine.bar_mut().right.insert(0, "my-own-plugin".into());
    let mut changed = 0;
    for seed in seeds(60) {
        let made = make(seed, &Wishes::default());
        let other = make(seed, &Wishes { own: Own { items: 7, ..Own::default() }, ..Wishes::default() });
        assert_eq!((&made.def, made.bar, &made.name), (&other.def, other.bar, &other.name));
        changed += usize::from(made.items != other.items);
        let mut look = made.look("Mine", false, "2026-12-28");
        look.id = "mine".into();
        let c = look.apply(&mine, LookOptions::default()).unwrap();
        let zones = [&c.bar().left, &c.bar().center, &c.bar().right];
        assert_eq!(zones.iter().flat_map(|z| z.iter()).filter(|id| *id == "my-own-plugin").count(), 1, "{made:?}");
    }
    assert!(changed > 50, "only {changed} of 60");
}

#[test]
fn your_own_component_designs_can_stay() {
    let made = make(3, &Wishes { corners: Some(Corners::Sharp), ..Wishes::default() });
    let mut mine = ShellConfig::default();
    mine.looks.keep_components = true;
    ComponentPreset::Playful.apply(&mut mine.style);
    let c = made.look("", true, "").apply(&mine, LookOptions::default()).unwrap();
    assert_eq!(c.style.button_design, mine.style.button_design);
    assert!(c.looks.keep_components);
}

#[test]
fn trying_one_on_saves_nothing_and_goes_back() {
    let night = looks::find("night-frame").unwrap();
    let before = night.apply(&ShellConfig::default(), LookOptions::default());
    let first = make(1, &Wishes::default());
    let on = try_on(&first.look("First", false, ""), &before).unwrap();
    assert_eq!(on.looks.active, TRIAL_ID);
    assert!(!ul::valid_id(TRIAL_ID), "no file can have this id");
    assert_eq!(trying(&on).map(|t| (t.back.as_str(), t.name.as_str())), Some(("night-frame", "First")));

    // Whatever changes meanwhile is not kept, by the watcher or a switch.
    let mut changed = on.clone();
    changed.style.radius_scale = 1.9;
    assert_eq!(ul::customized(&changed, None), ul::Customized::No);
    let dir = std::env::temp_dir().join(format!("mandara-look-maker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(ul::keep_changes_in(&dir, &changed, "").unwrap(), None);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was written");
    std::fs::remove_dir(&dir).unwrap();

    // Another one after it still goes back to what was there first.
    let second = try_on(&make(2, &Wishes::default()).look("Second", false, ""), &changed).unwrap();
    assert_eq!(trying(&second).unwrap().back, "night-frame");
    let back = put_back(&second).unwrap();
    assert_eq!((back.looks.active.as_str(), back.looks.trial.is_some()), ("night-frame", false));
    assert_eq!(ul::customized(&back, None), ul::Customized::No);
    assert_eq!((&back.theme.source, back.style.radius_scale, back.bar().position), (&before.theme.source, before.style.radius_scale, before.bar().position));

    // A Look you pick yourself ends it, and the file keeps it.
    assert_eq!(night.apply(&second, LookOptions::default()).looks.trial, None);
    let text = toml::to_string(&second).unwrap();
    let read: ShellConfig = toml::from_str(&text).unwrap();
    // (A color is written as the hex it shows.)
    let said = |t: &Option<Trial>| toml::to_string(t.as_ref().unwrap()).unwrap();
    assert_eq!(said(&read.looks.trial), said(&second.looks.trial));
    assert!(put_back(&before).is_err());
}

/// Whatever the Look you had held, or you changed on it, is back, though
/// its file is gone; the trial says all of it, so a restart in between
/// changes nothing.
#[test]
fn putting_it_back_brings_back_the_very_setup() {
    let mut before = looks::find("night-frame").unwrap().apply(&ShellConfig::default(), LookOptions::default());
    before.style.radius_scale = 1.9;
    before.motion.speed = 1.3;
    before.motion.choreography.stagger = 0.4;
    before.hot_corners.enabled = true;
    before.wallpaper.path = Some("/tmp/a.png".into());
    before.theme.source = ThemeSource::Wallpaper { path: "/tmp/a.png".into(), variant: SchemeVariant::Monochrome, seed: 2 };
    for active in ["night-frame", "a-look-deleted-meanwhile"] {
        before.looks.active = active.into();
        let made = make(5, &Wishes { own: Own { motion: Some(Motion::Bouncy), ..Own::default() }, ..Wishes::default() });
        let on = try_on(&made.look("Tried", false, ""), &before).unwrap();
        assert_ne!(ul::projection(&on), ul::projection(&before));
        let on: ShellConfig = toml::from_str(&toml::to_string(&on).unwrap()).unwrap();
        let back = put_back(&on).unwrap();
        assert_eq!(ul::projection(&back), ul::projection(&before));
        assert_eq!(back.theme.source, before.theme.source);
        assert_eq!(back.looks.active, if active == "night-frame" { active } else { "" });
        assert_eq!(ul::customized(&back, None), ul::Customized::No);
    }
}

/// A widget kept to one display is on that display again, not on all.
#[test]
fn putting_it_back_leaves_widgets_on_their_displays() {
    let mut before = looks::find("night-frame").unwrap().apply(&ShellConfig::default(), LookOptions::default());
    let count = ul::portable_widgets(&mut before).count();
    assert!(count > 0);
    let shown = |cfg: &ShellConfig| cfg.desktop.widgets.items.iter().map(|w| w.place.displays.clone()).collect::<Vec<_>>();
    let there_and_back = |before: &ShellConfig| {
        let on = try_on(&make(5, &Wishes::default()).look("Tried", false, ""), before).unwrap();
        assert!(on.desktop.widgets.items.iter().all(|w| w.place.displays.is_empty()));
        put_back(&toml::from_str(&toml::to_string(&on).unwrap()).unwrap()).unwrap()
    };
    assert_eq!(shown(&there_and_back(&before)), shown(&before));
    ul::portable_widgets(&mut before).last().unwrap().place.displays = vec!["DP-1".into()];
    let back = there_and_back(&before);
    assert_eq!(shown(&back), shown(&before));
    assert_eq!(ul::customized(&back, None), ul::Customized::No);
}

/// A preset is its spring and how things enter: a made Look brings both.
#[test]
fn a_look_brings_all_of_its_motion() {
    for motion in Motion::ALL {
        let made = make(3, &Wishes { own: Own { motion: Some(motion), ..Own::default() }, ..Wishes::default() });
        let look = made.look("Moves", false, "");
        let c = ul::parse(&look_text(&look)).unwrap().apply(&ShellConfig::default(), LookOptions::default()).unwrap();
        assert_eq!(c.motion.preset(), Some(motion));
        assert_eq!(c.motion.choreography, motion.values().choreography);
    }
}

fn look_text(look: &UserLook) -> String {
    UserLook { id: "moves".into(), ..look.clone() }.to_text().unwrap()
}

#[test]
fn names_are_plain() {
    let made = make(9, &Wishes { colors: Some(Colors::Golds), ..Wishes::default() });
    assert_eq!(made.name.split(' ').count(), 2, "{}", made.name);
    assert_eq!(made.look("  My\u{7} evening ", false, "").name, "My evening");
    assert_eq!(made.look("   ", false, "").name, made.name);
    assert_eq!(made.look(&"x".repeat(200), false, "").name.chars().count(), ul::MAX_NAME_CHARS);
}

#[test]
fn a_look_of_yours_gives_your_motion_and_dock_back() {
    let mut mine = ShellConfig::default();
    (mine.motion.stiffness, mine.motion.speed) = (333.0, 1.4);
    let before = looks::before_snapshot(&mine, "").unwrap();
    for seed in seeds(40) {
        let made = make(seed, &Wishes::default());
        let on = made.look(&made.name, false, "").apply(&mine, LookOptions::default()).unwrap();
        assert_ne!(on.motion, mine.motion);
        let back = looks::restore(&on, &before).unwrap();
        assert_eq!((&back.motion, &back.launcher.look, &back.hot_corners), (&mine.motion, &mine.launcher.look, &mine.hot_corners), "{made:?}");
        // A look with no motion of its own leaves yours.
        let plain = looks::LOOKS.iter().find(|l| l.motion.is_none()).unwrap().apply(&on, LookOptions::default());
        assert_eq!(plain.motion, mine.motion);
    }
}

#[test]
fn a_look_is_named_after_the_color_it_shows() {
    let green = Wishes { own: Own { hue: Some(145.0), chroma: Some(0.16), variant: Some(SchemeVariant::Expressive), ..Own::default() }, ..Wishes::default() };
    let gray = Wishes { own: Own { hue: Some(250.0), variant: Some(SchemeVariant::Monochrome), ..Own::default() }, ..Wishes::default() };
    // About three names in five start with the color.
    let named = |w: &Wishes, words: &[&str]| seeds(60).filter(|&seed| words.contains(&make(seed, w).name.split(' ').next().unwrap())).count();
    assert_eq!(named(&green, &["Fern", "Mint", "Emerald", "Basil", "Clover"]), 0, "Expressive turns green away");
    assert!(named(&gray, &["Slate", "Charcoal", "Basalt", "Graphite", "Pewter", "Chalk", "Pearl", "Limestone", "Ivory", "Silver"]) > 20);
}

#[test]
fn names_are_two_different_words_and_rarely_the_same() {
    let accent = |hue: f32| Color::oklch(0.7, 0.14, hue);
    let mut seen = std::collections::HashSet::new();
    for roll in 1..=600 {
        let name = two_words(roll, accent(roll as f32 % 360.0), roll % 2 == 0);
        let words: Vec<&str> = name.split(' ').collect();
        assert!(words.len() == 2 && words[0] != words[1], "{name}");
        assert!(name.chars().count() <= ul::MAX_NAME_CHARS);
        seen.insert(name);
    }
    assert!(seen.len() > 540, "{} of 600", seen.len());
    // Every word once: a color or a tone is never also a thing.
    let all: Vec<&str> = THINGS.iter().chain(&DARK_TONES).chain(&LIGHT_TONES).copied().chain((0..36).flat_map(|h| color_words(accent(h as f32 * 10.0), true)).copied().collect::<std::collections::BTreeSet<_>>()).collect();
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len());
}

#[test]
fn a_taken_name_gives_way_to_another() {
    let made = make(5, &Wishes::default());
    let mut taken = vec![made.name.to_uppercase()];
    for _ in 0..20 {
        let name = made.another_name(5, &taken);
        assert!(!taken.iter().any(|t| t.eq_ignore_ascii_case(&name)), "{name}");
        assert_eq!(name.split(' ').count(), 2);
        taken.push(name);
    }
}

/// What the Look before it, or you, put on the desktop is out of the way
/// while a made Look is on, and back after it.
#[test]
fn nothing_of_the_desktop_before_stays_on_it() {
    use crate::desktop_widgets::{NoteWidget, PhotoWidget, WeatherWidget, WidgetKind};
    let mut mine = looks::find("night-frame").unwrap().apply(&ShellConfig::default(), LookOptions::default());
    for kind in [WidgetKind::Weather(WeatherWidget::default()), WidgetKind::Note(NoteWidget::default()), WidgetKind::Photo(PhotoWidget::default())] {
        mine.desktop.widgets.add(DesktopWidget { kind, ..DesktopWidget::default() });
    }
    let kinds = |c: &ShellConfig| c.desktop.widgets.items.iter().map(|w| w.kind.id().to_string()).collect::<Vec<_>>();
    let yours = |c: &ShellConfig| kinds(c).into_iter().filter(|k| ["weather", "note", "photo"].contains(&k.as_str())).count();
    assert_eq!(yours(&mine), 3);
    let on = try_on(&make(1, &Wishes::default()).look("First", false, ""), &mine).unwrap();
    let made = make(2, &Wishes::default());
    let on = try_on(&made.look("Second", false, ""), &on).unwrap();
    assert_eq!(on.desktop.widgets.items.len(), made.widgets.len(), "only its own: {:?}", kinds(&on));
    // Also after a restart in between.
    let on: ShellConfig = toml::from_str(&toml::to_string(&on).unwrap()).unwrap();
    let back = put_back(&on).unwrap();
    assert_eq!(kinds(&back), kinds(&mine));
    // And when another Look follows instead.
    let next = looks::LOOKS[0].apply(&on, LookOptions::default());
    assert_eq!(yours(&next), 3, "{:?}", kinds(&next));
}

/// A look of yours is deleted while another is tried on: what you had put on
/// its desktop is yours, and there when you go back.
#[test]
fn a_note_of_a_deleted_look_is_back_too() {
    use crate::desktop_widgets::{NoteWidget, WidgetKind};
    let mut mine = make(3, &Wishes::default()).look("Mine", false, "").apply(&ShellConfig::default(), LookOptions::default()).unwrap();
    mine.looks.active = "a-look-of-mine".into();
    mine.desktop.widgets.add(DesktopWidget { kind: WidgetKind::Note(NoteWidget::default()), ..DesktopWidget::default() });
    let notes = |c: &ShellConfig| c.desktop.widgets.items.iter().filter(|w| w.kind.id() == "note").count();
    let mut on = try_on(&make(4, &Wishes::default()).look("Other", false, ""), &mine).unwrap();
    assert_eq!(notes(&on), 0);
    looks::aside::forget(&mut on, "a-look-of-mine");
    let back = put_back(&on).unwrap();
    assert_eq!((notes(&back), back.looks.active.as_str(), back.looks.whole_desktop), (1, "", false));
    // Deleted while a ready-made look is on: there at once, and that look
    // stays on.
    let mut plain = looks::LOOKS[0].apply(&mine, LookOptions::default());
    assert_eq!(notes(&plain), 0);
    looks::aside::forget(&mut plain, "a-look-of-mine");
    assert_eq!((notes(&plain), plain.looks.active.as_str()), (1, looks::LOOKS[0].id));
}

/// The bar's details and a dock between its pills arrive as they were drawn,
/// whatever your own bar and dock are like.
#[test]
fn a_made_bar_arrives_as_it_was_drawn() {
    use crate::schema::BarPillRows;
    let mut odd = ShellConfig::default();
    let bar = odd.bar_mut();
    (bar.pill_rows, bar.shadow, bar.tint, bar.rim_width, bar.item_capsules, bar.floating_frame) = (BarPillRows::Double, !bar.shadow, 0.33, 3.0, !bar.item_capsules, !bar.floating_frame);
    let mut dockless = ShellConfig::default();
    dockless.plugins.enabled.push(crate::dock::DOCK_PLUGIN_ID.into());
    let details = |c: &ShellConfig| {
        let t = crate::profiles::to_table(c).unwrap();
        looks::WHOLE_BAR_PATHS.iter().map(|p| crate::profiles::get_path(&t, &crate::profiles::bar_path(c, p)).cloned().unwrap()).collect::<Vec<_>>()
    };
    let (mut rows, mut docks) = (0, 0);
    let pills = Wishes { own: Own { bar: Some(Bar::Plain(BarLayout::FloatingPills)), ..Own::default() }, ..Wishes::default() };
    for wishes in [Wishes::default(), pills] {
        for seed in seeds(120) {
            let made = make(seed, &wishes);
            let look = ul::parse(&look_text(&made.look("Drawn", false, ""))).unwrap();
            let [fresh, over, with_dock] = [&ShellConfig::default(), &odd, &dockless].map(|c| look.apply(c, LookOptions::default()).unwrap());
            assert_eq!(details(&fresh), details(&over), "{made:?}");
            rows += usize::from(fresh.bar().pill_rows != BarPillRows::Single);
            assert_eq!(fresh.dock.share_bar_edge, made.shares_edge() && fresh.dock_inline_blocker(None).is_none());
            for c in [&fresh, &over, &with_dock] {
                if c.dock.share_bar_edge {
                    docks += 1;
                    assert!(c.dock_enabled(), "{made:?}");
                    assert_eq!(c.dock_inline_blocker(None), None, "{made:?}");
                }
            }
        }
    }
    assert!(rows > 20 && docks > 20, "{rows} {docks}");
}

/// Every surface it dresses is as you had it once it is off, though you
/// changed one meanwhile.
#[test]
fn every_surface_comes_back() {
    let mut mine = ShellConfig::default();
    (mine.dock.opacity, mine.panels.opacity, mine.sidebar.look.radius) = (0.45, 0.9, 7.0);
    mine.lock.clock_scale = 1.4;
    let before = looks::before_snapshot(&mine, "").unwrap();
    let dressed = || looks::WHOLE_PATHS.iter().chain(looks::WHOLE_BAR_PATHS);
    let whole = |c: &ShellConfig| {
        let t = crate::profiles::to_table(c).unwrap();
        dressed().map(|p| crate::profiles::get_path(&t, &crate::profiles::bar_path(c, p)).cloned()).collect::<Vec<_>>()
    };
    for seed in seeds(60) {
        let mut on = make(seed, &Wishes::default()).look("On", false, "").apply(&mine, LookOptions::default()).unwrap();
        assert_ne!(whole(&on), whole(&mine));
        on.panels.opacity = 0.77;
        (on.bar_mut().pill_rows, on.bar_mut().tint) = (crate::schema::BarPillRows::Auto, 0.41);
        for ((path, back), was) in dressed().zip(whole(&looks::restore(&on, &before).unwrap())).zip(whole(&mine)) {
            assert_eq!(back, was, "{path}");
        }
        let (after, straight) = (looks::LOOKS[0].apply(&on, LookOptions::default()), looks::LOOKS[0].apply(&mine, LookOptions::default()));
        for ((path, after), straight) in dressed().zip(whole(&after)).zip(whole(&straight)) {
            assert_eq!(after, straight, "{path}");
        }
    }
}

/// What your corners do and where notifications pop up stay yours, also over
/// a parent that sets them, and no made Look carries them.
#[test]
fn your_corners_and_notifications_stay() {
    use crate::{alerts::ToastPosition, desktop::CornerAction};
    let mut mine = ShellConfig::default();
    mine.hot_corners.enabled = true;
    mine.hot_corners.top_left.action = CornerAction::Overview;
    mine.notifications.position = ToastPosition::BottomLeft;
    let hidden = Wishes { place: Some(Place::Hidden), ..Wishes::default() };
    let dressed = |c: &ShellConfig| {
        let t = crate::profiles::to_table(c).unwrap();
        looks::WHOLE_PATHS.iter().map(|p| crate::profiles::get_path(&t, p).cloned()).collect::<Vec<_>>()
    };
    let (mut parents, mut styled) = (std::collections::HashSet::new(), 0);
    for wishes in [hidden, Wishes::default()] {
        for seed in seeds(120) {
            let made = make(seed, &wishes);
            let look = made.look("Mine", false, "");
            parents.insert(look.parent.clone());
            assert!(!look.sets("hot_corners") && !look.sets("notifications.position"));
            let on = look.apply(&mine, LookOptions::default()).unwrap();
            assert_eq!((&on.hot_corners, on.notifications.position), (&mine.hot_corners, mine.notifications.position), "{}", look.parent);
            // Every surface is as it was drawn, notifications too.
            let mut drawn = made.def.apply(&ShellConfig::default(), LookOptions::default());
            art::finish(&mut drawn, &made.def, &made.voice, made.seed);
            made.elements.dress(&mut drawn);
            drawn.dock.share_bar_edge = on.dock.share_bar_edge;
            styled += usize::from(on.notifications.opacity != mine.notifications.opacity || on.notifications.compact != mine.notifications.compact);
            for ((path, on), drawn) in looks::WHOLE_PATHS.iter().zip(dressed(&on)).zip(dressed(&drawn)) {
                assert_eq!(on, drawn, "{path}");
            }
        }
    }
    assert!(styled > 60, "{styled}");
    assert!(parents.contains("zen") && parents.contains("antoniadis-garden"), "{parents:?}");
}

/// A Look has its own widgets however many of yours come back with it; what
/// finds no room waits aside.
#[test]
fn a_full_desktop_leaves_room_for_the_next_looks_widgets() {
    use crate::desktop_widgets::{NoteWidget, WidgetKind, ranges::MAX_WIDGETS};
    let note = || DesktopWidget { kind: WidgetKind::Note(NoteWidget::default()), ..DesktopWidget::default() };
    let with_clock = looks::find("night-frame").unwrap();
    let mut mine = with_clock.apply(&ShellConfig::default(), LookOptions::default());
    let placed = mine.desktop.widgets.items.len();
    assert!(placed > 0);
    while mine.desktop.widgets.items.len() < MAX_WIDGETS {
        mine.desktop.widgets.add(note());
    }
    let mut on = try_on(&make(1, &Wishes::default()).look("First", false, ""), &mine).unwrap();
    on.desktop.widgets.add(note());
    let next = with_clock.apply(&on, LookOptions::default());
    let (looks, notes): (Vec<_>, Vec<_>) = next.desktop.widgets.items.iter().partition(|w| ul::portable_kind(&w.kind));
    assert_eq!((looks.len(), notes.len()), (placed, MAX_WIDGETS - placed));
    assert_eq!(next.desktop.widgets.aside.iter().map(|a| a.widgets.len()).sum::<usize>(), 1);
    // Going back to the full desktop: each widget is there once, the new
    // note aside.
    let before = looks::before_snapshot(&ShellConfig { looks: Default::default(), ..mine.clone() }, "").unwrap();
    let back = looks::restore(&on, &before).unwrap().desktop.widgets;
    let ids = |list: &[DesktopWidget]| list.iter().map(|w| w.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&back.items), ids(&mine.desktop.widgets.items));
    let new = on.desktop.widgets.items.last().unwrap().id.clone();
    assert_eq!(back.aside.iter().flat_map(|a| ids(&a.widgets)).collect::<Vec<_>>(), [new]);
}

/// The bold tonal direction has the full character: opaque blocks, grouped
/// lists, badges, a filled display and strips.
#[test]
fn a_tonal_look_is_made_of_bold_blocks() {
    let of = |own: Own| Wishes { own: Own { art: Some(Art::Tonal), ..own }, ..Wishes::default() };
    let (mut strips, mut mixed) = (0, 0);
    for seed in seeds(80) {
        let made = make(seed, &of(Own::default()));
        let look = ul::parse(&look_text(&made.look("Bold", false, ""))).unwrap();
        // Over a setup that has other ones.
        let mut mine = ShellConfig::default();
        (mine.typography.display_weight, mine.typography.display_scale) = (300, 0.9);
        let c = look.apply(&mine, LookOptions::default()).unwrap();
        assert_eq!((c.style.tile_design, c.style.press_feedback), (crate::components::TileDesign::Morph, crate::components::PressFeedback::Ripple));
        assert_ne!(c.style.list_design, crate::components::ListDesign::Classic);
        assert_ne!(c.style.badge_shape, crate::components::BadgeShape::Classic);
        assert_eq!((c.osd.design, c.panels.opacity, c.motion.preset()), (crate::alerts::OsdDesign::Filled, 1.0, Some(Motion::Expressive)));
        let type_of = |t: &crate::TypographyConfig| (t.display_weight, t.display_scale);
        assert_eq!(type_of(&c.typography), made.elements.display.unwrap_or((0, 1.0)), "never yours");
        strips += usize::from(c.notifications.design == crate::alerts::NotificationDesign::Strip);
        mixed += usize::from(c.style.badge_shape == crate::components::BadgeShape::Mixed);
        // And the next Look gives yours back.
        let next = looks::LOOKS[0].apply(&c, LookOptions::default());
        assert_eq!((type_of(&next.typography), next.osd.design, next.notifications.design), (type_of(&mine.typography), mine.osd.design, mine.notifications.design));
        assert_eq!(next.style.list_design, crate::components::ListDesign::Classic);
        // Designs you chose yourself stay.
        let own = make(seed, &of(Own { components: Some(ComponentPreset::Minimal), ..Own::default() })).look("Own", false, "").apply(&mine, LookOptions::default()).unwrap();
        assert_eq!(ComponentPreset::current(&own.style), Some(ComponentPreset::Minimal));
    }
    assert!(strips > 50 && strips < 80 && mixed > 20, "{strips} {mixed}");
}

/// The other directions have one of them now and then, never against their
/// character, and a seed they leave alone makes a file older versions read.
#[test]
fn other_directions_have_single_elements_now_and_then() {
    let mut met = [0; 7];
    let (mut plain, mut all) = (0, 0);
    for seed in seeds(1500) {
        let made = make(seed, &Wishes::default());
        if made.language().is_material() {
            continue;
        }
        all += 1;
        let e = made.elements;
        let has = [e.list.is_some(), e.tile.is_some(), e.badge.is_some(), e.press.is_some(), e.osd != Default::default(), e.notifications != Default::default(), e.display.is_some()];
        for (n, has) in met.iter_mut().zip(has) {
            *n += usize::from(has);
        }
        let none = !has.contains(&true);
        plain += usize::from(none);
        if matches!(made.art, Art::Terminal | Art::Blueprint) {
            assert!(none, "fine lines hold no blocks: {made:?}");
        }
        if seed % 8 == 0 {
            let look = made.look("Mine", false, "");
            let language = look.sets("style.language");
            assert_eq!(language, made.language() != DesignLanguage::Mandara);
            assert_eq!(look.format, if language { 6 } else if none { 4 } else { 5 }, "{made:?}");
        }
    }
    assert!(met.iter().all(|n| *n > 8 && *n * 6 < all), "{met:?} of {all}");
    assert!(plain * 2 > all, "{plain} of {all}");
}

/// Every direction is reached, stays itself and keeps to what it may hold.
#[test]
fn every_direction_makes_desktops_of_its_own() {
    let mut met = std::collections::HashSet::new();
    let mut different = std::collections::HashSet::new();
    for seed in seeds(4000) {
        let made = make(seed, &Wishes::default());
        met.insert(made.art);
        let l = &made.def;
        different.insert(format!("{:?}", (made.art, made.bar, l.position(), l.clock, l.components, l.motion, l.launcher, made.widgets.iter().map(|w| format!("{w:?}")).collect::<Vec<_>>())));
        let mut area = 0.0;
        for w in &made.widgets {
            let crate::desktop_widgets::WidgetKind::Decoration(d) = &w.kind else { continue };
            area += if d.across { 1920.0 } else { d.width } * if d.shape.round() { d.width } else if d.shape.has_height() { d.height } else { d.stroke };
        }
        assert!(area <= ORNAMENT_AREA, "{area}: {:?}", made.widgets);
        assert!(made.widgets.len() <= 8, "{made:?}");
        assert_ne!(l.clock.map(|c| c.0), Some(ClockFace::Arabic));
    }
    assert_eq!(met.len(), Art::ALL.len());
    assert!(different.len() > 3900, "{} of 4000", different.len());
    for art in Art::ALL {
        let w = Wishes { own: Own { art: Some(art), ..Own::default() }, ..Wishes::default() };
        let of_one: std::collections::HashSet<_> = seeds(300).map(|seed| make(seed, &w)).map(|m| { assert_eq!(m.art, art); format!("{:?}{:?}{:?}", m.widgets, m.bar, m.def.seed) }).collect();
        assert!(of_one.len() > 290, "{art:?}: {} of 300", of_one.len());
        let bare = Wishes { own: Own { ornament: Some(false), ..w.own }, ..w };
        assert!(seeds(40).all(|seed| !make(seed, &bare).widgets.iter().any(|w| matches!(w.kind, crate::desktop_widgets::WidgetKind::Decoration(_)))));
    }
    let nothing = Wishes { amount: Some(Amount::Nothing), ..Wishes::default() };
    assert!(seeds(200).all(|seed| make(seed, &nothing).widgets.is_empty()));
}

/// Some glass directions are glass down to their controls; nobody else's
/// desktop is, and another look takes it off again.
#[test]
fn some_glass_looks_have_controls_of_glass() {
    let mine = ShellConfig::default();
    let (mut with, mut without) = (0, 0);
    for seed in seeds(600) {
        let on = make(seed, &Wishes::default()).look("On", false, "").apply(&mine, LookOptions::default()).unwrap();
        let glass = on.style.glass_shown();
        assert!(!glass.any() || glass == on.style.glass);
        assert!(glass.controls || !glass.any(), "never only the frame");
        if on.dock.material == crate::dock::DockMaterial::Liquid { if glass.controls { with += 1 } else { without += 1 } } else { assert!(!glass.any()) }
        assert_eq!(looks::LOOKS[0].apply(&on, LookOptions::default()).style, looks::LOOKS[0].apply(&mine, LookOptions::default()).style);
    }
    assert!(with > 5 && without > 5, "{with} {without}");
}

/// The design languages that were drawn and asked for are what the desktop is
/// made of, and every direction can be carried out in each.
#[test]
fn every_direction_speaks_every_language() {
    let mine = ShellConfig::default();
    let mut native = std::collections::HashMap::<_, usize>::new();
    for seed in seeds(1500) {
        *native.entry(format!("{:?}", make(seed, &Wishes::default()).language())).or_default() += 1;
    }
    assert!(native.len() == 3 && native.values().all(|n| *n > 60), "{native:?}");
    for language in DesignLanguage::ALL {
        let open = Wishes { language: Some(language), ..Wishes::default() };
        let mut arts = std::collections::HashSet::new();
        for seed in seeds(400) {
            arts.insert(make(seed, &open).art);
        }
        assert!(arts.len() > 15, "{language:?} has only {arts:?}");
        for art in Art::ALL {
            let w = Wishes { own: Own { art: Some(art), ..Own::default() }, ..open };
            let mut met = std::collections::HashSet::new();
            for seed in seeds(40) {
                let made = make(seed, &w);
                assert_eq!((made.art, made.language()), (art, language));
                met.insert(format!("{:?}{:?}{:?}", made.widgets, made.bar, made.def.seed));
                if seed % 5 > 0 {
                    continue;
                }
                let text = look_text(&made.look("Said", false, ""));
                let c = ul::parse(&text).unwrap_or_else(|e| panic!("{made:?}: {e:#}\n{text}")).apply(&mine, LookOptions::default()).unwrap();
                assert_eq!(c.style.language, language);
                match language {
                    DesignLanguage::Mandara => assert!(!c.style.glass_shown().any()),
                    DesignLanguage::LiquidGlass => assert!(c.style.glass_shown().controls && c.dock.material == crate::dock::DockMaterial::Liquid),
                    DesignLanguage::Material => assert_eq!((c.panels.opacity, c.bar().rim_width), (1.0, if matches!(made.bar, Bar::Plain(_)) { 0.0 } else { c.bar().rim_width })),
                }
            }
            assert!(met.len() > 36, "{art:?} in {language:?}: {} of 40", met.len());
        }
    }
}

/// On the plate its language lends a clock, what frames it would be covered.
#[test]
fn a_framed_clock_has_no_plate_of_its_language() {
    for language in [DesignLanguage::Material, DesignLanguage::LiquidGlass] {
        for seed in seeds(1200) {
            let made = make(seed, &Wishes { language: Some(language), ..Wishes::default() });
            let centre = |w: &&DesktopWidget| w.place.anchor == Anchor::Center && (w.place.y == 0.0);
            let framed = made.widgets.iter().filter(centre).any(|w| matches!(&w.kind, crate::desktop_widgets::WidgetKind::Decoration(_) | crate::desktop_widgets::WidgetKind::Visualizer(_)));
            if let (true, Some((face, Anchor::Center))) = (framed, made.def.clock) {
                assert!(!crate::widget_language::stands_on_a_card(face), "{made:?}");
            }
        }
    }
}

/// Without shapes nothing is drawn round the widgets and their plates are
/// plain.
#[test]
fn no_shapes_means_none() {
    use crate::desktop_widgets::{PlateShape, WidgetKind};
    let w = Wishes { own: Own { ornament: Some(false), ..Own::default() }, ..Wishes::default() };
    for seed in seeds(800) {
        for part in make(seed, &w).widgets {
            assert!(!matches!(part.kind, WidgetKind::Decoration(_)), "{part:?}");
            if let Some(look) = part.kind.look() {
                assert!(matches!(look.plate_shape, PlateShape::Rect | PlateShape::Chamfer | PlateShape::Skew | PlateShape::Deckle), "{part:?}");
            }
        }
    }
}

/// A setup with a bar, a second one and widgets of its own.
fn lived_in() -> ShellConfig {
    use crate::desktop_widgets::{ClockWidget, NoteWidget, WidgetKind};
    let mut mine = ShellConfig::default();
    let bar = mine.bar_mut();
    (bar.layout, bar.position, bar.opacity, bar.tint) = (BarLayout::FloatingPills, BarPosition::Bottom, 0.66, 0.2);
    bar.right.insert(0, "my-own-plugin".into());
    mine.bars.bars.insert("second".into(), crate::BarConfig { name: "Second".into(), ..crate::BarConfig::default() });
    mine.bars.order.push("second".into());
    for kind in [WidgetKind::Clock(ClockWidget::default()), WidgetKind::Note(NoteWidget::default())] {
        mine.desktop.widgets.add(DesktopWidget { kind, ..DesktopWidget::default() });
    }
    mine
}

fn bars(c: &ShellConfig) -> (crate::bars::BarsConfig, crate::side_bars::SideBarsConfig, bool) {
    (c.bars.clone(), c.side_bars.clone(), c.dock.share_bar_edge)
}

/// The bars of `c` as they are in the language of `on`.
fn bars_in(c: &ShellConfig, on: &ShellConfig) -> (crate::bars::BarsConfig, crate::side_bars::SideBarsConfig, bool) {
    let mut there = c.clone();
    there.style.language = on.style.language;
    there.language_changed(c);
    bars(&there)
}

#[test]
fn a_look_without_a_bar_leaves_yours() {
    let mine = lived_in();
    let before = looks::before_snapshot(&mine, "").unwrap();
    for seed in seeds(60) {
        let made = make(seed, &Wishes { your_bar: Some(YourBar::of(&mine)), ..Wishes::default() });
        assert_eq!((made.def.layout(), made.def.position()), (BarLayout::FloatingPills, BarPosition::Bottom), "it is drawn round yours");
        let mut look = ul::parse(&look_text(&made.look("Round it", false, ""))).unwrap();
        look.id = "round-it".into();
        assert_eq!(look.format, ul::FORMAT);
        assert!(!["bar", "side_bars", "grain.bars"].iter().any(|p| look.sets(p)), "{look:?}");
        let on = look.apply(&mine, LookOptions::default()).unwrap();
        assert_eq!(bars(&on), bars_in(&mine, &on));
        assert_ne!(on.theme.source, mine.theme.source);
        // What you change on it is yours, not a change to the Look.
        let mut changed = on.clone();
        changed.bar_mut().opacity = 0.5;
        assert_eq!(ul::customized(&changed, Some(&look)), ul::Customized::No);
        let back = looks::restore(&changed, &before).unwrap();
        assert_eq!(bars(&back), bars_in(&changed, &back));
        // While anything else is.
        changed.style.radius_scale = 1.95;
        let ul::Customized::Changed { delta, .. } = ul::customized(&changed, Some(&look)) else { panic!("that is its own") };
        assert!(delta.kept.bars && !delta.settings.contains_key("bar") && delta.unset.is_empty(), "{delta:?}");
        // The next Look brings a bar again.
        let next = looks::LOOKS[0].apply(&on, LookOptions::default());
        assert_eq!(next.bar().position, looks::LOOKS[0].position());
        assert!(!next.looks.kept.any());
    }
}

/// On top of another Look the bar is that one's, its items switched on.
#[test]
fn a_look_without_a_bar_leaves_the_last_looks() {
    let mut mine = lived_in();
    mine.plugins.enabled.retain(|id| !looks::OPT_IN_ITEMS.contains(&id.as_str()));
    let before = looks::before_snapshot(&mine, "").unwrap();
    for last in looks::LOOKS {
        let was = last.apply(&mine, LookOptions::default());
        let made = make(4, &Wishes { your_bar: Some(YourBar::of(&was)), ..Wishes::default() });
        let on = made.look("Over it", false, "").apply(&was, LookOptions::default()).unwrap();
        assert_eq!(bars(&on), bars(&was), "{}", last.id);
        let on_bars = |c: &ShellConfig| looks::OPT_IN_ITEMS.iter().filter(|id| crate::bar_styles::placed_by_you(c, id) && c.plugins.enabled.iter().any(|e| e == *id)).copied().collect::<Vec<_>>();
        assert_eq!(on_bars(&on), on_bars(&was), "{}", last.id);
        let (back, straight) = (looks::restore(&on, &before).unwrap(), looks::restore(&was, &before).unwrap());
        assert_eq!(bars(&back), bars(&straight), "{}", last.id);
        assert_eq!(back.plugins, straight.plugins, "{}", last.id);
    }
}

#[test]
fn a_look_without_widgets_leaves_yours() {
    let mine = lived_in();
    for before in [mine.clone(), looks::find("night-frame").unwrap().apply(&mine, LookOptions::default())] {
        for seed in seeds(30) {
            let made = make(seed, &Wishes { your_widgets: true, ..Wishes::default() });
            assert!(made.widgets.is_empty());
            let mut look = ul::parse(&look_text(&made.look("Bare", false, ""))).unwrap();
            look.id = "bare".into();
            assert_eq!(look.widgets, None);
            let mut on = look.apply(&before, LookOptions::default()).unwrap();
            assert_eq!(on.desktop.widgets.items, before.desktop.widgets.items);
            on.desktop.widgets.items.pop();
            assert_eq!(ul::customized(&on, Some(&look)), ul::Customized::No);
            // None of them goes missing with the next one.
            let next = looks::LOOKS[0].apply(&before, LookOptions::default());
            let after = looks::LOOKS[0].apply(&look.apply(&before, LookOptions::default()).unwrap(), LookOptions::default());
            let kinds = |c: &ShellConfig| c.desktop.widgets.items.iter().map(|w| w.kind.id()).collect::<Vec<_>>();
            assert_eq!(kinds(&after), kinds(&next));
        }
    }
}

/// Trying one on after another, with and without parts of its own, never
/// loses what you had.
#[test]
fn trying_on_without_parts_goes_back_too() {
    let mine = lived_in();
    let plain = looks::find("night-frame").unwrap().apply(&mine, LookOptions::default());
    let round = make(9, &Wishes { your_bar: Some(YourBar::of(&mine)), your_widgets: true, ..Wishes::default() }).look("Round", false, "");
    let mut over = UserLook { id: "round".into(), ..round.clone() }.apply(&mine, LookOptions::default()).unwrap();
    over.bar_mut().opacity = 0.51;
    let whole = make(2, &Wishes::default()).look("Whole", false, "");
    for before in [plain, over] {
        let read = |c: &ShellConfig| toml::from_str::<ShellConfig>(&toml::to_string(c).unwrap()).unwrap();
        // Its own bar first, then one that leaves yours alone.
        let first = read(&try_on(&whole, &before).unwrap());
        let second = read(&try_on(&round, &first).unwrap());
        assert_eq!(bars(&second), bars(&read(&before)));
        assert_eq!(second.desktop.widgets.items, read(&before).desktop.widgets.items);
        for on in [first, second] {
            let back = put_back(&on).unwrap();
            assert_eq!(bars(&back), bars(&read(&before)));
            assert_eq!(back.desktop.widgets.items.iter().map(|w| w.kind.id()).collect::<Vec<_>>(), before.desktop.widgets.items.iter().map(|w| w.kind.id()).collect::<Vec<_>>());
            // (A Look of yours that isn't installed counts as deleted.)
            let was = if looks::find(&before.looks.active).is_some() { before.looks.clone() } else { Default::default() };
            assert_eq!((back.looks.kept, back.looks.kept_own, &back.looks.active), (was.kept, was.kept_own, &was.active));
            assert!(!matches!(ul::customized(&back, None), ul::Customized::Changed { .. }));
        }
    }
}

/// What you change on a bar the Look on trial leaves alone is yours: the next
/// one leaves it as well, and it stays when you put the last Look back.
#[test]
fn what_you_change_on_your_own_bar_stays_while_trying() {
    let mine = looks::find("night-frame").unwrap().apply(&lived_in(), LookOptions::default());
    let round = |seed| make(seed, &Wishes { your_bar: Some(YourBar::of(&mine)), your_widgets: true, ..Wishes::default() }).look("Round", false, "");
    let mut on = try_on(&round(9), &mine).unwrap();
    on.bar_mut().opacity = 0.37;
    on.desktop.widgets.items.pop();
    let next = try_on(&round(10), &on).unwrap();
    assert_eq!(bars(&next), bars(&on));
    assert_eq!(next.desktop.widgets.items, on.desktop.widgets.items);
    let back = put_back(&next).unwrap();
    assert_eq!((bars(&back), &back.desktop.widgets.items), (bars(&on), &on.desktop.widgets.items));
    // It is a change to the Look before, kept like any other.
    let changed = |c: &ShellConfig| matches!(ul::customized(c, None), ul::Customized::Changed { .. });
    assert!(changed(&back) && !changed(&put_back(&try_on(&round(9), &mine).unwrap()).unwrap()));
    // One in between that brings all of its own changes nothing about it.
    let whole = make(2, &Wishes::default()).look("Whole", false, "");
    let between = try_on(&whole, &next).unwrap();
    assert_ne!(bars(&between), bars(&on));
    for after in [put_back(&between).unwrap(), try_on(&round(9), &between).unwrap(), put_back(&try_on(&round(9), &between).unwrap()).unwrap()] {
        assert_eq!(bars(&after), bars(&on));
        let kinds = |c: &ShellConfig| c.desktop.widgets.items.iter().map(|w| w.kind.id()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!((after.desktop.widgets.items.len(), kinds(&after)), (on.desktop.widgets.items.len(), kinds(&on)));
    }
    assert!(changed(&put_back(&between).unwrap()));
    // One that brings a bar, then not again: the one before all of them.
    let again = try_on(&round(10), &try_on(&whole, &mine).unwrap()).unwrap();
    assert_eq!(bars(&again), bars(&mine));
}

/// Your notes stay in sight on a Look that leaves the widgets alone, also
/// over one that had others set aside; they are that one's again after it.
#[test]
fn widgets_it_leaves_alone_are_still_those_of_the_look_before() {
    use crate::desktop_widgets::{NoteWidget, WidgetKind};
    let note = || DesktopWidget { kind: WidgetKind::Note(NoteWidget::default()), ..DesktopWidget::default() };
    let notes = |c: &ShellConfig| c.desktop.widgets.items.iter().filter(|w| matches!(w.kind, WidgetKind::Note(_))).count();
    let whole = UserLook { id: "whole".into(), ..make(2, &Wishes::default()).look("Whole", false, "") };
    let mut before = whole.apply(&lived_in(), LookOptions::default()).unwrap();
    assert_eq!(notes(&before), 0, "the one you had waits");
    before.desktop.widgets.add(note());
    before.desktop.widgets.add(note());
    let bare = UserLook { id: "bare".into(), ..make(3, &Wishes { your_widgets: true, ..Wishes::default() }).look("Bare", false, "") };
    let on = bare.apply(&before, LookOptions::default()).unwrap();
    assert_eq!(on.desktop.widgets.items, before.desktop.widgets.items);
    assert_eq!(on.looks.kept_from, "whole");
    // An ordinary one has your own again, and whole its two.
    let plain = looks::LOOKS[0].apply(&on, LookOptions::default());
    assert_eq!(notes(&plain), 1);
    assert_eq!(notes(&whole.apply(&plain, LookOptions::default()).unwrap()), 2);
    assert!(looks::aside::names(&on, "whole"));
}

/// Going back turns the plugins back too, all but those on a bar that stays.
#[test]
fn a_look_without_a_bar_gives_the_switches_back() {
    for (dock, parent) in [true, false].into_iter().flat_map(|dock| looks::LOOKS.iter().map(move |l| (dock, l))) {
        let mut mine = lived_in();
        for list in [&mut mine.plugins.enabled, &mut mine.plugins.disabled] {
            list.retain(|id| id != crate::dock::DOCK_PLUGIN_ID);
        }
        let list = if dock { &mut mine.plugins.enabled } else { &mut mine.plugins.disabled };
        list.push(crate::dock::DOCK_PLUGIN_ID.into());
        let before = looks::before_snapshot(&mine, "").unwrap();
        let look = UserLook { parent: parent.id.into(), ..make(4, &Wishes { your_bar: Some(YourBar::of(&mine)), ..Wishes::default() }).look("Round", false, "") };
        let on = look.apply(&mine, LookOptions::default()).unwrap();
        let (mut was, mut now) = (mine.plugins.clone(), looks::restore(&on, &before).unwrap().plugins);
        for list in [&mut was.enabled, &mut was.disabled, &mut now.enabled, &mut now.disabled] {
            list.sort_unstable();
        }
        assert_eq!(now, was, "dock {dock} under {}", parent.id);
    }
}

/// The grain and the icons of a bar are part of it.
#[test]
fn a_bar_left_alone_comes_back_whole() {
    let mut mine = lived_in();
    mine.dock.share_bar_edge = !mine.dock.share_bar_edge;
    mine.grain.bars.amount = 0.05;
    mine.appearance.bar_icons = crate::IconStyle::Color;
    let round = UserLook { id: "round".into(), ..make(9, &Wishes { your_bar: Some(YourBar::of(&mine)), ..Wishes::default() }).look("Round", false, "") };
    let worn = round.apply(&mine, LookOptions::default()).unwrap();
    let parts = |c: &ShellConfig| (c.dock.share_bar_edge, c.grain.bars, c.appearance.bar_icons);
    assert_eq!(parts(&worn), parts(&mine));
    for seed in seeds(20) {
        let on = try_on(&make(seed, &Wishes::default()).look("Whole", false, ""), &worn).unwrap();
        assert_eq!(parts(&put_back(&on).unwrap()), parts(&mine), "{seed}");
    }
}

/// A bar that stays is drawn in the language it stays in, there and back.
#[test]
fn a_bar_left_alone_follows_the_language_both_ways() {
    use crate::desktop::DesignLanguage::{LiquidGlass, Mandara, Material};
    let step = |was: &ShellConfig, mut next: ShellConfig| {
        next.language_changed(was);
        next
    };
    for (own, tried) in [(Mandara, Material), (LiquidGlass, Material), (Material, LiquidGlass), (Material, Material)] {
        let mut mine = lived_in();
        mine.bar_mut().style = None;
        let plain = mine.clone();
        mine.style.language = own;
        let mine = step(&plain, mine);
        let snapshot = looks::before_snapshot(&mine, "").unwrap();
        let dressed = step(&mine, looks::find("night-frame").unwrap().apply(&mine, LookOptions::default()));
        let round = |seed, from: &ShellConfig| make(seed, &Wishes { your_bar: Some(YourBar::of(from)), language: Some(tried), ..Wishes::default() }).look("Round", false, "");
        // Over your own setup, back to it.
        let on = step(&mine, round(9, &mine).apply(&mine, LookOptions::default()).unwrap());
        let mut there = mine.clone();
        there.style.language = tried;
        assert_eq!(bars(&on).0, bars(&step(&mine, there)).0, "{own:?} {tried:?}");
        let back = step(&on, looks::restore(&on, &snapshot).unwrap());
        assert_eq!(bars(&back), bars(&mine), "{own:?} {tried:?}");
        // Over a Look, one after another, and back to that.
        let first = step(&dressed, try_on(&round(9, &dressed), &dressed).unwrap());
        let second = step(&first, try_on(&round(10, &dressed), &first).unwrap());
        assert_eq!(bars(&second), bars(&first), "{own:?} {tried:?}");
        for on in [first, second] {
            let back = step(&on, put_back(&on).unwrap());
            assert_eq!(bars(&back), bars(&dressed), "{own:?} {tried:?}");
            assert!(!matches!(ul::customized(&back, None), ul::Customized::Changed { .. }), "the language alone is no change");
        }
    }
}

/// A Look deleted while another one is tried on owns nothing once you go back.
#[test]
fn a_deleted_look_owns_nothing_after_a_trial() {
    let mut c = lived_in();
    let under = looks::kept::Under { whose: "gone".into(), ..Default::default() };
    c.looks.trial = Some(Trial { under: Some(under), ..Trial::default() });
    assert!(looks::aside::names(&c, "gone"));
    looks::aside::forget(&mut c, "gone");
    assert!(!looks::aside::names(&c, "gone"));
}

/// What you added to both while trying has no room together: the widgets of
/// yours that don't fit wait aside, none is on a desktop that can't show it.
#[test]
fn going_back_never_puts_more_on_the_desktop_than_it_shows() {
    use crate::desktop_widgets::{NoteWidget, WidgetKind, ranges::MAX_WIDGETS};
    let clock = || DesktopWidget::default();
    let note = || DesktopWidget { kind: WidgetKind::Note(NoteWidget::default()), ..DesktopWidget::default() };
    let mine = looks::find("night-frame").unwrap().apply(&ShellConfig::default(), LookOptions::default());
    let placed = mine.desktop.widgets.items.len();
    let yours = make(3, &Wishes { your_widgets: true, ..Wishes::default() }).look("Yours", false, "");
    let mut on = try_on(&yours, &mine).unwrap();
    on.desktop.widgets.add(clock());
    let mut next = try_on(&make(2, &Wishes::default()).look("Whole", false, ""), &on).unwrap();
    next.desktop.widgets.items.clear();
    while next.desktop.widgets.items.len() < MAX_WIDGETS - 1 {
        next.desktop.widgets.add(note());
    }
    let back = put_back(&next).unwrap().desktop.widgets;
    let looks = back.items.iter().filter(|w| ul::portable_kind(&w.kind)).count();
    let aside = back.aside.iter().map(|a| a.widgets.len()).sum::<usize>();
    assert_eq!((looks, back.items.len(), aside), (placed + 1, MAX_WIDGETS, placed));
}
