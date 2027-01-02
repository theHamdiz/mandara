//! Your Looks: children, files, checks and safety.
use super::*;
use crate::desktop_widgets::{Anchor, ClockFace, ClockWidget, Placement};

fn tmp(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("mandara-user-looks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn corniche() -> &'static LookDef {
    looks::find("corniche-dusk").unwrap()
}

/// Applied fresh, no Look reads as customized.
#[test]
fn a_freshly_applied_look_is_not_customized() {
    for look in &looks::LOOKS {
        let c = look.apply(&ShellConfig::default(), LookOptions::default());
        assert_eq!(customized(&c, None), Customized::No, "{}", look.id);
        // Applying it again over itself changes nothing it owns.
        let again = look.apply(&c, LookOptions::default());
        assert_eq!(
            projection(&again),
            projection(&c),
            "{}: applying is idempotent",
            look.id
        );
        assert!(
            delta_over(look, &c).is_empty(),
            "{}: {:?}",
            look.id,
            delta_over(look, &c)
        );
    }
}

#[test]
fn a_change_makes_a_child_that_reproduces_it() {
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    c.typography.ui_font = "Cairo".into();
    c.bar_mut().position = crate::BarPosition::Bottom;
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!("customized")
    };
    assert_eq!(parent.id, "corniche-dusk");
    assert_eq!(
        crate::profiles::get_path(&delta.settings, "typography.ui_font").and_then(Value::as_str),
        Some("Cairo")
    );
    let child = UserLook::child(parent, delta, &[], "2026-11-11");
    assert_eq!(child.name, "Corniche Dusk · Custom");
    assert!(valid_id(&child.id) && looks::find(&child.id).is_none());
    // Applying the child elsewhere gives the same Look-owned settings.
    let again = child
        .apply(&ShellConfig::default(), LookOptions::default())
        .unwrap();
    assert_eq!(again.typography.ui_font, "Cairo");
    assert_eq!(again.bar().position, crate::BarPosition::Bottom);
    assert_eq!(again.looks.active, child.id);
    assert_eq!(customized(&again, Some(&child)), Customized::No);
    // The built-in Look is never touched.
    assert_eq!(looks::find("corniche-dusk").unwrap().ui_font, "Inter");
    // A second child of the same parent is numbered.
    let taken = vec![child.name.clone()];
    let second = UserLook::child(parent, Delta::default(), &taken, "2026-11-11");
    assert_eq!(second.name, "Corniche Dusk · Custom 2");
}

/// The child keeps only what you changed: a parent improved later passes
/// its other settings on.
/// A Look's bar changes are stored under the portable `bar` name and apply
/// to whichever bar is primary, not to a bar that happens to be `main`.
#[test]
fn a_looks_bar_changes_follow_the_primary_bar() {
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    let extra = c.bars.next_id();
    c.bars.add(crate::BarConfig::default(), None);
    c.bars.make_primary(&extra);
    c.bar_mut().height = 44.0;
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!("customized")
    };
    assert!(
        crate::profiles::get_path(&delta.settings, "bar").is_some()
            || delta.unset.iter().any(|p| p.starts_with("bar.")),
        "the primary is named portably: {:?}",
        delta.settings
    );
    let child = UserLook::child(parent, delta, &[], "2026-11-11");
    let applied = child
        .apply(&c, LookOptions::default())
        .expect("the look applies");
    assert_eq!(
        applied.bars.get(&extra).map(|b| b.height),
        Some(44.0),
        "the change lands on the bar that is primary now"
    );
}

#[test]
fn a_child_inherits_what_it_did_not_change() {
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    c.typography.ui_font = "Cairo".into();
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!()
    };
    let child = UserLook::child(parent, delta, &[], "");
    assert_eq!(child.settings.len(), 1, "{:?}", child.settings);
    // "A newer parent": a different radius scale.
    let mut newer = *corniche();
    newer.radius_scale = 1.4;
    let applied = newer.apply_layered(
        &ShellConfig::default(),
        LookOptions::default(),
        Some(&child.delta()),
        &child.id,
    );
    assert_eq!(applied.style.radius_scale, 1.4, "inherited from the parent");
    assert_eq!(applied.typography.ui_font, "Cairo", "your change stays");
}

