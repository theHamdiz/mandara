//! Looks: applying, restoring, plugins, and what stays yours.
use super::*;

#[test]
fn every_look_and_restore_keep_display_preferences_through_startup_migrations() {
    use crate::outputs::{OutputConfig, Transform, VrrMode};
    let root = tempfile::tempdir().unwrap();
    let mut original = ShellConfig::default();
    original.compositor.outputs = vec![
        OutputConfig {
            name: "DP-1".into(),
            make: "Demo".into(),
            model: "Panel".into(),
            serial: "42".into(),
            width: Some(2560),
            height: Some(1440),
            refresh_mhz: Some(144_000),
            scale: Some(1.25),
            transform: Some(Transform::Rotate90),
            x: Some(-1080),
            y: Some(120),
            vrr: Some(VrrMode::On),
            ..Default::default()
        },
        OutputConfig {
            name: "DP-2".into(),
            enabled: false,
            scale: Some(2.0),
            ..Default::default()
        },
    ];
    let before = before_snapshot(&original, "2026-11-13").unwrap();
    for look in LOOKS {
        let mut styled = look.apply(&original, LookOptions::default());
        styled.theme.mode = crate::ThemeMode::Light;
        assert_eq!(
            styled.compositor.outputs, original.compositor.outputs,
            "{}",
            look.id
        );
        let mut store =
            crate::ConfigStore::open(root.path().join(format!("{}.toml", look.id))).unwrap();
        store.replace(styled);
        store.flush().unwrap();
        let reopened = crate::ConfigStore::open(store.path()).unwrap();
        assert_eq!(
            reopened.get().compositor.outputs,
            original.compositor.outputs,
            "{} after reopening",
            look.id
        );
        let restored = restore(reopened.get(), &before).unwrap();
        assert_eq!(
            restored.compositor.outputs, original.compositor.outputs,
            "{} after restore",
            look.id
        );
    }
}

#[test]
fn every_look_has_a_unique_id() {
    let mut ids: Vec<&str> = LOOKS.iter().map(|l| l.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), LOOKS.len());
    for l in &LOOKS {
        assert!(find(l.id).is_some());
        let c = l.seed_color();
        assert!(
            c.lightness() > 0.3 && c.lightness() < 0.9,
            "{} seed is usable",
            l.id
        );
    }
}

#[test]
fn applying_never_touches_the_wallpaper_image() {
    let mut cfg = ShellConfig::default();
    cfg.wallpaper.path = Some("/tmp/w.png".into());
    for l in &LOOKS {
        let after = l.apply(&cfg, LookOptions::default());
        assert_eq!(after.wallpaper.path, cfg.wallpaper.path);
        assert_eq!(after.looks.active, l.id);
        assert!(matches!(after.theme.source, ThemeSource::Seed { .. }));
        let wp = l.apply(
            &cfg,
            LookOptions {
                wallpaper_colors: true,
            },
        );
        assert!(matches!(wp.theme.source, ThemeSource::Wallpaper { .. }));
        assert!(wp.looks.wallpaper_colors);
    }
    // Without a wallpaper the look's own seed is used.
    let none = LOOKS[0].apply(
        &ShellConfig::default(),
        LookOptions {
            wallpaper_colors: true,
        },
    );
    assert!(matches!(none.theme.source, ThemeSource::Seed { .. }));
}

#[test]
fn apply_then_restore_round_trips() {
    let mut mine = ShellConfig::default();
    mine.bar_mut().height = 33.0;
    mine.typography.ui_font = "Cairo".into();
    mine.plugins
        .settings
        .insert("weather".into(), toml::Table::new());
    let before = before_snapshot(&mine, "2026-10-28 12:00").expect("own setup is snapshotted");
    let night = find("night-frame")
        .unwrap()
        .apply(&mine, LookOptions::default());
    assert_eq!(night.bar().position, BarPosition::Left);
    assert!(night.bar().screen_frame);
    let on: Vec<&str> = cards::enabled_cards(&night.desktop.widgets)
        .map(|(_, c)| c.card.as_str())
        .collect();
    assert_eq!(on, [CALENDAR, MIRRORED_BARS]);
    // A second look keeps the first snapshot.
    assert!(before_snapshot(&night, "later").is_none());
    let wave = find("anfushi-wave")
        .unwrap()
        .apply(&night, LookOptions::default());
    assert_eq!(wave.bar().layout, BarLayout::Micro);
    let on: Vec<&str> = cards::enabled_cards(&wave.desktop.widgets)
        .map(|(_, c)| c.card.as_str())
        .collect();
    assert_eq!(on, [WAVE]);
    let back = restore(&wave, &before).unwrap();
    assert_eq!(back, mine, "restoring brings the exact setup back");
    assert!(back.looks.active.is_empty());
}

/// A look clears the Expressive bar style and the rail it set up;
/// restoring brings both back, and a side bar setting changed while the
/// look was on (one the style doesn't own) stays as you changed it.
#[test]
fn restoring_from_the_expressive_style_brings_its_rail_back() {
    let mut mine = ShellConfig::default();
    crate::bar_styles::BarStyle::Expressive.apply(&mut mine);
    assert!(mine.side_bars.enabled);
    let before = before_snapshot(&mine, "2026-11-09 12:00").expect("own setup is snapshotted");
    let mut look = find("night-frame")
        .unwrap()
        .apply(&mine, LookOptions::default());
    assert_eq!(look.bar().style, None);
    assert_eq!(
        look.side_bars.enabled,
        crate::side_bars::SideBarsConfig::default().enabled
    );
    look.side_bars.opacity = 0.5;
    let back = restore(&look, &before).unwrap();
    assert_eq!(
        back.bar().style,
        Some(crate::bar_styles::BarStyle::Expressive)
    );
    assert!(crate::bar_styles::BarStyle::Expressive.matches(&back));
    assert_eq!(
        back.side_bars.opacity, 0.5,
        "a side bar setting the style doesn't own is kept"
    );
    let mut expect = mine.side_bars.clone();
    expect.opacity = 0.5;
    assert_eq!(back.side_bars, expect, "the rail comes back exactly");
}

