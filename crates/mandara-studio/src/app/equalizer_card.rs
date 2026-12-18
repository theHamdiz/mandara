//! Studio → Audio & media → Equalizer (#376): on / off, the main preset,
//! an own preset per output, automatic preamp, and your presets: save,
//! rename, delete, import and export. The bands themselves are in the
//! shell's Equalizer panel, beside the sound they change.
//!
//! While the plugin is off the page shows only its compact offer; nothing
//! is read or kept.

use gpui::{AnyElement, App, ClickEvent, Context, Global, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_config::equalizer::{EqualizerSettings, PresetRef};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf};
use mandara_services::audio::Device;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::plugins::equalizer as eqp;

use super::StudioView;
use super::compositor_page::{button, card, chip, group_title, heading};
use super::form;
use crate::tokens::*;

/// The new-preset name field and the rename field.
const NEW_NAME: &str = "eq-new-name";
const RENAME: &str = "eq-rename";

#[derive(Default)]
struct EqStudio {
    /// Your preset being renamed.
    renaming: Option<String>,
    /// The last action's result (text, error).
    note: Option<(String, bool)>,
    /// Whether PipeWire's `pipewire` is installed, as last checked.
    program: Program,
    /// The switch as last shown: flipping it checks again.
    seen_on: bool,
    /// Counts the checks started: only the latest one's answer counts.
    generation: u64,
}
impl Global for EqStudio {}

/// The `pipewire` check: a walk of `$PATH`, so it runs off the UI thread,
/// once, and again on a visit to the page or a flip of the switch (after
/// installing it), never per render.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Program {
    #[default]
    Unknown,
    Checking,
    Installed(bool),
}

impl EqStudio {
    /// Whether the "isn't installed" note shows now, and the check to start
    /// (its generation), if one must.
    fn program_missing(&mut self, on: bool) -> (bool, Option<u64>) {
        if self.seen_on != on {
            self.seen_on = on;
            self.program = Program::Unknown;
        }
        if !on {
            return (false, None);
        }
        match self.program {
            Program::Installed(installed) => (!installed, None),
            Program::Checking => (false, None),
            Program::Unknown => {
                self.program = Program::Checking;
                self.generation += 1;
                (false, Some(self.generation))
            }
        }
    }

    /// Check `generation`'s answer: dropped unless it is the latest check
    /// and still awaited (one started before a visit may land after the
    /// next visit's check started).
    fn checked(&mut self, generation: u64, installed: bool) {
        if self.program == Program::Checking && generation == self.generation {
            self.program = Program::Installed(installed);
        }
    }

    /// Entering the Audio & media page.
    fn visited(&mut self) {
        self.program = Program::Unknown;
    }
}

/// Studio is entering the Audio & media page.
pub(super) fn visited(cx: &mut App) {
    if cx.has_global::<EqStudio>() {
        st(cx).visited();
    }
}

/// The output being heard: the equalizer's target while it runs (the
/// mixer reports it as the default), else the default output.
fn heard(outputs: &[Device]) -> Option<String> {
    outputs.iter().find(|d| d.is_default).map(|d| d.name.clone())
}

fn st(cx: &mut App) -> &mut EqStudio {
    cx.default_global::<EqStudio>()
}

/// Edits `[plugins.settings.equalizer]` (mirrored to the shell, which
/// applies it at once).
fn update(cx: &mut App, f: impl FnOnce(&mut EqualizerSettings) -> Result<(), String>) -> Result<(), String> {
    // From the shared settings cache: parsed once per config change.
    let mut s = (*eqp::settings(cx)).clone();
    f(&mut s)?;
    mandara_ui::update_config(cx, |c| s.sanitized().store(&mut c.plugins));
    Ok(())
}

fn note(cx: &mut App, result: Result<String, String>) {
    st(cx).note = Some(match result {
        Ok(text) => (text, false),
        Err(text) => (text, true),
    });
}

impl StudioView {
    /// The equalizer's group on the Audio & media page; `outputs` are the
    /// output devices (the equalizer's own sink is never among them).
    pub(super) fn equalizer_card(&mut self, cfg: &ShellConfig, outputs: &[Device], p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let on = cx.try_global::<mandara_plugins::PluginRegistry>().is_some_and(|r| r.is_enabled(eqp::ID, &cfg.plugins));
        if !on {
            return self.plugin_offer(eqp::ID, p, cx);
        }
        let s = eqp::settings(cx);
        let main = s.preset_for(None).key().to_string();
        let preset_chips = |prefix: String, selected: &str, device: Option<String>| {
            div().row().flex_wrap().gap(px(SPACE_6_PX)).children(s.all().enumerate().map(|(i, preset)| {
                let key = preset.key().to_string();
                let device = device.clone();
                chip(SharedString::from(format!("{prefix}-{i}")), preset.display(), preset.key() == selected, p).on_click(move |_: &ClickEvent, _, cx| {
                    let key = key.clone();
                    let device = device.clone();
                    let _ = update(cx, move |s| match &device {
                        Some(d) => s.set_device(d, Some(&key)),
                        None => {
                            s.preset = key;
                            Ok(())
                        }
                    });
                })
            }))
        };
        let switch_row = |id: &'static str, title: SharedString, detail: SharedString, value: bool, flip: fn(&mut EqualizerSettings)| {
            super::keyboard::switch_role(div().id(id), title.clone(), value)
                .row()
                .items_center()
                .gap(px(SPACE_12_PX))
                .cursor_pointer()
                .child(div().flex_1().min_w(px(0.0)).child(heading(title, detail, p)))
                .child(form::switch(value, p))
                .on_click(move |_: &ClickEvent, _, cx| {
                    let _ = update(cx, |s| {
                        flip(s);
                        Ok(())
                    });
                })
        };
        let (missing, check) = st(cx).program_missing(s.on);
        if let Some(generation) = check {
            form::job(cx, || Ok(mandara_services::equalizer::find_program().is_some()), move |_, installed, cx| st(cx).checked(generation, installed.unwrap_or(true)));
        }