#[test]
fn any_widget_change_is_a_customization_that_records_the_desktop() {
    let look = corniche().apply(&ShellConfig::default(), LookOptions::default());
    assert_eq!(customized(&look, None), Customized::No, "untouched");
    // A widget you add makes it a look of your own, and that look keeps it.
    let mut added = look.clone();
    added.desktop.widgets.add(DesktopWidget {
        kind: WidgetKind::Clock(ClockWidget {
            face: ClockFace::Analog,
            ..Default::default()
        }),
        ..Default::default()
    });
    let Customized::Changed { delta, .. } = customized(&added, None) else {
        panic!("adding a widget is a change")
    };
    let widgets = delta.widgets.clone().expect("the desktop is recorded");
    assert_eq!(widgets.len(), corniche().widgets().len() + 1);
    // Applying that look of yours puts exactly that desktop back.
    let child = UserLook::child(corniche(), delta, &[], "2026-12-19");
    let back = child.apply(&ShellConfig::default(), LookOptions::default()).unwrap();
    let prints = |w: &[DesktopWidget]| w.iter().map(crate::looks::widget_print).collect::<Vec<_>>();
    assert_eq!(prints(&back.desktop.widgets.items), prints(&widgets));
    // Removing the look's clock is a change too.
    let mut removed = look.clone();
    let clock = removed.looks.widgets[0].id.clone();
    removed.desktop.widgets.items.retain(|w| w.id != clock);
    let Customized::Changed { delta, .. } = customized(&removed, None) else {
        panic!("removing a widget is a change")
    };
    assert_eq!(
        delta.widgets.map(|w| w.len()),
        Some(corniche().widgets().len() - 1)
    );
}