/// Restoring your setup keeps the switch for keeping your component
/// designs as it is now, whatever the snapshot held.
#[test]
fn restoring_keeps_the_keep_components_choice() {
    let mine = ShellConfig::default();
    let before = before_snapshot(&mine, "2026-11-09 12:00").expect("own setup is snapshotted");
    let mut look = find("night-frame")
        .unwrap()
        .apply(&mine, LookOptions::default());
    look.looks.keep_components = true;
    let back = restore(&look, &before).unwrap();
    assert!(
        back.looks.keep_components,
        "switched on during the look, kept after restoring"
    );
    assert!(back.looks.active.is_empty());
    look.looks.keep_components = false;
    let mut mine_kept = mine.clone();
    mine_kept.looks.keep_components = true;
    let before = before_snapshot(&mine_kept, "later").unwrap();
    assert!(
        !restore(&look, &before).unwrap().looks.keep_components,
        "switched off since: the snapshot doesn't switch it back on"
    );
}

/// What you put away in the galleries stays put away when you pick a look,
/// restore your setup or apply a saved profile.
#[test]
fn hidden_looks_and_themes_stay_hidden() {
    let mine = ShellConfig::default();
    let before = before_snapshot(&mine, "2026-12-28 12:00").expect("own setup is snapshotted");
    let mut look = find("night-frame").unwrap().apply(&mine, LookOptions::default());
    look.looks.hidden = vec!["evening".into()];
    look.looks.hidden_themes = vec!["my-theme".into()];
    let kept = |c: &ShellConfig| assert_eq!((c.looks.hidden.as_slice(), c.looks.hidden_themes.as_slice()), (["evening".to_string()].as_slice(), ["my-theme".to_string()].as_slice()));
    kept(&find("zen").unwrap().apply(&look, LookOptions::default()));
    kept(&restore(&look, &before).unwrap());
    kept(&crate::profiles::apply(&look, &before).unwrap());
    assert_eq!(crate::user_looks::owned_print(&look), crate::user_looks::owned_print(&{ let mut c = look.clone(); c.looks.hidden.clear(); c }), "hiding is no change to the look");
}

/// Which sliders are visualizers is yours: picking a look, restoring your
/// setup and a look of your own all leave it as it is now.
#[test]
fn no_look_and_no_restore_changes_which_sliders_are_visualizers() {
    use crate::desktop::{SliderVisualizer, SliderVisualizerRate, SliderVisualizerStyle};
    let of = |c: &ShellConfig| (c.style.slider_visualizer, c.style.slider_visualizer_style, c.style.slider_visualizer_rate, c.style.slider_visualizer_sensitivity, c.style.slider_visualizer_smoothing);
    let mine = ShellConfig::default();
    let before = before_snapshot(&mine, "2026-12-24 12:00").expect("own setup is snapshotted");
    let mut look = find("night-frame").unwrap().apply(&mine, LookOptions::default());
    let plain = crate::user_looks::projection(&look);
    look.style.slider_visualizer = SliderVisualizer::Both;
    look.style.slider_visualizer_style = SliderVisualizerStyle::Wave;
    look.style.slider_visualizer_rate = SliderVisualizerRate::Display;
    look.style.slider_visualizer_sensitivity = 1.5;
    look.style.slider_visualizer_smoothing = 0.5;
    let chosen = of(&look);
    assert_eq!(of(&restore(&look, &before).unwrap()), chosen, "restored: still the choice made since");
    for next in &LOOKS {
        assert_eq!(of(&next.apply(&look, LookOptions::default())), chosen, "{}", next.id);
    }
    assert_eq!(crate::user_looks::projection(&look), plain, "changing it doesn't make a look of your own");
}

/// Picking a look brings its component designs; a design picked
/// afterwards stays; keeping your own designs leaves them alone; and the
/// switch survives looks and a save.
#[test]
fn looks_bring_their_component_designs_unless_you_keep_yours() {
    use crate::components::{ButtonDesign, ComponentDesigns};
    let mine = ShellConfig::default();
    for look in &LOOKS {
        let c = look.apply(&mine, LookOptions::default());
        assert_eq!(
            ComponentDesigns::of(&c.style),
            look.components.designs(),
            "{}",
            look.id
        );
        assert_eq!(ComponentPreset::current(&c.style), Some(look.components));
    }
    // A design you pick after the look is yours until the next look.
    let mut night = find("night-frame")
        .unwrap()
        .apply(&mine, LookOptions::default());
    night.style.button_design = ButtonDesign::Elevated;
    let saved: ShellConfig = toml::from_str(&toml::to_string(&night).unwrap()).unwrap();
    assert_eq!(
        saved.style.button_design,
        ButtonDesign::Elevated,
        "nothing resets it behind your back"
    );
    let ink = find("pharos-ink")
        .unwrap()
        .apply(&saved, LookOptions::default());
    assert_eq!(
        ComponentPreset::current(&ink.style),
        Some(ComponentPreset::Minimal),
        "picking a look again applies its designs"
    );
    // Keeping your designs: no look touches them, and the choice stays.
    let mut keep = ShellConfig::default();
    keep.looks.keep_components = true;
    keep.style.toggle_design = crate::components::ToggleDesign::Round;
    let before = ComponentDesigns::of(&keep.style);
    let a = find("anfushi-wave")
        .unwrap()
        .apply(&keep, LookOptions::default());
    let b = find("night-frame")
        .unwrap()
        .apply(&a, LookOptions::default());
    assert_eq!(ComponentDesigns::of(&b.style), before);
    assert!(
        b.looks.keep_components,
        "the switch survives switching looks"
    );
    let back: ShellConfig = toml::from_str(&toml::to_string(&b).unwrap()).unwrap();
    assert!(back.looks.keep_components);
    // An older config has the switch off: looks bring their designs.
    let old: ShellConfig = toml::from_str("[looks]\nactive = \"pharos-ink\"").unwrap();
    assert!(!old.looks.keep_components);
    // Every built-in look has a preset, and they aren't all the same.
    assert!(LOOKS.iter().any(|l| l.components != LOOKS[0].components));
}

#[test]
fn looks_switch_on_the_plugins_they_need() {
    let mut cfg = ShellConfig::default();
    cfg.plugins.disabled.push(DOCK_ID.into());
    let forest = find("qaitbay-forest")
        .unwrap()
        .apply(&cfg, LookOptions::default());
    assert!(forest.dock.media_chip);
    assert!(!forest.plugins.disabled.iter().any(|d| d == DOCK_ID));
    let ink = find("pharos-ink")
        .unwrap()
        .apply(&cfg, LookOptions::default());
    assert!(ink.plugins.enabled.iter().any(|e| e == MINI_STATS_ID));
}

