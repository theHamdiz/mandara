//! What an apply will do, step by step: the exact files and commands,
//! shown to you before anything runs, and run as is by the root side.
//!
//! The plan is a pure function of what was detected and what you asked
//! for ([`build`]). The root side detects again with admin rights,
//! rebuilds the plan and compares its [`Plan::digest`] with the one you
//! approved: a system that looks different with admin rights (a config
//! only root can read, a changed setup) gets no changes, and the new plan
//! comes back for you to review.

use std::path::{Path, PathBuf};

use crate::detect::{Detection, Initramfs, Loader};
use crate::theme::{self, Kind};

pub use mandara_services::boot::plan::*;

/// Why a plan can't be made (`tk`-style English for the CLI; Studio shows
/// it as is).
fn refuse(msg: impl Into<String>) -> Result<Plan, String> {
    Err(msg.into())
}

/// The keys a GRUB theme needs, given what is set now.
fn grub_keys(g: &super::detect::Grub, theme_txt: &Path, gfxmode: Option<&str>) -> Vec<(String, Option<String>)> {
    let mut keys = vec![("GRUB_THEME".to_string(), Some(theme_txt.display().to_string()))];
    if let Some(mode) = gfxmode {
        keys.push(("GRUB_GFXMODE".into(), Some(format!("{mode},auto"))));
    }
    // A theme needs the graphical terminal. A text console is swapped for
    // it; other outputs (a serial console) stay alongside, and the input
    // stays what it was. Restore puts every key back.
    let has_gfx = |t: &str| t.split_whitespace().any(|w| w == "gfxterm");
    let with_gfx = |t: &str| std::iter::once("gfxterm").chain(t.split_whitespace().filter(|w| *w != "console" && *w != "gfxterm")).collect::<Vec<_>>().join(" ");
    match (g.current.terminal.as_deref().filter(|t| !t.trim().is_empty()), g.current.terminal_output.as_deref()) {
        // GRUB_TERMINAL sets input and output at once.
        (Some(t), _) if !has_gfx(t) => {
            keys.push(("GRUB_TERMINAL".into(), None));
            if g.current.terminal_input.is_none() {
                keys.push(("GRUB_TERMINAL_INPUT".into(), Some(t.to_string())));
            }
            keys.push(("GRUB_TERMINAL_OUTPUT".into(), Some(with_gfx(t))));
        }
        (Some(_), _) => {}
        (None, Some(out)) if !has_gfx(out) => keys.push(("GRUB_TERMINAL_OUTPUT".into(), Some(with_gfx(out)))),
        _ => {}
    }
    keys
}

fn initramfs(p: &super::detect::Plymouth) -> Result<&Initramfs, String> {
    p.initramfs.as_ref().ok_or_else(|| "Mandara can't tell how this system rebuilds its initramfs (mkinitcpio, dracut or update-initramfs), so the splash can't be changed safely".to_string())
}