/// A switch (from Studio or the command line) first keeps what you
/// changed as a look of your own, so it never rests on the watcher's pause.
#[test]
fn changes_are_kept_before_a_switch() {
    let dir = tmp("keep");
    let look = corniche().apply(&ShellConfig::default(), LookOptions::default());
    assert_eq!(keep_changes_in(&dir, &look, "2026-12-19").unwrap(), None, "untouched");
    let mut c = look.clone();
    c.desktop.widgets.add(DesktopWidget {
        kind: WidgetKind::Clock(ClockWidget { face: ClockFace::Analog, ..Default::default() }),
        ..Default::default()
    });
    let kept = keep_changes_in(&dir, &c, "2026-12-19").unwrap().expect("kept");
    assert_eq!(kept.delta().widgets.map(|w| w.len()), Some(corniche().widgets().len() + 1));
    assert_eq!(list_in(&dir), vec![kept.clone()]);
    // On a look of yours, every later change goes into it, however long ago
    // it was made: no copy of it, whatever its name.
    let mut on_it = c.clone();
    on_it.looks.active = kept.id.clone();
    on_it.desktop.widgets.items[0].place.x = 0.4;
    let again = keep_changes_in(&dir, &on_it, "2026-12-19").unwrap().expect("kept");
    assert_eq!(again.id, kept.id);
    rename_in(&dir, &kept.id, "Evening").unwrap();
    on_it.style.radius_scale = 0.3;
    // The palette from the wallpaper is a change like any other.
    on_it.theme.source = mandara_theme::ThemeSource::Wallpaper { variant: Default::default(), seed: 0, path: PathBuf::from("/tmp/wall.png") };
    let named = keep_changes_in(&dir, &on_it, "2026-12-28").unwrap().expect("kept");
    assert_eq!((named.id.as_str(), named.name.as_str(), named.created.as_str()), (kept.id.as_str(), "Evening", "2026-12-19"));
    assert!(named.wallpaper_colors);
    assert_eq!(list_in(&dir), vec![named.clone()]);
    // Only the palette changes back: that is kept too.
    on_it.looks.print = owned_print(&on_it);
    assert_eq!(keep_changes_in(&dir, &on_it, "2026-12-28").unwrap(), None);
    on_it.theme.source = look.theme.source.clone();
    let back = keep_changes_in(&dir, &on_it, "2026-12-28").unwrap().expect("kept");
    assert_eq!((back.wallpaper_colors, &back.settings), (false, &named.settings));
    assert_eq!(list_in(&dir).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn files_round_trip_and_are_safe() {
    let dir = tmp("roundtrip");
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    c.typography.display_font = "Cairo".into();
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!()
    };
    let child = UserLook::child(parent, delta, &[], "2026-11-11");
    save_in(&dir, &child).unwrap();
    assert_eq!(find_in(&dir, &child.id), Some(child.clone()));
    let text = export_text_in(&dir, &child.id, "2026-11-11").unwrap();
    assert!(text.contains("format = 1") && text.contains("parent = \"corniche-dusk\""));
    // Importing it beside the original: own id, numbered name.
    let imported = import_in(&dir, &text).unwrap();
    assert_ne!(imported.id, child.id);
    assert_eq!(imported.name, "Corniche Dusk · Custom (2)");
    assert_eq!(imported.settings, child.settings);
    // Rename, duplicate, delete.
    let renamed = rename_in(&dir, &child.id, "Evening").unwrap();
    assert_eq!(
        (renamed.id.as_str(), renamed.name.as_str()),
        (child.id.as_str(), "Evening")
    );
    let copy = duplicate_in(&dir, &child.id).unwrap();
    assert_eq!(copy.name, "Evening copy");
    assert_eq!(list_in(&dir).len(), 3);
    delete_in(&dir, &copy.id).unwrap();
    assert_eq!(list_in(&dir).len(), 2);
    // A built-in Look exports too, and imports as one of yours.
    let builtin = export_text_in(&dir, "phosphor", "").unwrap();
    let mine = import_in(&dir, &builtin).unwrap();
    assert_eq!(mine.parent, "phosphor");
    assert_ne!(mine.id, "phosphor");
    assert!(
        save_in(
            &dir,
            &UserLook {
                id: "phosphor".into(),
                ..mine
            }
        )
        .is_err(),
        "never written over a built-in"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn file(extra: &str) -> String {
    format!("format = 1\nid = \"x\"\nname = \"X\"\nparent = \"corniche-dusk\"\n{extra}")
}

/// An imported Look may unset a whole section, but which sliders are
/// visualizers in it stays your choice.
#[test]
fn a_look_that_unsets_the_style_keeps_your_visualizer_sliders() {
    use crate::desktop::{SliderVisualizer, SliderVisualizerRate, SliderVisualizerStyle};
    let look = parse(&file("unset = [\"style\"]\n")).expect("a section may be unset");
    let mut mine = ShellConfig::default();
    mine.style.slider_visualizer = SliderVisualizer::Both;
    mine.style.slider_visualizer_style = SliderVisualizerStyle::Wave;
    mine.style.slider_visualizer_rate = SliderVisualizerRate::Thirty;
    mine.style.slider_visualizer_sensitivity = 1.5;
    mine.style.slider_visualizer_smoothing = 0.5;
    mine.style.radius_scale = 0.25;
    look.delta().merge_into(&mut mine);
    assert_eq!(mine.style.radius_scale, ShellConfig::default().style.radius_scale, "the style was unset");
    assert_eq!((mine.style.slider_visualizer, mine.style.slider_visualizer_style), (SliderVisualizer::Both, SliderVisualizerStyle::Wave));
    assert_eq!((mine.style.slider_visualizer_rate, mine.style.slider_visualizer_sensitivity, mine.style.slider_visualizer_smoothing), (SliderVisualizerRate::Thirty, 1.5, 0.5));
}

#[test]
fn import_refuses_what_a_look_cannot_hold() {
    assert!(parse(&file("")).is_ok());
    let bad = [
        ("malformed", "format = = 1".to_string()),
        ("unknown top-level key", file("evil = true\n")),
        ("newer format", file("").replace("format = 1", "format = 9")),
        ("unknown parent", file("").replace("corniche-dusk", "nope")),
        (
            "path traversal in the id",
            file("").replace("id = \"x\"", "id = \"../../x\""),
        ),
        (
            "control characters",
            file("").replace("name = \"X\"", "name = \"X\\u0007\""),
        ),
        (
            "a setting a look doesn't own",
            file("[settings.launcher]\nenabled = false\n"),
        ),
        (
            "plugin settings",
            file("[settings.plugins.settings.weather]\napi_key = \"k\"\n"),
        ),
        (
            "a command",
            file("[settings.hot_corners.top_left]\naction = \"command\"\n"),
        ),
        (
            "the bar's middle click running a command",
            file("[settings.bar.middle_click]\naction = \"command\"\n"),
        ),
        (
            "a command key",
            file("[settings.hot_corners.top_left]\ncommand = \"rm -rf ~\"\n"),
        ),
        (
            "a path value",
            file("[settings.typography]\nui_font = \"../../etc/passwd\"\n"),
        ),
        (
            "a wallpaper image",
            file(
                "[settings.theme.source]\nkind = \"wallpaper\"\npath = \"/home/me/w.png\"\nvariant = \"vibrant\"\n",
            ),
        ),
        (
            "a theme that isn't built in",
            file("[settings.theme.source]\nkind = \"preset\"\npreset = \"my-secret-theme\"\n"),
        ),
        (
            "an unknown key in a section",
            file("[settings.bar]\nnot_a_setting = 3\n"),
        ),
        (
            "a value that doesn't fit",
            file("[settings.bar]\nposition = \"diagonal\"\n"),
        ),
        ("unset outside", file("unset = [\"plugins.enabled\"]\n")),
        (
            "a photo widget",
            file("[[widgets]]\nid = \"photo-1\"\nkind = \"photo\"\n"),
        ),
        (
            "a widget on one display",
            file(
                "[[widgets]]\nid = \"clock-1\"\nkind = \"clock\"\n[widgets.place]\ndisplays = [\"DP-1\"]\n",
            ),
        ),
        (
            "oversized",
            file(&format!("author = \"{}\"\n", "a".repeat(MAX_FILE_BYTES))),
        ),
    ];
    for (what, text) in bad {
        assert!(parse(&text).is_err(), "{what} must be refused");
    }
}

#[test]
fn export_leaves_out_anything_personal() {
    let mut look = UserLook::child(corniche(), Delta::default(), &[], "");
    let mut theme = Table::new();
    let mut src = Table::new();
    src.insert("kind".into(), Value::String("wallpaper".into()));
    src.insert(
        "path".into(),
        Value::String("/home/me/Pictures/me.png".into()),
    );
    theme.insert("source".into(), Value::Table(src));
    look.settings.insert("theme".into(), Value::Table(theme));
    let mut bar = Table::new();
    bar.insert("monitors".into(), Value::String("DP-1".into()));
    look.settings.insert("bar".into(), Value::Table(bar));
    let mut plugins = Table::new();
    plugins.insert("enabled".into(), Value::Array(vec![]));
    look.settings
        .insert("plugins".into(), Value::Table(plugins));
    look.widgets = Some(vec![
        DesktopWidget {
            kind: WidgetKind::Clock(ClockWidget::default()),
            place: Placement {
                displays: vec!["HDMI-A-1".into()],
                anchor: Anchor::Top,
                ..Default::default()
            },
            ..Default::default()
        },
        DesktopWidget {
            kind: WidgetKind::Photo(Default::default()),
            ..Default::default()
        },
    ]);
    let text = look.to_text().unwrap();
    for leak in ["/home/me", "DP-1", "HDMI-A-1", "photo", "plugins"] {
        assert!(!text.contains(leak), "{leak} leaked:\n{text}");
    }
    let back = parse(&text).expect("an export always imports");
    assert!(
        back.wallpaper_colors,
        "the wallpaper palette is kept as the flag"
    );
    assert_eq!(back.widgets.map(|w| w.len()), Some(1));
}

/// A Look of yours that sets Montaza Pier records the receiving bar's own
/// side gap, as picking the pier does, never the author's: clearing the
/// style or the next Look gives the receiver's gap back, from the Look as
/// exported too. A gap the Look sets itself stays.
#[test]
fn a_look_that_sets_the_pier_gives_the_receivers_own_gap_back() {
    use crate::bar_styles::{BarStyle, clear};
    let pier = BarStyle::MontazaPier.side_gap().unwrap();
    let mut author = corniche().apply(&ShellConfig::default(), LookOptions::default());
    author.bar_mut().side_gap = 20.0;
    BarStyle::MontazaPier.apply(&mut author);
    let Customized::Changed { parent, delta } = customized(&author, None) else {
        panic!("customized")
    };
    assert!(
        crate::profiles::get_path(&delta.settings, "bar.style_items").is_none(),
        "the author's record stays theirs"
    );
    let child = UserLook::child(parent, delta, &[], "2026-12-17");
    // Saved, exported, and imported by another person: the file reads back.
    let dir = tmp("pier-gap");
    save_in(&dir, &child).unwrap();
    assert_eq!(find_in(&dir, &child.id).as_ref(), Some(&child), "your saved Look is listed");
    let text = export_text_in(&dir, &child.id, "2026-12-17").unwrap();
    assert!(!text.contains("side_gap_was"), "{text}");
    let shared = import_in(&dir, &text).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let mut mine = ShellConfig::default();
    mine.bar_mut().side_gap = 14.0;
    for look in [&child, &shared] {
        let on = look.apply(&mine, LookOptions::default()).unwrap();
        assert_eq!((on.bar().style, on.bar().side_gap), (Some(BarStyle::MontazaPier), pier));
        assert_eq!(on.bar().style_items.side_gap_was, Some(14.0), "this bar's own gap");
        let mut off = on.clone();
        clear(&mut off);
        assert_eq!(off.bar().side_gap, 14.0, "clearing the style");
        let next = corniche().apply(&on, LookOptions::default());
        assert_eq!(next.bar().side_gap, 14.0, "the next Look");
        let again = look.apply(&on, LookOptions::default()).unwrap();
        assert_eq!(again.bar().style_items.side_gap_was, Some(14.0), "applied over itself");
        assert_eq!(projection(&again), projection(&on));
    }
    // A gap the author set on the pier is the author's own, like any gap
    // they set: the Look leaves the receiver's gap as it is.
    author.bar_mut().side_gap = 15.0;
    let Customized::Changed { parent, delta } = customized(&author, None) else {
        panic!("customized")
    };
    let wider = UserLook::child(parent, delta, &[], "2026-12-17");
    let on = wider.apply(&mine, LookOptions::default()).unwrap();
    assert_eq!((on.bar().style, on.bar().side_gap), (Some(BarStyle::MontazaPier), 14.0));
    assert_eq!(on.bar().style_items.side_gap_was, None);
    let mut off = on.clone();
    clear(&mut off);
    assert_eq!(off.bar().side_gap, 14.0);
    // A styled Look without the pier leaves your gap and records nothing.
    let styled = looks::LOOKS
        .iter()
        .find(|l| l.bar.style().is_some_and(|s| s.side_gap().is_none()))
        .expect("a styled look");
    let on = styled.apply(&mine, LookOptions::default());
    assert_eq!((on.bar().side_gap, on.bar().style_items.side_gap_was), (14.0, None));
}

/// A Look never makes the bar run a command: a Look of yours still saves and
/// imports while your middle click runs one, and a file that sets the middle
/// click to `command` is refused (applying it would run whatever command you
/// saved there, like a hot corner would).
#[test]
fn a_look_never_makes_the_bar_run_your_command() {
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    c.bar_mut().middle_click.action = crate::desktop::CornerAction::Command;
    c.bar_mut().middle_click.command = "my-script".into();
    c.bar_mut().position = crate::BarPosition::Bottom;
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!("customized")
    };
    let child = UserLook::child(parent, delta, &[], "2026-12-17");
    let text = child.to_text().unwrap();
    assert!(!text.contains("command") && !text.contains("middle_click"), "{text}");
    assert!(parse(&text).is_ok(), "{text}");
    let held = text.replace(
        "[settings.bar]\n",
        "[settings.bar.middle_click]\naction = \"command\"\n\n[settings.bar]\n",
    );
    assert!(held.contains("action = \"command\""), "{held}");
    assert!(parse(&held).is_err(), "{held}");
}

/// A Look of yours that changes the bar reads back from its file: the
/// check reads each value where the primary bar is (`bars.<id>`), not under
/// the portable `bar` name the file uses. A value that doesn't fit is still
/// refused.
#[test]
fn a_look_that_changes_the_bar_reads_back_from_its_file() {
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    c.bar_mut().position = crate::BarPosition::Bottom;
    let Customized::Changed { parent, delta } = customized(&c, None) else {
        panic!("customized")
    };
    let child = UserLook::child(parent, delta, &[], "2026-12-17");
    let text = child.to_text().unwrap();
    assert!(text.contains("[settings.bar]"), "{text}");
    assert_eq!(parse(&text).unwrap(), child);
    let dir = tmp("bar-change");
    save_in(&dir, &child).unwrap();
    assert_eq!(list_in(&dir), vec![child.clone()]);
    let _ = std::fs::remove_dir_all(&dir);
    // A bar key no version has, or a value it can't hold, is refused.
    for bad in ["no_such_setting = 3", "height = \"tall\""] {
        let broken = text.replace("[settings.bar]\n", &format!("[settings.bar]\n{bad}\n"));
        assert!(parse(&broken).is_err(), "{bad}");
    }
}

/// A Look saved while the presets were slower, holding a preset's earlier
/// spring over its parent's, applies that preset's current spring.
#[test]
fn a_look_saved_on_an_earlier_preset_spring_gets_its_new_pace() {
    use crate::motion::Preset;
    let old = |motion: &str| format!("format = 1\nid = \"x\"\nname = \"X\"\nparent = \"cupertino\"\n[settings.motion]\n{motion}\n");
    let spring = |look: &UserLook| {
        let m = looks::find("cupertino").unwrap().apply_layered(&ShellConfig::default(), LookOptions::default(), Some(&look.delta()), &look.id).motion;
        (m.stiffness, m.damping, m.mass, m.speed)
    };
    // Cupertino (Smooth) with Bouncy's earlier spring: mass and speed were
    // Smooth's too, so they weren't written.
    let look = parse(&old("stiffness = 280.0\ndamping = 16.0")).unwrap();
    let applied = looks::find("cupertino").unwrap().apply_layered(&ShellConfig::default(), LookOptions::default(), Some(&look.delta()), &look.id);
    assert_eq!(applied.motion.preset(), Some(Preset::Bouncy));
    assert_eq!(applied.motion.choreography, Preset::Bouncy.values().choreography);
    // Read again, it's the same Look: nothing reads as customized.
    assert_eq!(parse(&look.to_text().unwrap()).unwrap(), look);
    let mut cfg = applied;
    cfg.looks.print.clear();
    assert!(matches!(customized(&cfg, Some(&look)), Customized::Restamp(_)), "only restamped, never changed");
    // Your own spring plays as you saved it: what you left out stays on
    // Smooth's earlier values (180, 28, 1, 1), not its quicker ones.
    let mine = parse(&old("stiffness = 300.0\ndamping = 16.0")).unwrap();
    assert_eq!(spring(&mine), (300.0, 16.0, 1.0, 1.0));
    let soft = parse(&old("damping = 20.0")).unwrap();
    assert_eq!(spring(&soft), (180.0, 20.0, 1.0, 1.0), "the same soft landing, no new bounce");
    assert_eq!(parse(&soft.to_text().unwrap()).unwrap(), soft, "pinned once");
    // A parent preset's own earlier spring follows the parent.
    let parent_old = parse(&old("stiffness = 180.0\ndamping = 28.0")).unwrap();
    assert!(!parent_old.settings.contains_key("motion"), "nothing over the parent any more");
}

/// A Look saved now keeps its whole spring, even one that matches a
/// preset's earlier values: it is never mistaken for an older Look.
#[test]
fn a_look_saved_now_keeps_the_spring_you_gave_it() {
    let parent = looks::find("cupertino").unwrap();
    let mut cfg = parent.apply(&ShellConfig::default(), LookOptions::default());
    cfg.motion.stiffness = 180.0;
    let delta = delta_over(parent, &cfg);
    let motion = delta.settings["motion"].as_table().unwrap();
    assert_eq!(motion.len(), 4, "the whole spring: {motion:?}");
    let look = UserLook::child(parent, delta, &[], "2026-12-18");
    let back = parse(&look.to_text().unwrap()).unwrap();
    assert_eq!(back, look);
    let m = parent.apply_layered(&ShellConfig::default(), LookOptions::default(), Some(&back.delta()), &back.id).motion;
    assert_eq!((m.stiffness, m.damping, m.mass, m.speed), (180.0, cfg.motion.damping, 1.0, 1.0));
    // Nothing changed over the parent: no spring at all, so it follows.
    let plain = delta_over(parent, &parent.apply(&ShellConfig::default(), LookOptions::default()));
    assert!(!plain.settings.contains_key("motion"));
}

/// A Look from before places were turned keeps the side it was arranged on,
/// however often and in whichever language it is read again.
#[test]
fn a_look_that_only_changes_its_color_reads_back() {
    use mandara_theme::{Color, ThemeSource};
    let seeded = looks::LOOKS.iter().find(|l| matches!(l.apply(&ShellConfig::default(), LookOptions::default()).theme.source, ThemeSource::Seed { .. })).unwrap();
    let mut cfg = seeded.apply(&ShellConfig::default(), LookOptions::default());
    let ThemeSource::Seed { color, .. } = &mut cfg.theme.source else { unreachable!() };
    *color = Color::from_rgba8(12, 160, 90, 255);
    let wanted = cfg.theme.source.clone();
    let text = UserLook::child(seeded, delta_over(seeded, &cfg), &[], "2026-12-28").to_text().unwrap();
    let back = parse(&text).unwrap();
    assert_eq!(back.apply(&ShellConfig::default(), LookOptions::default()).unwrap().theme.source, wanted);
    // A file that kept the colour alone, as earlier versions wrote it.
    let short: String = text.lines().filter(|l| !l.starts_with("kind = \"seed\"") && !l.starts_with("variant = ")).map(|l| format!("{l}\n")).collect();
    assert_ne!(short, text);
    assert_eq!(parse(&short).unwrap().apply(&ShellConfig::default(), LookOptions::default()).unwrap().theme.source, wanted);
}

#[test]
fn an_older_look_is_read_the_same_after_a_change_of_language() {
    use mandara_i18n::{Lang, with_language};
    let dir = tempfile::tempdir().unwrap();
    let parent = looks::find("corniche-dusk").unwrap();
    let mut cfg = parent.apply(&ShellConfig::default(), LookOptions::default());
    cfg.desktop.widgets.items[0].place.y += 0.1;
    let mut old = UserLook::child(parent, delta_over(parent, &cfg), &[], "2026-12-01");
    old.format = 2;
    let path = save_in(dir.path(), &old).unwrap();
    let kept = std::fs::read(&path).unwrap();
    let read = |lang| with_language(Some(lang), || find_in(dir.path(), &old.id).unwrap());
    let first = read(Lang::Ar);
    assert_ne!(first.widgets, old.widgets, "arranged from right to left");
    assert_eq!(read(Lang::En), first);
    assert_eq!(with_language(Some(Lang::En), || list_in(dir.path())), vec![first]);
    assert_eq!(std::fs::read(&path).unwrap(), kept, "an older version still reads the file");
}

/// A Look file this version can't read is still somebody's Look.
#[test]
fn a_new_look_never_replaces_one_that_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let text = builtin_file(&looks::LOOKS[0], "2026-12-01").to_text().unwrap();
    let first = import_in(dir.path(), &text).unwrap();
    let path = dir.path().join(format!("{}.toml", first.id));
    std::fs::write(&path, "format = 99\n").unwrap();
    assert!(list_in(dir.path()).is_empty());
    let second = import_in(dir.path(), &text).unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "format = 99\n");
}