fn on(c: &ShellConfig, id: &str) -> bool {
    c.plugins.enabled.iter().any(|e| e == id) && !c.plugins.disabled.iter().any(|d| d == id)
}

#[test]
fn the_next_look_switches_off_the_plugins_the_last_one_switched_on() {
    let mine = ShellConfig::default();
    let forest = find("qaitbay-forest").unwrap();
    let ink = find("pharos-ink").unwrap();
    let crimson = find("montaza-crimson").unwrap();
    assert_eq!(forest.plugins(), [DOCK_ID]);
    assert_eq!(ink.plugins(), [MINI_STATS_ID]);
    assert!(crimson.plugins().is_empty());
    // A → B: the dock A switched on goes off; B's mini stats come on.
    let a = forest.apply(&mine, LookOptions::default());
    assert!(on(&a, DOCK_ID) && a.looks.plugins_enabled == [DOCK_ID]);
    let b = ink.apply(&a, LookOptions::default());
    assert!(
        !b.plugins.enabled.iter().any(|e| e == DOCK_ID),
        "{:?}",
        b.plugins
    );
    assert!(on(&b, MINI_STATS_ID) && b.looks.plugins_enabled == [MINI_STATS_ID]);
    // B → C (needs none): nothing a look switched on is left.
    let c = crimson.apply(&b, LookOptions::default());
    assert_eq!(c.plugins, mine.plugins);
    assert!(c.looks.plugins_enabled.is_empty() && c.looks.plugins_undisabled.is_empty());
    // A plugin both looks need stays on, still recorded as the looks'.
    let again = forest.apply(
        &forest.apply(&mine, LookOptions::default()),
        LookOptions::default(),
    );
    assert!(on(&again, DOCK_ID) && again.looks.plugins_enabled == [DOCK_ID]);
    assert_eq!(
        crimson.apply(&again, LookOptions::default()).plugins,
        mine.plugins
    );
    // A plugin you had switched off that a look needed goes back off.
    let mut off = mine.clone();
    off.plugins.disabled.push(DOCK_ID.into());
    let a = forest.apply(&off, LookOptions::default());
    assert!(on(&a, DOCK_ID) && a.looks.plugins_undisabled == [DOCK_ID]);
    assert_eq!(
        crimson.apply(&a, LookOptions::default()).plugins,
        off.plugins
    );
    // The record survives the config file.
    let text = toml::to_string(&a).unwrap();
    let back: ShellConfig = toml::from_str(&text).unwrap();
    assert_eq!(back.looks, a.looks);
}

#[test]
fn plugins_you_switched_on_are_never_switched_off_by_a_look() {
    let mut mine = ShellConfig::default();
    mine.plugins.enabled = vec![DOCK_ID.into(), MINI_STATS_ID.into(), "weather".into()];
    let forest = find("qaitbay-forest").unwrap();
    let ink = find("pharos-ink").unwrap();
    let crimson = find("montaza-crimson").unwrap();
    let mut c = mine.clone();
    for look in [forest, ink, crimson, forest, crimson] {
        c = look.apply(&c, LookOptions::default());
        for id in [DOCK_ID, MINI_STATS_ID, "weather"] {
            assert!(on(&c, id), "{} turned your {id} off", look.id);
        }
        assert!(
            c.looks.plugins_enabled.is_empty(),
            "{}: nothing was the look's doing",
            look.id
        );
    }
    assert_eq!(c.plugins, mine.plugins);
}

#[test]
fn looks_then_restore_equals_the_original_config() {
    let mut mine = ShellConfig::default();
    mine.plugins.enabled.push("weather".into());
    mine.plugins.disabled.push(DOCK_ID.into());
    mine.bar_mut().height = 31.0;
    let before = before_snapshot(&mine, "2026-10-28 12:00").expect("own setup is snapshotted");
    let a = find("qaitbay-forest")
        .unwrap()
        .apply(&mine, LookOptions::default());
    let b = find("pharos-ink")
        .unwrap()
        .apply(&a, LookOptions::default());
    assert!(on(&b, MINI_STATS_ID));
    let back = restore(&b, &before).unwrap();
    assert_eq!(back, mine, "A → B → restore is exact");
    // A plugin you switched on while a look was applied stays on.
    let mut b2 = b.clone();
    b2.plugins.enabled.push("prayer-times".into());
    let back = restore(&b2, &before).unwrap();
    assert!(on(&back, "prayer-times") && !on(&back, MINI_STATS_ID) && !on(&back, DOCK_ID));
}

/// A config with widgets and bar items of your own: a clock, weather, a
/// plugin card (its plugin switched on), a third-party bar item, a
/// shipped-off item on the bar and one on the right side bar.
fn yours() -> ShellConfig {
    use crate::desktop_widgets::{DesktopWidgetsConfig, WeatherWidget};
    let mut c = ShellConfig::default();
    let mut list = DesktopWidgetsConfig {
        migrated: true,
        ..DesktopWidgetsConfig::default()
    };
    list.add(DesktopWidget {
        kind: WidgetKind::Clock(ClockWidget {
            face: ClockFace::Analog,
            ..Default::default()
        }),
        place: Placement {
            anchor: Anchor::BottomRight,
            x: -0.1,
            y: -0.2,
            scale: 1.3,
            ..Default::default()
        },
        ..Default::default()
    });
    list.add(DesktopWidget {
        kind: WidgetKind::Weather(WeatherWidget::default()),
        place: Placement {
            anchor: Anchor::Top,
            ..Default::default()
        },
        ..Default::default()
    });
    list.add(cards::new_card("plugin:pomodoro/timer", Anchor::Left));
    c.desktop.widgets = list;
    c.plugins.enabled.push("pomodoro".into());
    c.bar_mut().left.push("my-wasm-widget".into());
    c.bar_mut().right.insert(0, "net-speed".into());
    c.plugins.enabled.push("net-speed".into());
    c.side_bars.right.top = vec!["todo".into()];
    c
}