        // Main switch, preamp, main preset.
        let general = card(p)
            .child(switch_row("eq-on", t("Equalizer").into(), t("Ten bands for everything you hear, run by PipeWire. The bands are in the Equalizer panel on the bar.").into(), s.on, |s| s.on = !s.on))
            .when(missing, |el| el.child(form::note(&tf("{program} isn't installed, so the equalizer stays off", &[("program", &"pipewire")]), true, p)))
            .child(switch_row("eq-auto", t("Automatic preamp").into(), t("Lowers the level by the largest boost, so boosts never clip").into(), s.auto_preamp, |s| s.auto_preamp = !s.auto_preamp))
            .child(heading(t("Preset"), t("Used by every output without its own"), p))
            .child(preset_chips("eq-main".into(), &main, None));

        // Outputs with their own preset.
        let devices = card(p).child(heading(t("Per output"), t("Give an output its own preset: headphones and speakers rarely want the same curve"), p)).children(outputs.iter().enumerate().map(|(n, d)| {
            let own = s.devices.get(&d.name).cloned();
            let label = cfg.audio.device_label(&d.name, &d.description).to_string();
            let name = d.name.clone();
            let shown = own.as_deref().and_then(|k| s.find(k)).map(|p| p.display());
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_8_PX))
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_12_PX))
                        .child(div().flex_1().min_w(px(0.0)).child(heading(label, shown.map_or_else(|| t("Uses the main preset").to_string(), |p| tf("Own preset: {preset}", &[("preset", &p)])), p)))
                        .child(button(SharedString::from(format!("eq-dev-{n}")), if own.is_some() { "close" } else { "plus" }, if own.is_some() { t("Use main") } else { t("Own preset") }, false, p).on_click({
                            let main = main.clone();
                            let has_own = own.is_some();
                            move |_: &ClickEvent, _, cx| {
                                let (name, main) = (name.clone(), main.clone());
                                let _ = update(cx, move |s| s.set_device(&name, (!has_own).then_some(main.as_str())));
                            }
                        })),
                )
                .when_some(own.clone(), |el, own| el.child(preset_chips(format!("eq-dev-{n}-preset"), &own, Some(d.name.clone()))))
                .into_any_element()
        }));

        // Your presets.
        let renaming = st(cx).renaming.clone();
        let rename_field = renaming.as_ref().map(|_| form::input(RENAME, t("New name"), false, cx));
        let new_field = form::input(NEW_NAME, t("Name for the curve you hear now"), false, cx);
        let mine: Vec<AnyElement> = s
            .all()
            .filter_map(|preset| match preset {
                PresetRef::User(u) => Some(u.name.clone()),
                _ => None,
            })
            .enumerate()
            .map(|(n, name)| {
                if renaming.as_deref() == Some(name.as_str())
                    && let Some(field) = rename_field.clone()
                {
                    let from = name.clone();
                    return div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .child(div().flex_1().min_w(px(0.0)).child(field))
                        .child(button("eq-rename-ok", "check", t("Rename"), true, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            let to = form::value(RENAME, cx);
                            let from = from.clone();
                            let result = update(cx, |s| s.rename(&from, &to).map(|_| ()).map_err(|e| e.message()));
                            if result.is_ok() {
                                st(cx).renaming = None;
                                form::clear(RENAME, cx);
                            }
                            note(cx, result.map(|()| t("Renamed").to_string()));
                            cx.notify();
                        })))
                        .child(button("eq-rename-cancel", "close", t("Cancel"), false, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            st(cx).renaming = None;
                            cx.notify();
                        })))
                        .into_any_element();
                }
                let (rename, export, delete) = (name.clone(), name.clone(), name.clone());
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(TEXT_13_PX)).child(name))
                    .child(button(SharedString::from(format!("eq-ren-{n}")), "pencil", t("Rename"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        st(cx).renaming = Some(rename.clone());
                        form::fill(RENAME, &rename, cx);
                        cx.notify();
                    })))
                    .child(button(SharedString::from(format!("eq-exp-{n}")), "download", t("Export"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| Self::eq_export(export.clone(), cx))))
                    .child(button(SharedString::from(format!("eq-del-{n}")), "trash", t("Delete"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        let name = delete.clone();
                        let result = update(cx, |s| if s.delete(&name) { Ok(()) } else { Err(t("Already gone").to_string()) });
                        note(cx, result.map(|()| tf("Deleted {name}", &[("name", &name)])));
                        cx.notify();
                    })))
                    .into_any_element()
            })
            .collect();
        let empty = mine.is_empty();
        let heard = heard(outputs);
        let yours = card(p)
            .child(heading(t("Your presets"), t("Saved, imported and shared as small files; bands you move on a built-in preset land in Custom"), p))
            .when(empty, |el| el.child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(t("None yet"))))
            .children(mine)
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(div().flex_1().min_w(px(0.0)).child(new_field))
                    .child(button("eq-save", "plus", t("Save"), true, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        let name = form::value(NEW_NAME, cx);
                        let result = update(cx, |s| s.save_heard(&name, heard.as_deref()).map(|_| ()));
                        if result.is_ok() {
                            form::clear(NEW_NAME, cx);
                        }
                        note(cx, result.map(|()| tf("Saved {name}", &[("name", &name)])));
                        cx.notify();
                    })))
                    .child(button("eq-import", "folder", t("Import…"), false, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| Self::eq_import(cx)))),
            )
            .when_some(st(cx).note.clone(), |el, (text, error)| el.child(form::note(&text, error, p)));

        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(group_title(t("Equalizer"), p))
            .child(general)
            .when(!outputs.is_empty(), |el| el.child(devices))
            .child(yours)
            .into_any_element()
    }

    fn eq_import(cx: &mut Context<Self>) {
        let title = t("Import an equalizer preset");
        let filter = t("Equalizer presets");
        form::job(
            cx,
            move || {
                let filters = [mandara_services::file_chooser::Filter { name: filter, mime_types: &["application/toml", "text/plain"] }];
                match mandara_services::file_chooser::open_file(title, &filters, dirs::download_dir()) {
                    Ok(Some(path)) => eqp::read_preset_file(&path).map(Some),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                }
            },
            |_, result, cx| {
                let result = match result {
                    Ok(Some(text)) => {
                        let mut name = String::new();
                        update(cx, |s| s.import(&text).map(|n| name = n)).map(|()| tf("Imported {name}", &[("name", &name)]))
                    }
                    Ok(None) => return,
                    Err(e) => Err(e),
                };
                note(cx, result);
            },
        );
    }

    fn eq_export(name: String, cx: &mut Context<Self>) {
        let title = t("Export to which folder?");
        let settings = (*eqp::settings(cx)).clone();
        form::job(
            cx,
            move || match mandara_services::file_chooser::pick_folder(title, Some(eqp::export_dir())) {
                Ok(Some(dir)) => eqp::export_preset(&settings, &name, Some(dir)).map(Some),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            },
            |_, result, cx| match result {
                Ok(Some(path)) => note(cx, Ok(tf("Exported to {file}", &[("file", &path.display())]))),
                Ok(None) => {}
                Err(e) => note(cx, Err(e)),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipewire_check_runs_once_per_visit_or_flip_never_per_render() {
        let mut eq = EqStudio::default();
        assert_eq!(eq.program_missing(false), (false, None), "off: nothing is checked");
        let (_, Some(first)) = eq.program_missing(true) else { panic!("on: one check starts") };
        assert_eq!(eq.program_missing(true), (false, None), "renders while it runs start none");
        eq.checked(first, false);
        for _ in 0..3 {
            assert_eq!(eq.program_missing(true), (true, None), "the answer is kept");
        }
        eq.visited();
        let (_, Some(second)) = eq.program_missing(true) else { panic!("a visit checks again") };
        eq.checked(second, true);
        assert_eq!(eq.program_missing(true), (false, None));
        eq.program_missing(false);
        assert!(eq.program_missing(true).1.is_some(), "turning it on again checks again");
        eq.visited();
        eq.checked(first, false);
        assert!(eq.program_missing(true).1.is_some(), "an answer from before the visit is dropped");
    }

    #[test]
    fn a_check_from_before_a_visit_never_answers_for_the_next_one() {
        let mut eq = EqStudio::default();
        let (_, Some(before)) = eq.program_missing(true) else { panic!("a check starts") };
        eq.visited();
        let (_, Some(now)) = eq.program_missing(true) else { panic!("the visit's check starts") };
        // The old check lands while the new one runs: it doesn't count.
        eq.checked(before, false);
        assert_eq!(eq.program_missing(true), (false, None), "still waiting for the visit's own check");
        eq.checked(now, true);
        assert_eq!(eq.program_missing(true), (false, None), "installed: no note");
    }

    #[test]
    fn save_uses_the_output_being_heard() {
        let out = |name: &str, is_default| Device { name: name.into(), is_default, ..Device::default() };
        assert_eq!(heard(&[out("speakers", false), out("headphones", true)]).as_deref(), Some("headphones"));
        assert_eq!(heard(&[out("speakers", false)]), None);
    }
}