#[test]
fn two_looks_saved_at_once_get_a_file_each() {
    let dir = tempfile::tempdir().unwrap();
    let look = builtin_file(&looks::LOOKS[0], "2026-12-01");
    let saved: Vec<String> = std::thread::scope(|scope| {
        let saves: Vec<_> = (0..8)
            .map(|_| {
                let (mut look, dir) = (look.clone(), dir.path());
                scope.spawn(move || save_new_in(dir, &mut look).map(|_| look.id).unwrap())
            })
            .collect();
        saves.into_iter().map(|save| save.join().unwrap()).collect()
    });
    let ids: std::collections::BTreeSet<&String> = saved.iter().collect();
    assert_eq!((ids.len(), list_in(dir.path()).len()), (8, 8), "{saved:?}");
}

/// A name is cut to its longest before anyone asks whether it is taken.
#[test]
fn a_name_too_long_is_still_one_of_its_own() {
    let taken = vec!["x".repeat(MAX_NAME_CHARS)];
    let name = free_name(&"x".repeat(MAX_NAME_CHARS + 1), &taken);
    assert_eq!(name, format!("{} 2", "x".repeat(MAX_NAME_CHARS - 2)));
    assert_eq!(free_name(" Quiet\u{7} pier ", &taken), "Quiet pier");
}