fn shown_items(c: &ShellConfig) -> Vec<String> {
    crate::bar_styles::ItemZone::ALL
        .iter()
        .filter(|z| z.shows(c))
        .flat_map(|z| z.get(c).iter().cloned())
        .collect()
}

/// Of the kinds a look carries, the look's widgets alone are on the
/// desktop, in its order: none of what was there before stays, and none of
/// them twice. (Kinds it can't carry, such as weather, are left alone.)
fn assert_only_its_widgets(c: &ShellConfig, look: &LookDef, what: &str) {
    let prints = |w: &[DesktopWidget]| w.iter().map(widget_print).collect::<Vec<_>>();
    let carried: Vec<DesktopWidget> = c.desktop.widgets.items.iter().filter(|w| crate::user_looks::portable_kind(&w.kind)).cloned().collect();
    assert_eq!(
        prints(&carried),
        prints(&look.widgets()),
        "{what}: the desktop holds only {}'s widgets",
        look.id
    );
    let mut ids: Vec<&str> = c.desktop.widgets.items.iter().map(|w| w.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), c.desktop.widgets.items.len(), "{what}: ids are unique");
}

fn assert_kept(c: &ShellConfig, _mine: &ShellConfig, what: &str) {
    for id in ["my-wasm-widget", "net-speed"] {
        assert!(
            shown_items(c).iter().any(|x| x == id),
            "{what}: your bar item {id} stays: {:?}",
            shown_items(c)
        );
    }
    assert_eq!(c.side_bars.right.top, ["todo"], "{what}");
    for id in ["pomodoro", "net-speed"] {
        assert!(on(c, id), "{what}: {id} stays on");
    }
    let list = shown_items(c);
    let twice: Vec<&String> = list
        .iter()
        .enumerate()
        .filter(|(i, id)| list[..*i].contains(id))
        .map(|(_, id)| id)
        .collect();
    assert!(twice.is_empty(), "{what}: {twice:?} shown twice");
}

#[test]
fn every_look_clears_the_desktop_and_keeps_your_items_and_plugins() {
    let mine = yours();
    for look in &LOOKS {
        let c = look.apply(&mine, LookOptions::default());
        assert_kept(&c, &mine, look.id);
        // Your widgets went: the look's own are the only ones there.
        assert_only_its_widgets(&c, look, look.id);
        // Its style, when it carries one, is the bar's.
        assert_eq!(c.bar().style, look.bar.style(), "{}", look.id);
        for id in look.plugins() {
            assert!(on(&c, id), "{}: {id} on", look.id);
        }
        // From every look to every other one (itself too): only the next
        // look's widgets, nothing piles up or covers another.
        for next in &LOOKS {
            let d = next.apply(&c, LookOptions::default());
            assert_kept(&d, &mine, next.id);
            assert_only_its_widgets(&d, next, &format!("{} → {}", look.id, next.id));
        }
    }
    for style in crate::bar_styles::BarStyle::ALL {
        let mut c = mine.clone();
        style.apply(&mut c);
        assert_eq!(
            c.desktop.widgets, mine.desktop.widgets,
            "{style:?}: the desktop is untouched"
        );
        assert!(on(&c, "pomodoro"), "{style:?}");
        crate::bar_styles::clear(&mut c);
        assert_eq!(c.desktop.widgets, mine.desktop.widgets);
        assert!(
            on(&c, "pomodoro") && on(&c, "net-speed"),
            "{style:?}: the plugins your widgets and items need stay on"
        );
    }
}

#[test]
fn switching_back_and_forth_is_stable() {
    let mine = yours();
    let a = find("redmond").unwrap();
    let b = find("phosphor").unwrap();
    let first = b.apply(
        &a.apply(&mine, LookOptions::default()),
        LookOptions::default(),
    );
    let mut c = first.clone();
    for _ in 0..4 {
        c = b.apply(&a.apply(&c, LookOptions::default()), LookOptions::default());
    }
    assert_eq!(c.bar(), first.bar());
    assert_eq!(c.side_bars, first.side_bars);
    assert_eq!(c.desktop.widgets, first.desktop.widgets);
    assert_eq!(c.plugins, first.plugins);
}

#[test]
fn the_next_look_clears_widgets_you_added_or_moved() {
    let mut c = find("corniche-dusk")
        .unwrap()
        .apply(&ShellConfig::default(), LookOptions::default());
    c.desktop.widgets.items[0].place.x = 0.3;
    c.desktop.widgets.add(DesktopWidget {
        kind: WidgetKind::Clock(ClockWidget {
            face: ClockFace::Binary,
            ..Default::default()
        }),
        ..Default::default()
    });
    let pharos = find("pharos-ink").unwrap();
    let next = pharos.apply(&c, LookOptions::default());
    assert_only_its_widgets(&next, pharos, "corniche-dusk → pharos-ink");
}

/// A look takes away only the kinds a look file holds: a note (and its
/// place) stays through the next look and through *Restore my look*.
#[test]
fn a_look_leaves_widgets_it_cannot_carry() {
    let mine = yours();
    let before = before_snapshot(&mine, "2026-12-19 12:00").unwrap();
    let mut c = find("corniche-dusk").unwrap().apply(&mine, LookOptions::default());
    let note = c.desktop.widgets.add(DesktopWidget {
        kind: WidgetKind::Note(Default::default()),
        ..Default::default()
    }).unwrap();
    let pharos = find("pharos-ink").unwrap();
    let next = pharos.apply(&c, LookOptions::default());
    let carried: Vec<_> = next.desktop.widgets.items.iter().filter(|w| crate::user_looks::portable_kind(&w.kind)).map(widget_print).collect();
    let its: Vec<_> = pharos.widgets().iter().map(widget_print).collect();
    assert_eq!(carried, its, "of the kinds a look carries, only its own");
    assert!(next.desktop.widgets.items.iter().any(|w| w.id == note), "the note stays");
    let back = restore(&next, &before).unwrap();
    assert!(back.desktop.widgets.items.iter().any(|w| w.id == note), "and comes back with Restore");
}

