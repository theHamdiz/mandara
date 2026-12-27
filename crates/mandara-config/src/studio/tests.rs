use super::*;

#[test]
fn existing_configs_follow_the_shell_until_a_studio_look_is_selected() {
    let config: ShellConfig = toml::from_str("").unwrap();
    assert!(config.studio.is_none());
    assert!(std::ptr::eq(config.studio_typography(), &config.typography));
    assert!(!toml::to_string(&config).unwrap().contains("[studio"));
    let snapshot: ShellConfig = toml::from_str("[studio]\n").unwrap();
    assert_eq!(snapshot.studio.unwrap().frame.title_height, 44.0);
    let partial: ShellConfig = toml::from_str("[studio.frame]\nradius=12\n").unwrap();
    let frame = partial.studio.unwrap().frame;
    assert_eq!(frame.radius, 12.0);
    assert_eq!(frame.title_height, 46.0);
    assert_eq!(frame.sidebar_width, 252.0);
}

#[test]
fn command_names_match_persisted_ids_and_reject_unknown_looks() {
    for look in StudioLook::ALL {
        assert_eq!(StudioLook::parse(look.slug()), Some(look));
        assert_eq!(StudioLook::parse(&look.slug().to_uppercase()), Some(look));
        assert_eq!(serde_json::to_value(look).unwrap(), look.slug());
    }
    assert!(StudioLook::parse("uninstalled-look").is_none());
}

#[test]
fn every_studio_look_survives_shell_look_changes_and_serialization() {
    for preset in StudioLook::ALL {
        let mut config = ShellConfig {
            studio: Some(Box::new(preset.appearance())),
            ..Default::default()
        };
        let selected = config.studio.clone();
        for look in crate::looks::LOOKS {
            config = look.apply(&config, crate::looks::LookOptions::default());
            assert_eq!(config.studio, selected, "{} changed Studio", look.id);
        }
        let restored: ShellConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored.studio, selected);
        assert_eq!(
            restored.studio_typography().ui_font,
            preset.definition().ui_font
        );
    }
}

#[test]
fn preset_measurements_fit_the_frame_bounds() {
    for preset in StudioLook::ALL {
        let appearance = preset.appearance();
        assert_eq!(appearance.frame, appearance.frame.bounded());
        assert_eq!(appearance.look, preset);
        assert_eq!(appearance.theme.mode.is_dark(), preset.definition().dark);
        assert!(
            appearance
                .theme
                .source()
                .resolve(appearance.theme.mode.is_dark())
                .is_ok()
        );
    }
}

#[test]
fn bold_studio_looks_keep_the_reading_surface_clear() {
    let comic = StudioLook::Comic.appearance();
    assert_eq!(
        comic.style.ink.texture,
        crate::desktop::SurfaceTexture::None
    );
    assert!(comic.style.ink.outline <= comic.frame.border);
    assert!(comic.style.ink.shadow < comic.frame.nav_radius);
    for look in [StudioLook::Arcade, StudioLook::Telemetry] {
        let frame = look.appearance().frame;
        assert!(frame.border < comic.frame.border);
        assert!(frame.title_height < comic.frame.title_height);
    }
}

#[test]
fn invalid_frame_measurements_cannot_break_layout() {
    let frame = StudioFrame {
        inset: f32::NAN,
        radius: f32::INFINITY,
        sidebar_width: -1.0,
        title_height: f32::MAX,
        ..Default::default()
    }
    .bounded();
    assert_eq!(frame.inset, StudioFrame::default().inset);
    assert_eq!(frame.radius, StudioFrame::default().radius);
    assert_eq!(frame.sidebar_width, ranges::SIDEBAR_WIDTH.min);
    assert_eq!(frame.title_height, ranges::TITLE_HEIGHT.max);
}

#[test]
fn studio_appearance_is_absent_without_a_heap_allocation_by_default() {
    assert_eq!(
        std::mem::size_of::<Option<Box<StudioAppearance>>>(),
        std::mem::size_of::<usize>()
    );
    assert!(ShellConfig::default().studio.is_none());
}

#[test]
fn a_frame_saved_before_the_sidebar_had_its_own_opacity_keeps_its_look() {
    let saved = |look: StudioLook, opacity: f32| {
        let mut value = serde_json::to_value(look.appearance()).unwrap();
        let frame = value["frame"].as_object_mut().unwrap();
        frame.insert("opacity".into(), opacity.into());
        for key in ["sidebar_opacity", "blur", "sidebar_blur"] {
            assert!(frame.remove(key).is_some(), "{key} is saved");
        }
        serde_json::from_value::<StudioAppearance>(value).unwrap().frame
    };
    let glass = saved(StudioLook::CupertinoGlass, 0.5);
    assert!((glass.sidebar_opacity - 0.85).abs() < 1e-6, "{}", glass.sidebar_opacity);
    assert!(!glass.blur && !glass.sidebar_blur);
    assert_eq!(saved(StudioLook::Paper, 0.5).sidebar_opacity, 1.0);
    // Its own value, once saved, is kept: through TOML as well.
    let mut appearance = StudioLook::CupertinoGlass.appearance();
    appearance.frame.sidebar_opacity = 0.6;
    appearance.frame.sidebar_blur = true;
    let text = toml::to_string(&appearance).unwrap();
    assert_eq!(toml::from_str::<StudioAppearance>(&text).unwrap(), appearance);
}
