//! Theme-key ownership for compositors that do not read generated includes.

use super::check::Native;
use crate::app_themes::{paths::Locations,preferences::{self,Format,Sections}};
use anyhow::{Result,ensure};
use mandara_config::compositor::Target;
use mandara_theme::templates::Ledger;
use serde::{Deserialize,Serialize};
use std::path::PathBuf;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="lowercase")]
pub enum Extra { Jay,Driftwm,Labwc,Scroll }

impl Extra {
    pub fn parse(id: &str) -> Option<Self> { match id { "jay"=>Some(Self::Jay),"driftwm"=>Some(Self::Driftwm),"labwc"=>Some(Self::Labwc),"scroll"=>Some(Self::Scroll),_=>None } }
    pub fn id(self) -> &'static str { match self { Self::Jay=>"jay",Self::Driftwm=>"driftwm",Self::Labwc=>"labwc",Self::Scroll=>"scroll" } }
    fn target(self) -> Target { match self { Self::Jay=>Target::Jay,Self::Driftwm=>Target::Drift,Self::Labwc=>Target::Labwc,Self::Scroll=>Target::Scroll } }
    pub(super) fn format(self) -> Format { if self == Self::Labwc { Format::Xresources } else { Format::Toml } }
    pub(super) fn primary(self,locations: &Locations) -> PathBuf {
        locations.config.join(self.id()).join(if self == Self::Labwc { "themerc-override" } else { "config.toml" })
    }
    pub fn generated(self,locations: &Locations) -> PathBuf {
        locations.config.join("mandara/generated").join(format!("app-theme-{}.{}",self.id(),if matches!(self,Self::Jay|Self::Driftwm) { "toml" } else { "conf" }))
    }
}

// Only these public native color keys are supplied by the imported integrations.
const JAY_COLORS: &[&str] = &["border-color","focused-border-color","focused-title-bg-color","focused-title-text-color","unfocused-title-bg-color","unfocused-title-text-color","focused-inactive-title-bg-color","focused-inactive-title-text-color","attention-requested-bg-color","separator-color","highlight-color"];
const DRIFT_COLORS: &[&str] = &["bg_color","fg_color","border_color","border_color_focused"];
const LABWC_COLORS: &[&str] = &["window.active.border.color","window.inactive.border.color","window.active.indicator.toggled-keybind.color","window.active.title.bg.color","window.inactive.title.bg.color","window.active.label.text.color","window.inactive.label.text.color","window.button.hover.bg.color","window.active.button.unpressed.image.color","window.inactive.button.unpressed.image.color","menu.border.color","menu.items.bg.color","menu.items.text.color","menu.items.active.bg.color","menu.items.active.text.color","menu.separator.color","menu.title.bg.color","menu.title.text.color","osd.bg.color","osd.border.color","osd.label.text.color","osd.window-switcher.preview.border.color"];

fn color(value: &str) -> Result<()> {
    ensure!(mandara_theme::Color::from_hex(value).is_ok(),"invalid compositor theme color: {value}");
    Ok(())
}

