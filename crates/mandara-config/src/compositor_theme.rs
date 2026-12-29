//! Imported compositor colors live beside the managed drop-in.

mod inline_displays;

use crate::compositor::{self, Target};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    AppColors,
    Displays,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::AppColors => "app colors",
            Self::Displays => "saved displays",
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::AppColors => "app-theme",
            Self::Displays => "outputs",
        }
    }
}

pub fn supported(target: Target) -> bool {
    matches!(
        target,
        Target::Mango | Target::Niri | Target::Hyprland | Target::Umbriel | Target::Sway | Target::Scroll
    )
}

pub fn file(target: Target, kind: Kind) -> PathBuf {
    let generated = target.generated_file();
    generated.with_file_name(format!(
        "{}-{}",
        kind.prefix(),
        generated.file_name().unwrap_or_default().to_string_lossy()
    ))
}

pub fn include(target: Target, kind: Kind,path: &Path) -> String {
    let path = path.to_string_lossy();
    match target {
        Target::Mango => format!("source_optional={path}"),
        Target::Niri => compositor::niri_include_line(&path, compositor::installed_version(target)),
        Target::Hyprland if Target::hyprland_lua() => lua_include(kind,&path),
        Target::Hyprland => format!("source = {path}"),
        Target::Umbriel => format!(
            "[include.optional]\nfiles = [{}]",
            compositor::toml_str(&path)
        ),
        Target::Sway | Target::Scroll => compositor::sway_include_line(&path),
        _ => String::new(),
    }
}

fn lua_include(kind: Kind,path: &str) -> String {
    let path = serde_json::to_string(path).unwrap_or_default();
    match kind {
        Kind::AppColors => format!("local app_theme = dofile({path}); app_theme.apply_theme()"),
        Kind::Displays => format!("dofile({path})"),
    }
}

fn umbriel_remove_include(body: &str,path: &str) -> anyhow::Result<String> {
    use toml_edit::Item;
    let mut document:toml_edit::DocumentMut = body.parse()?;
    let Some(include) = document.get_mut("include").and_then(Item::as_table_like_mut) else { return Ok(body.into()) };
    let Some(optional) = include.get_mut("optional").and_then(Item::as_table_like_mut) else { return Ok(body.into()) };
    let Some(files) = optional.get_mut("files").and_then(Item::as_array_mut) else { return Ok(body.into()) };
    let before = files.len();
    files.retain(|value|value.as_str() != Some(path));
    if before == files.len() { return Ok(body.into()); }
    if files.is_empty() { optional.remove("files"); }
    if optional.is_empty() { include.remove("optional"); }
    if include.is_empty() { document.remove("include"); }
    Ok(document.to_string())
}

/// Regeneration keeps this include while its color file exists. Disabling
/// removes just this block; the rest of the generated settings stay intact.
pub fn compose(target: Target, kind: Kind, body: &str, path: &Path, enabled: bool) -> anyhow::Result<String> {
    compose_with_previous(target, kind, body, path, enabled, None)
}

fn has_exact_managed_block(body: &str, prefix: &str, start: &str, include: &str, end: &str) -> bool {
    if !body.ends_with('\n') {
        return false;
    }
    let managed_start = format!("{prefix} Mandara Shell ");
    let managed_end_prefix = format!("{prefix} End Mandara Shell ");
    enum State {
        Before,
        ExpectInclude,
        ExpectEnd,
        After,
        OtherBlock(String),
    }
    let mut state = State::Before;
    for line in body.lines() {
        state = match state {
            State::Before => {
                if line == start {
                    State::ExpectInclude
                } else {
                    State::Before
                }
            }
            State::ExpectInclude => {
                if line == include {
                    State::ExpectEnd
                } else {
                    return false;
                }
            }
            State::ExpectEnd => {
                if line == end {
                    State::After
                } else {
                    return false;
                }
            }
            State::After => {
                if line == start {
                    return false;
                }
                if line.trim().is_empty() {
                    State::After
                } else if let Some(label) = line.strip_prefix(&managed_start).filter(|label| !label.is_empty()) {
                    State::OtherBlock(format!("{managed_end_prefix}{label}"))
                } else {
                    return false;
                }
            }
            State::OtherBlock(other_end) => {
                if line == start {
                    return false;
                } else if line == other_end {
                    State::After
                } else {
                    State::OtherBlock(other_end)
                }
            }
        };
    }
    matches!(state, State::After)
}