/// A config from before looks recorded their widgets: its widgets are
/// cleared like any other.
#[test]
fn an_older_look_config_is_read_safely() {
    let night = find("night-frame").unwrap();
    let mut old = ShellConfig::default();
    old.looks.active = night.id.into();
    old.desktop.widgets.migrated = true;
    let mut items = night.widgets();
    items.push(DesktopWidget {
        id: "clock-9".into(),
        kind: WidgetKind::Clock(ClockWidget {
            face: ClockFace::Binary,
            ..Default::default()
        }),
        ..Default::default()
    });
    old.desktop.widgets.items = items;
    let wave = find("anfushi-wave").unwrap();
    let next = wave.apply(&old, LookOptions::default());
    assert_only_its_widgets(&next, wave, "an older config");
}

#[test]
fn restoring_brings_back_your_widgets_and_keeps_items_you_added() {
    let mine = yours();
    let before = before_snapshot(&mine, "2026-11-11 12:00").unwrap();
    let mut on_look = find("cupertino")
        .unwrap()
        .apply(&mine, LookOptions::default());
    assert!(on_look.dock.magnification && on(&on_look, DOCK_ID));
    on_look.desktop.widgets.add(DesktopWidget {
        kind: WidgetKind::Clock(ClockWidget::default()),
        ..Default::default()
    });
    on_look.bar_mut().left.push("color-picker".into());
    let back = restore(&on_look, &before).unwrap();
    assert_kept(&back, &mine, "restore");
    assert_eq!(
        back.desktop.widgets, mine.desktop.widgets,
        "the desktop from before the first look, exactly"
    );
    assert!(shown_items(&back).iter().any(|i| i == "color-picker"));
    assert_eq!(
        back.dock.magnification, mine.dock.magnification,
        "the look's dock settings go back"
    );
    assert_eq!(back.launcher.look, mine.launcher.look);
}

#[test]
fn the_new_looks_set_what_they_promise() {
    let mine = ShellConfig::default();
    let r = find("redmond")
        .unwrap()
        .apply(&mine, LookOptions::default());
    assert_eq!(r.bar().style, Some(crate::bar_styles::BarStyle::Taskbar));
    assert_eq!(
        (r.bar().position, r.theme.mode),
        (BarPosition::Bottom, ThemeMode::Light)
    );
    assert!(
        r.bar().center.starts_with(&[
            "launcher".to_string(),
            crate::bar_styles::TASKBAR.to_string()
        ]),
        "{:?}",
        r.bar().center
    );
    assert!(on(&r, crate::bar_styles::TASKBAR));
    assert_eq!(
        r.notifications.position,
        crate::alerts::ToastPosition::BottomRight
    );
    let m = find("cupertino").unwrap().apply(&r, LookOptions::default());
    assert_eq!(
        (m.bar().position, m.bar().height, m.bar().style),
        (BarPosition::Top, 26.0, None)
    );
    assert!(on(&m, DOCK_ID) && m.dock.magnification);
    assert_eq!(
        m.launcher.look.style,
        crate::workflow::LauncherStyle::Beacon
    );
    assert!(
        !on(&m, crate::bar_styles::TASKBAR),
        "Redmond's taskbar went with it"
    );
    // A tall bar style must not leave its height on a plain look that does
    // not name one (otherwise Corniche after Expressive keeps a 56 px bar).
    let mut from_expressive = ShellConfig::default();
    crate::bar_styles::BarStyle::Expressive.apply_look(&mut from_expressive);
    let tall_h = from_expressive.bar().height;
    assert!(
        tall_h > crate::defaults::BAR_HEIGHT_PX,
        "precondition: expressive is taller than the default"
    );
    let plain = find("corniche-dusk")
        .unwrap()
        .apply(&from_expressive, LookOptions::default());
    assert_eq!(
        plain.bar().height,
        crate::defaults::BAR_HEIGHT_PX,
        "plain look after a tall style uses the default height, not {tall_h}"
    );
    assert!(plain.bar().style.is_none());
    // Redmond switches a dock you have on off, and gives it back after.
    let mut docked = ShellConfig::default();
    docked.plugins.enabled.push(DOCK_ID.into());
    let r = find("redmond")
        .unwrap()
        .apply(&docked, LookOptions::default());
    assert!(!on(&r, DOCK_ID));
    let back = find("night-frame")
        .unwrap()
        .apply(&r, LookOptions::default());
    assert!(on(&back, DOCK_ID));
    // Zen: the bar hides, hot corners on; the next look puts them back.
    let z = find("zen").unwrap().apply(&mine, LookOptions::default());
    assert!(z.hot_corners.enabled && z.bar().auto_hide.mode == AutoHideMode::Always);
    let after = find("pharos-ink")
        .unwrap()
        .apply(&z, LookOptions::default());
    assert_eq!(after.hot_corners, mine.hot_corners);
    assert_eq!(after.bar().auto_hide, mine.bar().auto_hide);
    // Every bar style preset has a look.
    for style in crate::bar_styles::BarStyle::ALL {
        assert!(
            LOOKS.iter().any(|l| l.bar.style() == Some(style)),
            "{style:?} has a look"
        );
    }
}