/// The plan for `req` on the detected system. `stage` is where the staged
/// theme can be read now (your folder, or the root side's own copy).
pub fn build(det: &Detection, req: &Request, stage: Option<&Path>) -> Result<Plan, String> {
    if !det.supported {
        return refuse("Boot look isn't supported on FreeBSD (its loader is out of scope)");
    }
    req.validate()?;
    let mut notes = Vec::new();
    match req {
        Request::MenuTheme { theme, gfxmode } => {
            let Some(loader) = det.menu_target() else {
                return refuse(format!("Mandara can't tell which bootloader this machine uses ({}), so nothing is changed", det.evidence));
            };
            let stage_dir = stage.unwrap_or(&theme.dir);
            match loader {
                Loader::Grub => {
                    let Some(g) = &det.grub else { return refuse("GRUB's files weren't found") };
                    if let Some(full) = &g.efi_full_config {
                        return refuse(format!("GRUB reads its menu from {} on this system (an older layout Mandara doesn't change)", full.display()));
                    }
                    if theme.include.is_some() {
                        return refuse("that is a rEFInd theme, and this machine boots with GRUB");
                    }
                    let info = theme::check_grub(stage_dir)?;
                    let to = g.dir.join("themes").join(&theme.name);
                    let mut steps = vec![Step::GrubPreflight { mkconfig: g.mkconfig.clone(), check: g.script_check.clone(), cfg: g.cfg.clone() }, Step::InstallTheme { from: theme.dir.clone(), to: to.clone(), kind: Kind::Grub }];
                    if !info.needs_mkfont.is_empty() {
                        let Some(mkfont) = &g.mkfont else { return refuse("the theme ships only a TrueType font and grub-mkfont isn't installed") };
                        for font in &info.needs_mkfont {
                            for size in theme::font_sizes(&info.fonts) {
                                let stem = font.file_stem().unwrap_or_default().to_string_lossy();
                                steps.push(Step::MakeFont { tool: mkfont.clone(), size, font: to.join(font), out: to.join(format!("{stem}-{size}.pf2")) });
                            }
                        }
                    }
                    let keys = grub_keys(g, &to.join("theme.txt"), gfxmode.as_deref());
                    match &g.dropin_dir {
                        Some(d) => {
                            let file = d.join(GRUB_DROPIN);
                            steps.push(Step::Backup { path: file.clone() });
                            steps.push(Step::GrubDropIn { file, keys });
                        }
                        None => {
                            steps.push(Step::Backup { path: g.defaults.clone() });
                            steps.push(Step::GrubKeys { file: g.defaults.clone(), keys });
                        }
                    }
                    steps.push(Step::Backup { path: g.cfg.clone() });
                    steps.push(Step::GrubConfig { mkconfig: g.mkconfig.clone(), check: g.script_check.clone(), cfg: g.cfg.clone() });
                    if g.current.menu_hidden {
                        notes.push(Note::GrubMenuHidden);
                    }
                    if det.secure_boot == Some(true) {
                        notes.push(Note::SecureBootUnaffected);
                    }
                    Ok(Plan { loader: Some(loader), steps, notes })
                }
                Loader::Refind => {
                    let Some(r) = &det.refind else { return refuse("rEFInd's files weren't found") };
                    let Some(include) = &theme.include else { return refuse("that is a GRUB theme, and this machine boots with rEFInd") };
                    theme::check_refind(stage_dir, &theme.name, include)?;
                    let to = r.dir.join("themes").join(&theme.name);
                    if det.secure_boot == Some(true) {
                        notes.push(Note::SecureBootUnaffected);
                    }
                    Ok(Plan {
                        loader: Some(loader),
                        steps: vec![Step::InstallTheme { from: theme.dir.clone(), to, kind: Kind::Refind }, Step::Backup { path: r.conf.clone() }, Step::RefindInclude { file: r.conf.clone(), include: format!("themes/{}/{include}", theme.name) }],
                        notes,
                    })
                }
                Loader::Limine => refuse("Limine has no theme folders: change its look with the Limine options instead"),
                Loader::SystemdBoot => refuse("systemd-boot has no themes or colours to change"),
            }
        }
        Request::LimineStyle { style } => {
            if det.menu_target() != Some(Loader::Limine) {
                return refuse(format!("this machine doesn't boot with Limine ({})", det.evidence));
            }
            let Some(l) = &det.limine else { return refuse("Limine's config wasn't found") };
            if let Some(shadow) = super::detect::limine_shadow(l) {
                return refuse(format!("Limine reads {} before {}, so Mandara doesn't change either", shadow.display(), l.config.display()));
            }
            let options = style.options()?;
            let mut steps = vec![Step::Backup { path: l.config.clone() }];
            if let Some(w) = &style.wallpaper {
                let to = l.esp.join(LIMINE_WALLPAPER);
                steps.push(Step::Backup { path: to.clone() });
                steps.push(Step::CopyFile { from: w.clone(), to });
            }
            steps.push(Step::LimineOptions { file: l.config.clone(), options });
            if l.enroll {
                let Some(tool) = &l.enroll_tool else { return refuse("your Limine config's hash is enrolled and limine-enroll-config isn't installed") };
                steps.push(Step::LimineEnroll { tool: tool.clone() });
                notes.push(Note::LimineEnrolled);
            }
            if l.entry_tool {
                notes.push(Note::LimineEntryTool);
            }
            Ok(Plan { loader: Some(Loader::Limine), steps, notes })
        }
        Request::Splash { theme } => {
            let Some(p) = &det.plymouth else { return refuse("Plymouth isn't installed") };
            let initramfs = initramfs(p)?;
            let mut steps = Vec::new();
            let name = match theme {
                SplashChoice::Installed { name } => {
                    if !p.installed.contains(name) {
                        return refuse(format!("the splash theme {name} isn't installed"));
                    }
                    name.clone()
                }
                SplashChoice::Staged(s) => {
                    theme::check_plymouth(stage.unwrap_or(&s.dir), &s.name, Some(&p.modules))?;
                    steps.push(Step::InstallTheme { from: s.dir.clone(), to: p.themes_dir.join(&s.name), kind: Kind::Plymouth });
                    s.name.clone()
                }
            };
            steps.push(Step::Backup { path: PathBuf::from(PLYMOUTHD_CONF) });
            steps.push(Step::PlymouthDefault { tool: p.set_default.clone(), name });
            steps.push(Step::Initramfs { argv: initramfs.argv() });
            if p.in_initramfs == Some(false) {
                notes.push(Note::PlymouthNotInInitramfs);
            }
            if !p.splash_on_cmdline {
                notes.push(Note::NoSplashOnCmdline);
            }
            Ok(Plan { loader: det.in_use, steps, notes })
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