pub(super) fn keys(extra: Extra,body: &str) -> Result<Sections> {
    let mut keys = Sections::new();
    if extra == Extra::Labwc {
        let group = keys.entry(String::new()).or_default();
        for line in body.lines().map(str::trim).filter(|line|!line.is_empty() && !line.starts_with('#')) {
            let (key,value) = line.split_once(':').ok_or_else(||anyhow::anyhow!("invalid compositor theme line"))?;
            let (key,value) = (key.trim(),value.trim());
            if key == "window.label.text.justify" { ensure!(["left","center","right"].contains(&value),"invalid title alignment"); }
            else { ensure!(LABWC_COLORS.contains(&key),"unsupported compositor theme key: {key}");color(value)?; }
            ensure!(group.insert(key.into(),value.into()).is_none(),"duplicate compositor theme key: {key}");
        }
    } else {
        let document:toml::Table = toml::from_str(body)?;
        let (section,values,allowed) = if extra == Extra::Jay {
            ensure!(document.len() == 1,"only the compositor theme table can be changed");
            ("theme",document.get("theme").and_then(toml::Value::as_table).ok_or_else(||anyhow::anyhow!("missing compositor theme table"))?,JAY_COLORS)
        } else {
            ensure!(extra == Extra::Driftwm,"this compositor uses an include");
            // Older catalogs supplied these four decoration colors at the root.
            let values = if let Some(group) = document.get("decorations") {
                ensure!(document.len() == 1,"only compositor theme colors can be changed");
                group.as_table().ok_or_else(||anyhow::anyhow!("compositor decorations are not a table"))?
            } else { &document };
            ("decorations",values,DRIFT_COLORS)
        };
        let group = keys.entry(section.into()).or_default();
        for (key,value) in values {
            ensure!(allowed.contains(&key.as_str()),"unsupported compositor theme key: {key}");
            let value = value.as_str().ok_or_else(||anyhow::anyhow!("compositor theme color is not a string"))?;
            color(value)?;group.insert(key.clone(),value.into());
        }
    }
    ensure!(keys.values().any(|group|!group.is_empty()),"compositor theme has no colors");
    Ok(keys)
}

/// The compositor running now, if Mandara knows it.
fn running() -> Option<Target> {
    mandara_compositor::connect().map(|backend|backend.target())
}

fn reload(extra: Extra) -> Result<()> {
    if extra == Extra::Labwc && running() == Some(Target::Labwc) {
        let mut command = std::process::Command::new("labwc");command.arg("--reconfigure");
        crate::app_themes::process::native(command,&std::sync::atomic::AtomicBool::new(false),crate::app_themes::process::TIMEOUT)?;
    }
    Ok(())
}

/// Runs a change with the monitors kept as they are.
type Keep<'a> = dyn Fn(&dyn Fn() -> Result<(),String>) -> Result<(),String> + 'a;

fn keep_outputs(extra: Extra,change: &dyn Fn() -> Result<(),String>) -> Result<(),String> {
    // A file of a compositor that isn't running moves no monitors, and a test
    // never arranges those of the session it runs in.
    if cfg!(test) || running().is_some_and(|now|now != extra.target()) { return change(); }
    crate::outputs::reload_preserving(&[],true,crate::outputs::current_revision(),change)
}

pub(super) fn apply(extra: Extra,owner: &str,body: &str,locations: &Locations,ledger: &mut Ledger,previously_synced: bool) -> Result<Vec<PathBuf>> {
    apply_with(extra,owner,body,locations,ledger,previously_synced,&|change|keep_outputs(extra,change))
}

// DriftWM reads its file again as soon as it is written and arranges the
// monitors as it says, so the write itself happens with them kept, not only
// labwc's reload.
fn apply_with(extra: Extra,owner: &str,body: &str,locations: &Locations,ledger: &mut Ledger,previously_synced: bool,keep: &Keep<'_>) -> Result<Vec<PathBuf>> {
    let keys = keys(extra,body)?;
    let generated = extra.generated(locations);
    ledger.put_file(owner,&generated,body)?;
    let primary = extra.primary(locations);
    if previously_synced && preferences::holds(owner,&primary,&keys,extra.format(),locations)? {
        return Ok(vec![generated,primary]);
    }
    let validator = Native(extra);
    keep(&|| {
        preferences::set_with(owner,&primary,&keys,extra.format(),locations,&|path,original,next|mandara_config::doctor::theme::guarded_write(path,original,next,&validator)).map_err(|error|format!("{error:#}"))?;
        reload(extra).map_err(|error|format!("{error:#}"))
    }).map_err(anyhow::Error::msg)?;
    Ok(vec![generated,primary])
}

pub(super) fn undo(extra: Extra,owner: &str,locations: &Locations) -> Result<()> {
    undo_with(extra,owner,locations,&|change|keep_outputs(extra,change))
}