#[test]
fn a_look_brought_in_never_replaces_one_saved_at_the_same_time() {
    let dir = tempfile::tempdir().unwrap();
    let look = builtin_file(&looks::LOOKS[0], "2026-12-01");
    let text = look.to_text().unwrap();
    let source = import_in(dir.path(), &text).unwrap().id;
    std::thread::scope(|scope| {
        for n in 0..9 {
            let (mut look, dir, text, source) = (look.clone(), dir.path(), &text, &source);
            scope.spawn(move || match n % 3 {
                0 => drop(save_new_in(dir, &mut look).unwrap()),
                1 => drop(import_in(dir, text).unwrap()),
                _ => drop(duplicate_in(dir, source).unwrap()),
            });
        }
    });
    assert_eq!(list_in(dir.path()).len(), 10);
}

/// A Look made of your whole setup holds the motion its parent leaves alone;
/// another copy saved while it is on holds it too, as it is now.
#[test]
fn a_copy_of_a_look_holds_what_its_parent_leaves_alone() {
    let mut cfg = ShellConfig::default();
    cfg.motion.speed = 1.3;
    let first = whole_setup(corniche(), &cfg, &[], "2026-12-01");
    assert!(first.sets("motion"));
    cfg.looks.active = first.id.clone();
    cfg.motion.speed = 1.6;
    let mut copy = UserLook::child(corniche(), Delta::default(), &[], "2026-12-02");
    copy.take(delta_with_held(corniche(), &cfg, Some(&first)), &cfg);
    let speed = crate::profiles::get_path(&copy.delta().settings, "motion.speed").and_then(Value::as_float);
    assert!(speed.is_some_and(|v| (v - 1.6).abs() < 1e-4), "{speed:?}");
}