/// Antoniadis Garden sets the floating pier, its serif type, olive palette,
/// motion, launcher and toasts, and shares none of them with another look;
/// the next look and restoring give every edge and setting back.
#[test]
fn antoniadis_garden_is_unlike_every_other_look_and_gives_everything_back() {
    use crate::bar_styles::BarStyle;
    let garden = find("antoniadis-garden").unwrap();
    assert!(garden.floating_bar());
    assert_eq!(LOOKS.iter().filter(|l| l.floating_bar()).count(), 1);
    for other in LOOKS.iter().filter(|l| l.id != garden.id) {
        let id = other.id;
        assert_ne!(other.bar.style(), Some(BarStyle::MontazaPier), "{id}: the pier is the garden's");
        assert_ne!(other.variant, garden.variant, "{id}: the only seed-faithful palette");
        assert_ne!(other.display_font, garden.display_font, "{id}: the only serif face");
        assert_ne!(other.motion, garden.motion, "{id}: the only drifting motion");
        assert_ne!(other.toasts, garden.toasts, "{id}: the only centred toasts");
        assert_ne!(other.launcher, garden.launcher, "{id}: the only grid launcher");
        assert_ne!(other.clock.map(|c| c.0), garden.clock.map(|c| c.0), "{id}: the only day numeral");
        let apart = (other.seed.2 - garden.seed.2).rem_euclid(360.0);
        assert!(apart.min(360.0 - apart) >= 20.0, "{id}: a hue of its own ({apart}°)");
    }
    let mine = yours();
    let g = garden.apply(&mine, LookOptions::default());
    assert_eq!(g.bar().style, Some(BarStyle::MontazaPier));
    assert!(g.bar().floating_frame && g.bar().capsule_outline);
    assert!(g.bar().side_gap > mine.bar().side_gap);
    assert_eq!(
        (g.bar().layout, g.bar().position, g.theme.mode),
        (BarLayout::MinimalEdge, BarPosition::Top, ThemeMode::Light)
    );
    assert_eq!(g.typography.display_font, "Amiri");
    assert_eq!(g.notifications.position, crate::alerts::ToastPosition::TopCenter);
    assert_eq!(g.launcher.look.layout, crate::workflow::LauncherLayout::Grid);
    assert_ne!(g.motion, mine.motion, "the drift is on");
    assert!(matches!(
        g.theme.source,
        ThemeSource::Seed { variant: SchemeVariant::Fidelity, .. }
    ));
    let next = find("corniche-dusk").unwrap().apply(&g, LookOptions::default());
    assert!(next.bar().style.is_none());
    assert!(!next.bar().floating_frame && !next.bar().capsule_outline);
    assert_eq!(next.bar().side_gap, mine.bar().side_gap, "your side gap is back");
    assert_eq!(next.notifications.position, mine.notifications.position);
    assert_eq!(next.launcher.look, mine.launcher.look);
    assert_eq!(next.motion, mine.motion);
    // Restoring brings the exact setup back. From `yours()` every look's
    // restore leaves `wallpaper.desktop_clock` off, so this round trip
    // starts from the round-trip tests' kind of setup.
    let mut plain = ShellConfig::default();
    plain.bar_mut().side_gap = 14.0;
    plain.typography.display_font = "Cairo".into();
    let before = before_snapshot(&plain, "2026-12-16 08:00").expect("own setup is snapshotted");
    let g = garden.apply(&plain, LookOptions::default());
    assert_ne!(g.bar().side_gap, 14.0, "the pier's own gaps while it is on");
    assert_eq!(restore(&g, &before).unwrap(), plain, "garden → restore is exact");
    // Look to Look: the next look gives your own side gap back.
    let next = find("corniche-dusk").unwrap().apply(&g, LookOptions::default());
    assert_eq!(next.bar().side_gap, 14.0, "your gap after the garden, not the shipped one");
    let again = garden.apply(&next, LookOptions::default());
    let last = find("souk-tiles").unwrap().apply(&again, LookOptions::default());
    assert_eq!(last.bar().side_gap, 14.0, "and again through a styled look");
}

/// Ink Rush draws everything inked and gives the ink back on leaving; its
/// widgets are comic panels whose text stays on their plate's colour.
#[test]
fn ink_rush_inks_the_desktop_and_the_next_look_takes_it_back() {
    let mine = yours();
    let ink = find("ink-rush").unwrap();
    let c = ink.apply(&mine, LookOptions::default());
    assert!(c.style.ink.is_on() && c.style.ink.outline() >= 2.0 && c.style.ink.shadow() > 0.0);
    assert_eq!(
        c.style.ink.texture,
        crate::desktop::SurfaceTexture::Halftone
    );
    assert!(c.style.ink.bubbles, "notifications are speech bubbles");
    assert!(on(&c, DOCK_ID));
    for w in ink.widgets() {
        if let WidgetKind::Clock(clock) = &w.kind {
            assert_eq!(clock.look.shadow, crate::desktop_widgets::ShadowKind::Hard);
            assert_eq!(
                clock.look.plate,
                crate::desktop_widgets::Plate::Solid,
                "a solid plate keeps the text's contrast"
            );
            assert_eq!(
                clock.look.outline_tone,
                crate::desktop_widgets::Tone::OnSurface,
                "the outline is light on a dark plate"
            );
        }
    }
    assert_kept(&c, &mine, "ink-rush");
    let after = find("pharos-ink")
        .unwrap()
        .apply(&c, LookOptions::default());
    assert_eq!(
        after.style.ink, mine.style.ink,
        "the ink goes with its look"
    );
    // Ink you set yourself afterwards stays yours.
    let mut tuned = c.clone();
    tuned.style.ink.outline = 2.0;
    let after = find("pharos-ink")
        .unwrap()
        .apply(&tuned, LookOptions::default());
    assert_eq!(after.style.ink.outline, 2.0);
    // The ink style round-trips and an old config has none.
    let back: ShellConfig = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
    assert_eq!(back.style.ink, c.style.ink);
    let old: ShellConfig = toml::from_str("[style]\nshadows = true\n").unwrap();
    assert!(!old.style.ink.is_on());
}

#[test]
fn every_look_restores_custom_items_to_their_original_vertical_bar_groups() {
    use crate::bar_styles::{BarStyle, ItemZone};
    let mut original = ShellConfig::default();
    BarStyle::RamlTram.apply(&mut original);
    let custom = ["my-chat", "my-backups", "my-notes"];
    original.side_bars.left.middle = custom.iter().map(|id| (*id).into()).collect();
    for id in custom {
        crate::bar_items::mark_yours(&mut original, id);
    }
    let before = before_snapshot(&original, "2026-11-14 00:00").unwrap();
    for look in &LOOKS {
        let changed = look.apply(&original, LookOptions::default());
        let restored = restore(&changed, &before).unwrap();
        assert_eq!(
            restored.side_bars.left.middle, original.side_bars.left.middle,
            "{}: the vertical middle group must return",
            look.id
        );
        for id in custom {
            let placements: Vec<_> = ItemZone::ALL
                .into_iter()
                .filter(|zone| zone.get(&restored).iter().any(|item| item == id))
                .collect();
            assert_eq!(
                placements,
                [ItemZone::RailMiddle],
                "{}: {id} must appear only on the vertical bar",
                look.id
            );
        }
    }
}