fn undo_with(extra: Extra,owner: &str,locations: &Locations,keep: &Keep<'_>) -> Result<()> {
    let validator = Native(extra);
    keep(&|| {
        preferences::undo_with_then(
            owner,
            locations,
            &|path,original,next|mandara_config::doctor::theme::guarded_write(path,original,next,&validator),
            |_|reload(extra),
        ).map(drop).map_err(|error|format!("{error:#}"))
    }).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_generated_file_conflict_is_reported_before_any_primary_preference_edit() {
        let root = tempfile::tempdir().unwrap();
        let locations = Locations { home: root.path().into(), config: root.path().join("config"), data: root.path().join("data"), cache: root.path().join("cache"), state: root.path().join("state") };
        let extra = Extra::Labwc; let primary = extra.primary(&locations);
        std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
        std::fs::write(&primary, "window.active.border.color: #123456\n").unwrap();
        let mut ledger = Ledger::default();
        ledger.put_file("another", &extra.generated(&locations), "existing").unwrap();
        assert!(apply(extra, "new", "window.active.border.color: #abcdef\n", &locations, &mut ledger, false).is_err());
        assert_eq!(std::fs::read_to_string(primary).unwrap(), "window.active.border.color: #123456\n");
    }

    /// DriftWM reads its file again the moment it changes, and arranges the
    /// monitors as it says.
    #[test]
    fn the_primary_file_only_changes_while_the_monitors_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let locations = Locations { home: root.path().into(), config: root.path().join("config"), data: root.path().join("data"), cache: root.path().join("cache"), state: root.path().join("state") };
        let (extra,body) = (Extra::Driftwm,"[decorations]\nbg_color = '#abcdef'\n");
        let primary = extra.primary(&locations);
        std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
        std::fs::write(&primary, "[decorations]\nbg_color = '#123456'\n").unwrap();
        let kept = std::cell::Cell::new(0);
        let keep = |_: &dyn Fn() -> Result<(),String>| { kept.set(kept.get() + 1); Ok(()) };
        let mut ledger = Ledger::default();
        apply_with(extra, "theme", body, &locations, &mut ledger, false, &keep).unwrap();
        assert_eq!(kept.get(), 1);
        assert!(std::fs::read_to_string(&primary).unwrap().contains("#123456"));

        let write = |path: &std::path::Path, _: &str, next: &str| { std::fs::write(path, next)?; Ok(()) };
        preferences::set_with("theme", &primary, &keys(extra, body).unwrap(), extra.format(), &locations, &write).unwrap();
        undo_with(extra, "theme", &locations, &keep).unwrap();
        assert_eq!(kept.get(), 2);
        assert!(std::fs::read_to_string(&primary).unwrap().contains("#abcdef"));

        // Nothing to write: the monitors aren't touched, unless the last try failed.
        apply_with(extra, "theme", body, &locations, &mut ledger, true, &keep).unwrap();
        assert_eq!(kept.get(), 2);
        apply_with(extra, "theme", body, &locations, &mut ledger, false, &keep).unwrap();
        assert_eq!(kept.get(), 3);
        // An edit of the person's own is put right.
        std::fs::write(&primary, "[decorations]\nbg_color = '#123456'\n").unwrap();
        apply_with(extra, "theme", body, &locations, &mut ledger, true, &keep).unwrap();
        assert_eq!(kept.get(), 4);
    }

    #[test]
    fn imports_can_only_change_known_theme_keys() {
        assert!(keys(Extra::Jay,"[theme]\nborder-color='#123456'\n").is_ok());
        assert!(keys(Extra::Jay,"on-startup='quit'\n[theme]\nborder-color='#123456'\n").is_err());
        assert_eq!(keys(Extra::Driftwm,"bg_color='#123456'\n").unwrap()["decorations"]["bg_color"],"#123456");
        assert!(keys(Extra::Driftwm,"bg_color='#123456'\nmod_key='alt'\n").is_err());
        assert!(keys(Extra::Labwc,"window.active.border.color: #abcdef\nwindow.label.text.justify: center\n").is_ok());
        assert!(keys(Extra::Labwc,"window.active.border.color: invalid\n").is_err());
        assert!(keys(Extra::Labwc,"border.width: 12\n").is_err());
    }
}