/// A made Look being tried on keeps its motion when it is saved, also when
/// you had that motion already.
#[test]
fn a_look_tried_on_is_saved_with_its_motion() {
    let mut cfg = ShellConfig::default();
    cfg.looks.active = corniche().id.into();
    assert!(!delta_with_held(corniche(), &cfg, None).settings.contains_key("motion"), "nothing changed");
    cfg.looks.active = crate::look_maker::TRIAL_ID.into();
    cfg.looks.trial = Some(Default::default());
    assert!(delta_with_held(corniche(), &cfg, None).settings.contains_key("motion"));
}

/// A corner that runs a command stays on your desktop: the file, which may
/// be shared, leaves it out and can be read again.
#[test]
fn a_saved_look_leaves_command_corners_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = ShellConfig::default();
    cfg.hot_corners.top_left.action = toml::Value::from("command").try_into().unwrap();
    let mut look = whole_setup(corniche(), &cfg, &[], "2026-12-01");
    save_new_in(dir.path(), &mut look).unwrap();
    assert_eq!(list_in(dir.path()).len(), 1);
}

/// The newer designs are saved with a Look and come back with it; only a Look
/// that has one needs a version that knows them.
#[test]
fn newer_designs_are_saved_and_only_they_need_a_newer_version() {
    use crate::components::{BadgeShape, ComponentPreset, ListDesign};
    use crate::desktop::DesignLanguage;
    let plain = corniche().apply(&ShellConfig::default(), LookOptions::default());
    let saved = |edit: fn(&mut ShellConfig)| {
        let mut c = plain.clone();
        edit(&mut c);
        let Customized::Changed { parent, delta } = customized(&c, None) else { panic!("nothing changed") };
        let text = UserLook::child(parent, delta, &[], "").to_text().unwrap();
        let look = parse(&text).unwrap_or_else(|e| panic!("{e:#}\n{text}"));
        // On a setup with choices of its own, and off it again.
        let mut mine = ShellConfig::default();
        (mine.typography.display_scale, mine.style.badge_shape) = (1.4, BadgeShape::Flower);
        let on = look.apply(&mine, LookOptions::default()).unwrap();
        let off = corniche().apply(&on, LookOptions::default());
        assert_eq!(off.typography.display_scale, 1.4, "yours is back");
        (look.format, text, c, on)
    };
    let (format, _, _, on) = saved(|c| c.style.radius_scale = 1.3);
    assert_eq!((format, on.style.badge_shape), (1, BadgeShape::Classic));
    let (format, _, c, on) = saved(|c| ComponentPreset::Tonal.apply(&mut c.style));
    assert_eq!((format, on.style), (DESIGNS_FORMAT, c.style));
    let (format, _, _, on) = saved(|c| c.style.list_design = ListDesign::Separated);
    assert_eq!((format, on.style.list_design), (DESIGNS_FORMAT, ListDesign::Separated));
    let (format, _, _, on) = saved(|c| (c.typography.display_weight, c.typography.display_scale) = (700, 1.2));
    assert_eq!((format, on.typography.display_weight, on.typography.display_scale), (DESIGNS_FORMAT, 700, 1.2));
    let (format, _, _, _) = saved(|c| c.theme.source = mandara_theme::ThemeSource::Seed { color: mandara_theme::Color::oklch(0.6, 0.1, 30.0), variant: mandara_theme::SchemeVariant::Rainbow });
    assert_eq!(format, DESIGNS_FORMAT);
    // A design language: another Look gives yours back.
    let (format, _, _, on) = saved(|c| c.style.language = DesignLanguage::LiquidGlass);
    assert_eq!((format, on.style.glass_shown().any()), (MADE_OF_FORMAT, true));
    assert_eq!(corniche().apply(&on, LookOptions::default()).style.language, DesignLanguage::Mandara);
    // One that says nothing of it leaves yours on, and isn't changed by it.
    let mut mine = ShellConfig::default();
    mine.style.language = DesignLanguage::LiquidGlass;
    let on = corniche().apply(&mine, LookOptions::default());
    assert_eq!(on.style.language, DesignLanguage::LiquidGlass);
}

