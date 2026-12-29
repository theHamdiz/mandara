//! scroll's color include, checked by scroll itself.

use super::Extra;
use crate::app_themes::paths::Locations;
use anyhow::{Result,ensure};
use mandara_config::{compositor::Target,compositor_theme::{self,Kind},doctor::{self,CheckEnv,CheckerStatus}};
use mandara_theme::templates::{Ledger,Placement};
use std::path::{Path,PathBuf};

struct Native<'a> { primary: &'a Path,home: &'a Path }
impl doctor::theme::Validator for Native<'_> {
    fn check_live(&self, path: &Path) -> doctor::theme::LiveCheck {
        doctor::check_with(Target::Scroll, path, &CheckEnv {
            home: Some(self.home.into()),
            ..Default::default()
        }).into()
    }

    fn validate(&self,body: &str) -> Result<()> {
        let directory = self.primary.parent().ok_or_else(||anyhow::anyhow!("compositor configuration has no directory"))?;
        let file = tempfile::Builder::new().prefix(".mandara-check-").suffix(".conf").tempfile_in(directory)?;
        std::fs::write(file.path(),body)?;
        let report = doctor::check_with(Target::Scroll,file.path(),&CheckEnv {
            home:Some(self.home.into()),
            ..Default::default()
        });
        ensure!(report.status == CheckerStatus::Ran && report.problems() == 0,"the compositor rejected its color include: {}",report.raw);
        Ok(())
    }
}

fn primary(locations: &Locations) -> PathBuf { locations.config.join("scroll/config") }

fn block(path: &Path) -> [String;3] {
    ["# Mandara Shell app colors".into(),compositor_theme::include(Target::Scroll,Kind::AppColors,path),"# End Mandara Shell app colors".into()]
}

fn is_scroll_desktop() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|desktop| desktop.split(':').any(|name| name.eq_ignore_ascii_case("scroll")))
}

fn reload() -> Result<()> {
    if is_scroll_desktop() {
        let mut command = std::process::Command::new("scrollmsg");command.arg("reload");
        crate::app_themes::process::native(command,&std::sync::atomic::AtomicBool::new(false),crate::app_themes::process::TIMEOUT)?;
    }
    Ok(())
}

fn run_with_reload(work: impl FnOnce() -> Result<()>) -> Result<()> {
    if is_scroll_desktop() {
        crate::outputs::reload_preserving(&[], true, crate::outputs::current_revision(), || {
            work()
                .and_then(|()| reload())
                .map_err(|error| format!("{error:#}"))
        })
        .map_err(anyhow::Error::msg)
    } else {
        work()
    }
}

pub(super) fn apply(owner: &str,body: &str,locations: &Locations,ledger: &mut Ledger,previously_synced: bool) -> Result<Vec<PathBuf>> {
    use doctor::theme::Validator as _;
    let primary = primary(locations);
    let original = super::super::apply::read_text(&primary)?;
    let generated = Extra::Scroll.generated(locations);
    let generated_changed = !ledger.file_matches(owner,&generated,body);
    let next = compositor_theme::compose(Target::Scroll,Kind::AppColors,&original,&generated,true)?;
    let lines = block(&generated);
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    if previously_synced && !generated_changed && next == original {
        let block_changed = ledger.put_block(owner,&primary,&line_refs,Placement::End)?;
        if block_changed {
            run_with_reload(|| Ok(()))?;
        }
        return Ok(vec![generated,primary]);
    }
    let validator = Native { primary:&primary,home:&locations.home };
    validator.validate(body)?;
    ledger.put_file(owner,&generated,body)?;
    run_with_reload(|| {
        if next != original {
            doctor::fix::backup_files(Target::Scroll,std::slice::from_ref(&primary),&doctor::fix::backups_root())?;
            doctor::theme::guarded_write(&primary,&original,&next,&validator)?;
        }
        ledger.put_block(owner,&primary,&line_refs,Placement::End)?;
        Ok(())
    })?;
    Ok(vec![generated,primary])
}

pub(super) fn undo(_owner: &str,locations: &Locations) -> Result<()> {
    let primary = primary(locations);
    if !primary.try_exists()? { return Ok(()); }
    let original = super::super::apply::read_text(&primary)?;
    let generated = Extra::Scroll.generated(locations);
    let next = compositor_theme::compose(Target::Scroll,Kind::AppColors,&original,&generated,false)?;
    let include = compositor_theme::include(Target::Scroll,Kind::AppColors,&generated);
    let next = next.lines().filter(|line|line.trim() != include).fold(String::with_capacity(next.len()),|mut body,line| { body.push_str(line);body.push('\n');body });
    if next == original && !is_scroll_desktop() {
        return Ok(());
    }
    run_with_reload(|| {
        if next != original {
            doctor::theme::guarded_write(&primary,&original,&next,&Native { primary:&primary,home:&locations.home })?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn include_paths_are_escaped_and_undo_markers_match_the_shared_composer() {
        let path = Path::new("/tmp/a b/colors.conf");
        let lines = block(path);
        let body = compositor_theme::compose(Target::Scroll,Kind::AppColors,"set $mod Mod4\n",path,true).unwrap();
        assert!(body.contains(&lines.join("\n")));
        assert!(lines[1].contains(r"/tmp/a\ b/colors.conf"));
        assert_eq!(compositor_theme::compose(Target::Scroll,Kind::AppColors,&body,path,false).unwrap(),"set $mod Mod4\n");
    }

    #[test]
    fn previously_synced_unchanged_scroll_skips_validation_and_reload() {
        let root = tempfile::tempdir().unwrap();
        let locations = Locations {
            home: root.path().into(),
            config: root.path().join("config"),
            data: root.path().join("data"),
            cache: root.path().join("cache"),
            state: root.path().join("state"),
        };
        let primary_path = primary(&locations);
        let generated_path = Extra::Scroll.generated(&locations);
        let invalid_directive = "not_a_valid_scroll_directive_for_testing\n";
        std::fs::create_dir_all(primary_path.parent().unwrap()).unwrap();
        let composed = compositor_theme::compose(
            Target::Scroll,
            Kind::AppColors,
            "set $mod Mod4\n",
            &generated_path,
            true,
        )
        .unwrap();
        std::fs::write(&primary_path, composed).unwrap();

        let owner = "community:scroll/scroll";
        let mut ledger = Ledger::default();
        ledger.put_file(owner, &generated_path, invalid_directive).unwrap();
        let lines = block(&generated_path);
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        ledger.put_block(owner, &primary_path, &line_refs, Placement::End).unwrap();

        let skipped = apply(owner, invalid_directive, &locations, &mut ledger, true).unwrap();
        assert_eq!(skipped, vec![generated_path.clone(), primary_path.clone()]);

        assert!(apply(owner, invalid_directive, &locations, &mut ledger, false).is_err());
        assert!(apply(owner, "another_invalid_directive\n", &locations, &mut ledger, true).is_err());
    }
}