/// The prior fragment identifies legacy rules after the new file is published.
pub fn compose_with_previous(target: Target, kind: Kind, body: &str, path: &Path, enabled: bool, previous_displays: Option<&str>) -> anyhow::Result<String> {
    let inline;
    let body = if enabled && kind == Kind::Displays {
        inline = inline_displays::remove(target, body, path, previous_displays)?;
        inline.as_str()
    } else { body };
    if target == Target::Umbriel {
        let path = path.to_string_lossy();
        return if enabled { Ok(compositor::umbriel_add_include(body,&path)?.unwrap_or_else(||body.into())) } else { umbriel_remove_include(body,&path) };
    }
    let prefix = if target == Target::Niri {
        "//"
    } else if target == Target::Hyprland && Target::hyprland_lua() {
        "--"
    } else {
        "#"
    };
    let start = format!("{prefix} Mandara Shell {}", kind.label());
    let end = format!("{prefix} End Mandara Shell {}", kind.label());
    let include_line = if enabled && supported(target) {
        let line = include(target, kind, path);
        if has_exact_managed_block(body, prefix, &start, &line, &end) {
            return Ok(body.to_string());
        }
        Some(line)
    } else {
        None
    };
    let mut inside = false;
    let mut result = String::with_capacity(body.len());
    for line in body.lines() {
        if line == start {
            inside = true;
            continue;
        }
        if inside {
            if line == end {
                inside = false;
            }
            continue;
        }
        result.push_str(line);
        result.push('\n');
    }
    if let Some(include_line) = include_line {
        result.push_str(&start);
        result.push('\n');
        result.push_str(&include_line);
        result.push('\n');
        result.push_str(&end);
        result.push('\n');
    }
    Ok(result)
}