/// Large text put back to normal on a Look that had made it larger is part of
/// that Look, not a gap that takes whatever size you have elsewhere.
#[test]
fn large_text_put_back_to_normal_stays_in_the_look() {
    let changed = |c: &ShellConfig, active: Option<&UserLook>| {
        let Customized::Changed { parent, delta } = customized(c, active) else { panic!("nothing changed") };
        (parent, delta)
    };
    let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
    (c.typography.display_weight, c.typography.display_scale) = (700, 1.2);
    let (parent, delta) = changed(&c, None);
    let mut look = UserLook::child(parent, delta, &[], "");
    let mut on = look.apply(&ShellConfig::default(), LookOptions::default()).unwrap();
    let plain = crate::TypographyConfig::default();
    (on.typography.display_weight, on.typography.display_scale) = (plain.display_weight, plain.display_scale);
    look.take(changed(&on, Some(&look)).1, &on);
    let look = parse(&look.to_text().unwrap()).unwrap();
    let mut other = ShellConfig::default();
    (other.typography.display_weight, other.typography.display_scale) = (600, 1.4);
    let applied = look.apply(&other, LookOptions::default()).unwrap();
    assert_eq!((applied.typography.display_weight, applied.typography.display_scale), (plain.display_weight, plain.display_scale));
    // Saved again it goes on saying so, and settles.
    assert!(!matches!(customized(&applied, Some(&look)), Customized::Changed { .. }));
}