#[test]
fn every_bar_style_restores_all_nine_plugin_zones_after_each_look_and_reload() {
    use crate::bar_styles::{BarStyle, ItemZone};
    for style in BarStyle::ALL {
        let mut original = ShellConfig::default();
        style.apply(&mut original);
        original.side_bars.enabled = true;
        original.side_bars.left.enabled = true;
        original.side_bars.right.enabled = true;
        for (index, zone) in ItemZone::ALL.into_iter().enumerate() {
            let id = format!("my-zone-{index}");
            zone.list(&mut original).push(id.clone());
            crate::bar_items::mark_yours(&mut original, &id);
        }
        let before = before_snapshot(&original, "2026-11-14 00:00").unwrap();
        for look in &LOOKS {
            let changed = look.apply(&original, LookOptions::default());
            let changed: ShellConfig = toml::from_str(&toml::to_string(&changed).unwrap()).unwrap();
            let restored = restore(&changed, &before).unwrap();
            for zone in ItemZone::ALL {
                assert_eq!(
                    zone.get(&restored),
                    zone.get(&original),
                    "{style:?} → {} → restore: {zone:?}",
                    look.id
                );
            }
        }
    }
}

#[test]
fn a_monitor_column_over_a_music_card_moves_up() {
    let column = |id: &str| {
        let look = LOOKS.iter().find(|l| l.id == id).expect("a look");
        look.widgets()
            .into_iter()
            .find(|w| matches!(w.kind, WidgetKind::Monitor(_)))
            .expect("a monitor column")
            .place
    };
    let (over_card, alone) = (column("corniche-dusk"), column("phosphor"));
    assert_eq!(over_card.anchor, Anchor::Left);
    assert!(over_card.y < 0.0, "clear of the card under it");
    assert_eq!(alone.y, 0.0, "nothing under it: it stays in the middle");
}

/// A Look's painted widgets and its cards, each as `(anchor on screen)`.
fn sides(c: &ShellConfig) -> (Vec<Anchor>, Vec<Anchor>) {
    let rtl = c.general.locale.is_rtl();
    let (cards, painted): (Vec<_>, Vec<_>) = look_widgets(c).into_iter().partition(|w| cards::as_card(w).is_some());
    let shown = |w: &DesktopWidget| if rtl { w.place.anchor.mirrored() } else { w.place.anchor };
    (painted.iter().map(|w| w.place.anchor).collect(), cards.iter().map(shown).collect())
}

fn in_language(lang: mandara_i18n::Lang) -> ShellConfig {
    let mut c = ShellConfig::default();
    c.general.locale = crate::Locale::from_lang(lang);
    c
}

/// In a language read from right to left, a Look's clock moves over with its
/// cards, so no card lands on it.
#[test]
fn a_looks_clock_and_cards_turn_together() {
    use mandara_i18n::Lang;
    for look in LOOKS {
        let en = look.apply(&in_language(Lang::En), LookOptions::default());
        let (painted, cards) = sides(&en);
        for lang in [Lang::Ar, Lang::Fa, Lang::Ur] {
            let applied = look.apply(&in_language(lang), LookOptions::default());
            let turned = |list: &[Anchor]| list.iter().map(|a| a.mirrored()).collect::<Vec<_>>();
            assert_eq!(sides(&applied), (turned(&painted), turned(&cards)), "{} in {lang:?}", look.id);
            // Changing the language later gives the same desktop.
            let mut changed = en.clone();
            changed.general.locale = applied.general.locale;
            let had = !look.widgets().is_empty();
            assert_eq!(follow_direction(&mut changed), had, "{}", look.id);
            assert_eq!(changed.desktop.widgets, applied.desktop.widgets, "{} changed to {lang:?}", look.id);
            assert!(!follow_direction(&mut changed), "once");
            assert_eq!(changed.looks.print, crate::user_looks::owned_print(&changed), "{}: not a change of yours", look.id);
            // And back.
            changed.general.locale = en.general.locale;
            follow_direction(&mut changed);
            assert_eq!((changed.desktop.widgets, changed.looks), (en.desktop.widgets.clone(), en.looks.clone()), "{} back", look.id);
        }
    }
}

/// What you moved yourself stays; the store turns the rest on a change of
/// language.
#[test]
fn a_widget_you_moved_keeps_its_place_in_every_language() {
    let mut store = crate::ConfigStore::open(tempfile::tempdir().unwrap().path().join("c.toml")).unwrap();
    store.replace(find("corniche-dusk").unwrap().apply(&in_language(mandara_i18n::Lang::En), LookOptions::default()));
    let clock = |c: &ShellConfig| c.desktop.widgets.items.iter().find(|w| matches!(w.kind, WidgetKind::Clock(_))).unwrap().place.clone();
    let monitor = |c: &ShellConfig| c.desktop.widgets.items.iter().find(|w| matches!(w.kind, WidgetKind::Monitor(_))).unwrap().place.anchor;
    store.update(|c| {
        let w = c.desktop.widgets.items.iter_mut().find(|w| matches!(w.kind, WidgetKind::Clock(_))).unwrap();
        w.place.y += 0.1;
    });
    let (moved, side) = (clock(store.get()), monitor(store.get()));
    store.update(|c| c.general.locale = crate::Locale::from_lang(mandara_i18n::Lang::Ar));
    assert_eq!(clock(store.get()), moved);
    assert_eq!(monitor(store.get()), side.mirrored());
}

/// Each widget is compared with its own first position: another setting you
/// changed doesn't hold it back, and moving it to where the Look put a
/// different widget is still a move of yours.
#[test]
fn a_widget_follows_the_language_from_its_own_first_position() {
    use mandara_i18n::Lang;
    let look = find("corniche-dusk").unwrap();
    let on = look.apply(&in_language(Lang::En), LookOptions::default());
    let at = |c: &ShellConfig, kind: &str| c.desktop.widgets.items.iter().position(|w| w.kind.id() == kind).unwrap();
    let (clock, monitor) = (at(&on, "clock"), at(&on, "monitor"));
    for (own, recorded) in [(false, true), (true, true), (false, false)] {
        let mut c = on.clone();
        if own {
            c.looks.active = "mine".into();
        }
        if !recorded {
            c.looks.widgets.iter_mut().for_each(|o| o.at.clear());
        }
        c.desktop.widgets.items[clock].place.opacity = 0.8;
        c.desktop.widgets.items[monitor].place = c.desktop.widgets.items[clock].place.clone();
        let before = c.desktop.widgets.items.clone();
        c.general.locale = crate::Locale::from_lang(Lang::Ar);
        assert!(follow_direction(&mut c));
        let now = &c.desktop.widgets.items;
        assert_eq!(now[clock].place.anchor, before[clock].place.anchor.mirrored(), "own {own}, recorded {recorded}");
        assert_eq!(now[monitor], before[monitor], "own {own}, recorded {recorded}");
        c.general.locale = crate::Locale::from_lang(Lang::En);
        assert!(follow_direction(&mut c));
        assert_eq!(c.desktop.widgets.items, before, "and back");
    }
}