pub fn lock() -> std::io::Result<std::fs::File> {
    let path = crate::paths::config_dir().join("generated/compositor.lock");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    lock.lock()?;
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_lua_runs_directly_while_imported_color_modules_call_their_entrypoint() {
        assert_eq!(lua_include(Kind::Displays,"/tmp/displays.lua"),"dofile(\"/tmp/displays.lua\")");
        assert!(lua_include(Kind::AppColors,"/tmp/colors.lua").ends_with("app_theme.apply_theme()"));
    }
    #[test]
    fn umbriel_combines_color_and_display_includes_without_duplicate_toml_tables() {
        let original = "# own setting\n[general]\nborder_width = 3\n[include.optional]\nfiles = ['user.toml']\n";
        let colors = compose(Target::Umbriel,Kind::AppColors,original,Path::new("/colors.toml"),true).unwrap();
        let both = compose(Target::Umbriel,Kind::Displays,&colors,Path::new("/outputs.toml"),true).unwrap();
        let parsed:toml::Value = toml::from_str(&both).unwrap();
        assert_eq!(parsed["include"]["optional"]["files"].as_array().unwrap().len(),3);
        assert_eq!(both.matches("[include.optional]").count(),1);
        let retired = compose(Target::Umbriel,Kind::AppColors,&both,Path::new("/colors.toml"),false).unwrap();
        assert_eq!(compositor::umbriel_includes(&retired),["user.toml","/outputs.toml"]);
        assert!(retired.contains("# own setting"));
        assert_eq!(toml::from_str::<toml::Value>(&retired).unwrap()["general"]["border_width"].as_integer(),Some(3));
    }

    #[test]
    fn regenerated_settings_keep_one_theme_include_and_disabling_preserves_other_settings() {
        for target in [
            Target::Mango,
            Target::Niri,
            Target::Hyprland,
            Target::Umbriel,
            Target::Sway,
            Target::Scroll,
        ] {
            let path = Path::new("/tmp/colors");
            let first = compose(
                target,
                Kind::AppColors,
                "# user's generated settings\n",
                path,
                true,
            ).unwrap();
            let again = compose(target, Kind::AppColors, &first, path, true).unwrap();
            assert_eq!(first, again);
            assert_eq!(
                compose(target, Kind::AppColors, &again, path, false).unwrap(),
                "# user's generated settings\n"
            );
        }
    }

    #[test]
    fn existing_managed_blocks_stay_stable_regardless_of_order() {
        let root = tempfile::tempdir().unwrap();
        let colors_path = root.path().join("colors.conf");
        let displays_path = root.path().join("outputs.conf");
        std::fs::write(&colors_path, "").unwrap();
        std::fs::write(&displays_path, "").unwrap();
        for target in [
            Target::Mango,
            Target::Niri,
            Target::Hyprland,
            Target::Umbriel,
            Target::Sway,
            Target::Scroll,
        ] {
            let with_colors = compose(target, Kind::AppColors, "", &colors_path, true).unwrap();
            let colors_then_displays =
                compose(target, Kind::Displays, &with_colors, &displays_path, true).unwrap();
            assert_eq!(
                compose(target, Kind::AppColors, &colors_then_displays, &colors_path, true).unwrap(),
                colors_then_displays,
                "{target:?}"
            );
            assert_eq!(
                compose(target, Kind::Displays, &colors_then_displays, &displays_path, true).unwrap(),
                colors_then_displays,
                "{target:?}"
            );
        }
        let trailing_user_line = format!(
            "{}set $mod Mod4\n",
            compose(Target::Scroll, Kind::AppColors, "", &colors_path, true).unwrap()
        );
        let normalized =
            compose(Target::Scroll, Kind::AppColors, &trailing_user_line, &colors_path, true).unwrap();
        assert_ne!(normalized, trailing_user_line);
        assert!(normalized.starts_with("set $mod Mod4\n"));
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use crate::doctor::{self,CheckEnv,CheckerStatus};
    use crate::outputs::{OutputConfig,Transform};
    use std::collections::BTreeMap;

    #[test]
    #[ignore = "set MANDARA_COMPOSITOR_TEMPLATE_FIXTURES to downloaded assets and install the native checker"]
    fn imported_colors_and_saved_displays_pass_the_native_checker_together() {
        let root = PathBuf::from(std::env::var_os("MANDARA_COMPOSITOR_TEMPLATE_FIXTURES").expect("template asset directory"));
        let requested = std::env::var("MANDARA_CHECK_COMPOSITOR").expect("one compositor name");
        let target = Target::parse(&requested).filter(|target|supported(*target)).expect("supported compositor");
        let input = match target {
            Target::Mango => "mango/mango.conf",
            Target::Niri => "niri/niri.kdl",
            Target::Hyprland if Target::hyprland_lua() => "hyprland/hyprland.lua",
            Target::Hyprland => "hyprland/hyprland.conf",
            Target::Umbriel => "umbriel/umbriel.toml",
            Target::Sway => "sway/sway",
            Target::Scroll => "scroll/scroll",
            _ => unreachable!(),
        };
        let source = std::fs::read_to_string(root.join(input)).unwrap();
        let outputs = [OutputConfig { name:"HEADLESS-1".into(),width:Some(2560),height:Some(1440),refresh_mhz:Some(60000),scale:Some(1.25),transform:Some(Transform::Rotate90),x:Some(-120),y:Some(80),..Default::default() }];
        for dark in [true,false] {
            let render = mandara_theme::templates::custom::Renderer::new(&mandara_theme::engine::default_palette(dark),&mandara_theme::engine::default_palette(!dark),&BTreeMap::new()).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let generated = target.generated_file();
            let extension = if target == Target::Hyprland && Target::hyprland_lua() { "lua" } else { generated.extension().unwrap().to_str().unwrap() };
            let colors = dir.path().join(format!("colors.{extension}"));
            let displays = dir.path().join(format!("displays.{extension}"));
            let main = dir.path().join(format!("main.{extension}"));
            std::fs::write(&colors,render.render(&source).unwrap()).unwrap();
            std::fs::write(&displays,crate::outputs::emit_outputs(target,&outputs,target == Target::Hyprland && Target::hyprland_lua())).unwrap();
            let inline = crate::outputs::emit_outputs(target,&outputs,target == Target::Hyprland && Target::hyprland_lua());
            let mut legacy = inline.lines().filter(|line|!line.contains("End Displays")).map(|line|format!("{line}\n")).collect::<String>();
            if target == Target::Niri { legacy.push_str("output \"UNPLUGGED\" { scale 2; }\n"); }
            let previous = crate::outputs::emit_outputs(target, &[OutputConfig { name: "DP-1".into(), enabled: false, ..Default::default() }], target == Target::Hyprland && Target::hyprland_lua());
            let moved = previous.lines().filter(|line| !line.contains("End Displays")).fold(String::new(), |mut body, line| { body.push_str(line); body.push('\n'); body });
            for original in [String::new(),inline,legacy,moved] {
                let body = compose(target,Kind::AppColors,&original,&colors,true).unwrap();
                let body = compose_with_previous(target,Kind::Displays,&body,&displays,true,Some(&previous)).unwrap();
                std::fs::write(&main,body).unwrap();
                let report = doctor::check_with(target,&main,&CheckEnv { home:Some(dir.path().into()),..Default::default() });
                assert_eq!(report.status,CheckerStatus::Ran,"{}",report.raw);
                assert_eq!(report.problems(),0,"{target:?}, dark={dark}: {}",report.raw);
            }
        }
    }
}