/// High contrast is saved as the switch every version reads, and such a file
/// from before the levels means high contrast.
#[test]
fn contrast_survives_in_both_directions() {
    use mandara_theme::Contrast;
    let look = |contrast| {
        let mut c = corniche().apply(&ShellConfig::default(), LookOptions::default());
        c.theme.adjustments.contrast = contrast;
        let Customized::Changed { parent, delta } = customized(&c, None) else { panic!() };
        UserLook::child(parent, delta, &[], "")
    };
    let level = |text: &str| parse(text).unwrap().apply(&ShellConfig::default(), LookOptions::default()).unwrap().theme.adjustments.contrast;
    let high = look(Contrast::High);
    let text = high.to_text().unwrap();
    assert!(high.format == 1 && text.contains("high_contrast = true") && !text.contains("\ncontrast"), "{text}");
    assert_eq!(level(&text), Contrast::High);
    let medium = look(Contrast::Medium);
    assert_eq!((medium.format, level(&medium.to_text().unwrap())), (DESIGNS_FORMAT, Contrast::Medium));
    assert_eq!(level(&file("[settings.theme.adjustments]\nhigh_contrast = true\n")), Contrast::High);
    assert_eq!(level(&file("")), Contrast::Standard);
}

/// A whole desktop from before a surface's newer design says nothing of it:
/// it has the one it was made with, whatever yours is.
#[test]
fn an_older_whole_desktop_keeps_the_designs_it_was_made_with() {
    let mut mine = ShellConfig::default();
    mine.osd.design = crate::alerts::OsdDesign::Filled;
    mine.notifications.design = crate::alerts::NotificationDesign::Strip;
    let look = parse(&file("whole_desktop = true\n").replace("format = 1", "format = 4")).unwrap();
    let on = look.apply(&mine, LookOptions::default()).unwrap();
    assert_eq!((on.osd.design, on.notifications.design), Default::default());
    let off = corniche().apply(&on, LookOptions::default());
    assert_eq!((off.osd.design, off.notifications.design), (mine.osd.design, mine.notifications.design));
}