/// A Look picked here while another program changed the language in the file
/// ends up on the right side whichever of the two is read first.
#[test]
fn a_look_and_a_language_changed_at_once_agree() {
    use mandara_i18n::Lang;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let look = |id: &str, lang| find(id).unwrap().apply(&in_language(lang), LookOptions::default());
    let want = look("pharos-ink", Lang::Ar);
    let places = |c: &ShellConfig| c.desktop.widgets.items.iter().map(|w| w.place.clone()).collect::<Vec<_>>();
    for look_is_read_first in [false, true] {
        let mut store = crate::ConfigStore::open(&path).unwrap();
        store.replace(look("corniche-dusk", Lang::En));
        store.flush().unwrap();
        let mut other = crate::ConfigStore::open(&path).unwrap();
        store.replace(find("pharos-ink").unwrap().apply(store.get(), LookOptions::default()));
        other.update(|c| c.general.locale = crate::Locale::from_lang(Lang::Ar));
        let (first, last) = if look_is_read_first { (&mut store, &mut other) } else { (&mut other, &mut store) };
        first.flush().unwrap();
        last.reload_from_disk().unwrap();
        assert_eq!(places(last.get()), places(&want), "look read first: {look_is_read_first}");
        assert_eq!(last.get().looks.mirrored, Some(true));
    }
}

/// A file from before the clock followed the language is put right once, and
/// your own Look stays as you arranged it.
#[test]
fn an_older_arabic_setup_is_put_right_when_it_is_read() {
    let ar = in_language(mandara_i18n::Lang::Ar);
    let look = find("pharos-ink").unwrap();
    let right = look.apply(&ar, LookOptions::default());
    let mut old = look.apply(&in_language(mandara_i18n::Lang::En), LookOptions::default());
    old.general.locale = ar.general.locale;
    old.looks.mirrored = None;
    // A later release changed more about the widgets than their place.
    old.looks.widgets.iter_mut().for_each(|o| {
        o.print = "stale".into();
        o.at.clear();
    });
    let mut yours = old.clone();
    assert!(crate::upgrade::upgrade(&mut old));
    assert_eq!(old.desktop.widgets, right.desktop.widgets);
    assert!(!crate::upgrade::upgrade(&mut old));
    yours.looks.active = "my-own-look".into();
    let before = yours.desktop.widgets.clone();
    assert!(crate::upgrade::upgrade(&mut yours));
    assert_eq!(yours.desktop.widgets, before);
    // Left to right, an older file is as it was.
    let mut english = look.apply(&in_language(mandara_i18n::Lang::En), LookOptions::default());
    english.looks.mirrored = None;
    assert!(!crate::upgrade::upgrade(&mut english));
}

/// A Look you saved holds one layout, turned to the language you pick it in.
#[test]
fn your_own_look_turns_with_the_language_too() {
    use crate::user_looks::{UserLook, delta_over};
    use mandara_i18n::Lang;
    let parent = find("corniche-dusk").unwrap();
    let locale = |lang| crate::Locale::from_lang(lang);
    let mut en = parent.apply(&in_language(Lang::En), LookOptions::default());
    en.desktop.widgets.items.iter_mut().find(|w| matches!(w.kind, WidgetKind::Clock(_))).unwrap().place.x += 0.07;
    // The same desktop, arranged in Arabic.
    let mut ar = en.clone();
    ar.general.locale = locale(Lang::Ar);
    ar.desktop.widgets.items.iter_mut().for_each(mirror);
    assert_eq!(delta_over(parent, &ar).widgets, delta_over(parent, &en).widgets, "one layout, whichever language it was saved in");
    let mine = UserLook::child(parent, delta_over(parent, &en), &[], "2026-12-26");
    for (lang, want) in [(Lang::En, &en), (Lang::Ar, &ar)] {
        let on = mine.apply(&in_language(lang), LookOptions::default()).unwrap();
        let places = |c: &ShellConfig| c.desktop.widgets.items.iter().map(|w| w.place.clone()).collect::<Vec<_>>();
        assert_eq!(places(&on), places(want), "{lang:?}");
        // Changing the language turns it, and it is still that Look.
        let mut turned = on.clone();
        turned.general.locale = locale(if lang == Lang::En { Lang::Ar } else { Lang::En });
        assert!(follow_direction(&mut turned));
        assert_eq!(places(&turned), places(if lang == Lang::En { &ar } else { &en }));
        assert_eq!(turned.looks.print, crate::user_looks::owned_print(&turned));
    }
}

/// Hiding an item is yours: a Look that moves it to its rail keeps it
/// hidden there, and restoring your setup keeps what you hid or showed
/// while the Look was on.
#[test]
fn looks_and_restore_keep_what_you_hid() {
    let ws = "workspaces".to_string();
    let look = LOOKS
        .iter()
        .find(|l| {
            let c = l.apply(&ShellConfig::default(), LookOptions::default());
            c.side_bar_on(false) && c.side_bars.left.shows_item(&ws)
        })
        .expect("a Look with the workspaces on its rail");
    let mut mine = ShellConfig::default();
    mine.bar_mut().hidden_items = vec![ws.clone()];
    let before = before_snapshot(&mine, "2026-12-29").unwrap();
    let mut on = look.apply(&mine, LookOptions::default());
    assert!(!on.side_bars.left.shows_item(&ws), "{}: hidden on the rail", look.id);
    assert!(!restore(&on, &before).unwrap().bar().shows_item(&ws));
    // Shown while the Look is on, and something else hidden.
    on.side_bars.left.hidden_items.clear();
    on.bar_mut().hidden_items = vec!["clock".into()];
    let back = restore(&on, &before).unwrap();
    assert!(back.bar().shows_item(&ws));
    assert!(back.bar().hidden_items.contains(&"clock".to_string()));
}
