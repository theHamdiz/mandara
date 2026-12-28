//! Studio → Typography, in two tabs: the fonts in use, a live specimen of
//! the four families (each drawn in its own face, at the chosen weight and
//! scale) over the settings; and the library, where more are installed
//! ([`super::font_library`], which exists only while its tab is shown).
//! The page belongs to the Typography plugin; while it is off the page
//! offers it over the specimen of the fonts still in use. The Fontconfig
//! permission handoff stays either way: `fonts sync` is core, runs with
//! the plugin off, and sends you here when Fontconfig needs permission.

use std::ffi::OsString;

use gpui::{AnyElement, AppContext as _, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::font_sync::{self, ApplyEnv, Families, FontGsettingsCommand, FontconfigAccess, FontconfigNeed, FontconfigNotice};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::buttons::{Ink, designed};
use mandara_ui::components::surfaces::{CardSurface as _, Fill};

use super::font_library::{self, FontLibrary, Kept};
use super::page_tabs::{self, PageTab};
use super::{StudioView, admin_run, grid, grouped, icon};
use crate::registry::{self, Section};
use crate::tokens::*;

/// The page's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TypographyTab {
    #[default]
    InUse,
    Library,
}

impl TypographyTab {
    pub const ALL: [Self; 2] = [Self::InUse, Self::Library];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.slug() == text)
    }
}

impl PageTab for TypographyTab {
    fn slug(self) -> &'static str {
        match self {
            Self::InUse => "fonts",
            Self::Library => "library",
        }
    }

    fn label(self) -> String {
        match self {
            Self::InUse => t("Fonts in use"),
            Self::Library => t("Font library"),
        }
        .into()
    }

    fn icon(self) -> &'static str {
        match self {
            Self::InUse => "check",
            Self::Library => "download",
        }
    }
}

/// The chosen tab, the font library while it is shown, and what it left
/// to come back to while it isn't.
#[derive(Default)]
pub(super) struct Tabs {
    tab: TypographyTab,
    library: Option<Entity<FontLibrary>>,
    kept: Kept,
}

impl Tabs {
    /// Lets go of the library (its lists, rows and pictures), keeping what
    /// was typed and picked. Installs go on.
    fn hide_library(&mut self, cx: &gpui::App) {
        if let Some(library) = self.library.take() {
            self.kept = library.read(cx).kept(cx);
        }
    }
}

/// The specimen tiles: four across, two by two, or a column.
const SPECIMEN_GRID: CardGrid = CardGrid { min_w: 220.0, max_w: 1000.0, gap: BENTO_GAP_PX };
/// A tile's large glyph pair and its glyph line.
const SPECIMEN_GLYPH_PX: f32 = 46.0;
const SPECIMEN_LINE_PX: f32 = 15.0;
/// Glyph specimens, not words: the shapes that tell faces apart (no
/// language to translate). Latin, Arabic and the monospace tells.
const LATIN_PAIR: &str = "Aa";
const LATIN_LINE: &str = "Aa Bb Cc Gg Rr 0123456789";
const ARABIC_PAIR: &str = "أب";
const ARABIC_LINE: &str = "أ ب ج د هـ و ز ح ط ١٢٣٤٥";
const MONO_PAIR: &str = "{}";
const MONO_LINE: &str = "0O 1lI rn m {} [] => 0123";

/// Cached background diagnosis state for Studio → Typography so rendering
/// never performs filesystem metadata checks or reads on the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FontconfigDiagKey {
    sync: mandara_config::FontSyncConfig,
    ui: String,
    display: String,
    arabic: String,
    mono: String,
    fallback: Vec<String>,
    epoch: u64,
}

impl FontconfigDiagKey {
    fn from_cfg(cfg: &ShellConfig, epoch: u64) -> Self {
        let t = &cfg.typography;
        Self {
            sync: t.sync.clone(),
            ui: t.ui_font.clone(),
            display: t.display_font.clone(),
            arabic: t.arabic_font.clone(),
            mono: t.mono_font.clone(),
            fallback: t.fallback_fonts.clone(),
            epoch,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct FontconfigDiagState {
    epoch: u64,
    seq: u64,
    in_flight_seq: Option<u64>,
    requested_key: Option<FontconfigDiagKey>,
    resolved_key: Option<FontconfigDiagKey>,
    notice: Option<FontconfigNotice>,
    in_home: bool,
}

impl FontconfigDiagState {
    pub(super) fn reset_cache(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.requested_key = None;
        self.resolved_key = None;
    }

    fn current(&self) -> (Option<FontconfigNotice>, bool) {
        if self.resolved_key.is_some() {
            (self.notice.clone(), self.in_home)
        } else {
            (None, false)
        }
    }

    fn apply_result(&mut self, seq: u64, key: FontconfigDiagKey, notice: Option<FontconfigNotice>, in_home: bool) -> bool {
        if self.seq != seq {
            return false;
        }
        self.in_flight_seq = None;
        self.resolved_key = Some(key);
        self.notice = notice;
        self.in_home = in_home;
        true
    }
}

fn fontconfig_notice_copy(notice: &FontconfigNotice, in_home: bool) -> Option<(String, String, &'static str, bool)> {
    match (&notice.access, notice.need) {
        (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Apply) if in_home => Some((
            t("Fontconfig folder is owned by root").to_string(),
            tf(
                "{path} is owned by root, so automatic font sync cannot write its drop-in there. Approve once to install Mandara's aliases in ~/.config/fontconfig/conf.d without touching your fonts.conf.",
                &[("path", &path.display().to_string())],
            ),
            "Grant & apply",
            true,
        )),
        (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Apply) => Some((
            t("Fontconfig folder is owned by root").to_string(),
            tf(
                "{path} is owned by root and your config directory is outside your home folder, so Studio cannot elevate automatically. Adjust permissions there and sync again.",
                &[("path", &path.display().to_string())],
            ),
            "",
            false,
        )),
        (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Restore) if in_home => Some((
            t("Fontconfig drop-in is owned by root").to_string(),
            tf(
                "{path} is owned by root, so automatic sync cannot remove Mandara's drop-in there. Approve once to remove it cleanly.",
                &[("path", &path.display().to_string())],
            ),
            "Remove drop-in",
            true,
        )),
        (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Restore) => Some((
            t("Fontconfig drop-in is owned by root").to_string(),
            tf(
                "{path} is owned by root and your config directory is outside your home folder, so Studio cannot restore fontconfig automatically. Adjust permissions there and sync again to finish restoring.",
                &[("path", &path.display().to_string())],
            ),
            "",
            false,
        )),
        (FontconfigAccess::NotWritable { path, reason }, FontconfigNeed::Apply) => Some((
            t("Fontconfig folder isn't writable").to_string(),
            tf("Couldn't write Mandara's fontconfig drop-in at {path} ({reason}).", &[("path", &path.display().to_string()), ("reason", reason)]),
            "",
            false,
        )),
        (FontconfigAccess::NotWritable { path, reason }, FontconfigNeed::Restore) => Some((
            t("Fontconfig drop-in isn't writable").to_string(),
            tf("Couldn't remove Mandara's fontconfig drop-in at {path} ({reason}).", &[("path", &path.display().to_string()), ("reason", reason)]),
            "",
            false,
        )),
        (FontconfigAccess::PreservedCustom { path }, _) => Some((
            t("Existing custom fontconfig preserved").to_string(),
            tf(
                "{path} wasn't written by Mandara (or was edited manually), so Studio won't overwrite it automatically. Move or rename that file and sync again if you want Mandara to manage fontconfig.",
                &[("path", &path.display().to_string())],
            ),
            "",
            false,
        )),
        (FontconfigAccess::Writable, _) => None,
    }
}

fn format_admin_outcome(need: FontconfigNeed, res: Result<Result<(), String>, String>) -> (bool, String, bool) {
    match res {
        Ok(Ok(())) => {
            let msg = match need {
                FontconfigNeed::Apply => t("Done. Fontconfig aliases are in place."),
                FontconfigNeed::Restore => t("Done. Fontconfig was restored to its previous state."),
            };
            (true, msg.to_string(), true)
        }
        Ok(Err(sync_err)) => {
            let msg = match need {
                FontconfigNeed::Apply => tf("Fontconfig aliases are in place, though syncing other desktop targets failed: {error}", &[("error", &sync_err)]),
                FontconfigNeed::Restore => tf("Fontconfig was restored to its previous state, though restoring other desktop targets failed: {error}", &[("error", &sync_err)]),
            };
            (false, msg, true)
        }
        Err(err) => (false, err, false),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdminFollowupPlan {
    ReconcileLive,
    SettingsChanged,
}

fn admin_followup_plan(need: FontconfigNeed, submitted_families: &Families, live_cfg: &ShellConfig) -> AdminFollowupPlan {
    let sync = &live_cfg.typography.sync;
    let live_wants_fc = sync.enabled && (sync.fontconfig || sync.browsers);
    let matches = match need {
        FontconfigNeed::Apply => live_wants_fc && Families::from_typography(&live_cfg.typography) == *submitted_families,
        FontconfigNeed::Restore => !live_wants_fc,
    };
    if matches { AdminFollowupPlan::ReconcileLive } else { AdminFollowupPlan::SettingsChanged }
}

impl StudioView {
    pub(crate) fn show_typography_tab(&mut self, tab: TypographyTab, cx: &mut Context<Self>) {
        if self.fonts.tab != tab {
            self.fonts.hide_library(cx);
            self.fonts.tab = tab;
            self.content_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Another page is shown: the library goes, and what was typed and
    /// picked there waits. Coming to this one, fonts installed from the
    /// terminal meanwhile become usable.
    pub(super) fn leave_fonts(&mut self, next: Section, cx: &mut Context<Self>) {
        self.fonts.hide_library(cx);
        self.fonts.tab = TypographyTab::default();
        if next == Section::Typography {
            mandara_ui::font_library::reload(|c| c.studio_typography(), |_, _| {}, cx);
        }
    }

    /// The Typography plugin went off: the library and its installs stop.
    pub(super) fn release_typography(&mut self, cx: &mut Context<Self>) {
        self.fonts = Tabs::default();
        font_library::stop(cx);
    }

    pub(crate) fn hide_font_library(&mut self, cx: &gpui::App) {
        self.fonts.hide_library(cx);
    }

    /// Whether the library fills the window (its list scrolls, not the page).
    pub(super) fn font_library_fills(&self, cfg: &ShellConfig, cx: &gpui::App) -> bool {
        self.query.is_empty() && self.section == Section::Typography && self.fonts.tab == TypographyTab::Library && mandara_ui::plugins::typography::on_in(&cfg.plugins, cx)
    }

    /// The tabs over the library, which exists from here on.
    fn font_library(&mut self, cfg: &ShellConfig, tabs: AnyElement, window: &gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        if !window.is_visible() {
            self.fonts.hide_library(cx);
            return tabs;
        }
        let width = self.page.column_w;
        let kept = &mut self.fonts.kept;
        let library = self
            .fonts
            .library
            .get_or_insert_with(|| {
                let (env, kept) = (mandara_services::font_library::Env::current(cfg.font_library.sources.clone()), std::mem::take(kept));
                cx.new(|cx| FontLibrary::new(env, kept, cx))
            })
            .clone();
        library.update(cx, |library, cx| library.set_width(width, cx));
        div().w_full().flex_1().min_h(px(0.0)).row().flex_col().gap(px(SPACE_18_PX)).child(tabs).child(div().w_full().flex_1().min_h(px(0.0)).child(library)).into_any_element()
    }

    fn ensure_fontconfig_diag(&mut self, cfg: &ShellConfig, cx: &mut Context<Self>) -> (Option<FontconfigNotice>, bool) {
        let diag = self.fontconfig_diag.get_or_insert_with(Default::default);
        let key = FontconfigDiagKey::from_cfg(cfg, diag.epoch);
        if diag.requested_key.as_ref() != Some(&key) {
            diag.requested_key = Some(key.clone());
            diag.seq = diag.seq.saturating_add(1);
            let my_seq = diag.seq;
            diag.in_flight_seq = Some(my_seq);
            let cfg_clone = cfg.clone();
            let task = cx.background_executor().spawn(async move {
                let env = ApplyEnv::current();
                (font_sync::fontconfig_action_needed(&cfg_clone, &env), font_sync::config_dir_in_home(&env))
            });
            cx.spawn(async move |this, cx| {
                let (notice, in_home) = task.await;
                let _ = this.update(cx, |this, cx| {
                    let diag = this.fontconfig_diag.get_or_insert_with(Default::default);
                    if diag.apply_result(my_seq, key, notice, in_home) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.fontconfig_diag.as_ref().map_or((None, false), FontconfigDiagState::current)
    }

    pub(super) fn typography_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        let on = mandara_ui::plugins::typography::on_in(&cfg.plugins, cx);
        // Off, the page is the plugin's offer.
        let tabs = on.then(|| page_tabs::bar("typography-tabs", &TypographyTab::ALL, self.fonts.tab, p, |view: &mut Self, tab, _, _, cx| view.show_typography_tab(tab, cx), window, cx));
        let tabs = match tabs {
            Some(tabs) if self.fonts.tab == TypographyTab::Library => return self.font_library(cfg, tabs, window, cx),
            tabs => tabs,
        };
        let fonts = mandara_ui::fonts::fonts(cx);
        let weight = FontWeight(f32::from(cfg.typography.weight));
        let tiles = [
            (fonts.ui.clone(), t("Interface font"), LATIN_PAIR, LATIN_LINE, weight, false),
            (fonts.display.clone(), t("Display font"), LATIN_PAIR, LATIN_LINE, FontWeight::MEDIUM, false),
            (fonts.arabic.clone(), t("Arabic font"), ARABIC_PAIR, ARABIC_LINE, weight, true),
            (fonts.mono.clone(), t("Monospace font"), MONO_PAIR, MONO_LINE, FontWeight::NORMAL, false),
        ];
        let fit = grid::fit(self.page.column_w, SPECIMEN_GRID).balanced(tiles.len());
        let line = grouped::hairline(p);
        let cards = tiles.into_iter().map(|(family, role, pair, sample, weight, rtl)| {
            div()
                .flex_1()
                .h_full()
                .clipped_card_surface(grouped::radius(), Fill(p.surface_container, None), Vec::new(), p)
                .p(px(SPACE_18_PX))
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .child(
                    div()
                        .row()
                        .items_end()
                        .justify_between()
                        .gap(px(SPACE_10_PX))
                        .child(div().font_family(family.clone()).text_size(px(SPECIMEN_GLYPH_PX)).font_weight(weight).line_height(px(SPECIMEN_GLYPH_PX)).child(pair))
                        .child(div().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(role)),
                )
                .child(div().w_full().truncate().text_start().text_size(px(TEXT_15_PX)).font_weight(FontWeight::SEMIBOLD).child(family.clone()))
                .child(div().h(px(BORDER_1_PX)).w_full().bg(line))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_family(family)
                        .font_weight(weight)
                        .text_size(px(SPECIMEN_LINE_PX * cfg.typography.scale.clamp(SCALE_MIN, SCALE_MAX)))
                        .text_color(p.on_surface_variant.hsla())
                        .when(rtl, |el| el.text_right())
                        .when(!rtl, |el| el.text_start())
                        .child(SharedString::new_static(sample)),
                )
                .into_any_element()
        });
        // Straight under the page title: the families' own fold follows.
        let mut specimen = Some(fit.render(cards));
        let mut page = div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).children(tabs);
        for part in parts(on) {
            let el = match part {
                Part::Offer => Some(self.plugin_gate(mandara_ui::plugins::typography::ID, &TYPOGRAPHY_GATE, p, window, cx)),
                // Off: the fonts keep applying, so show them under the offer.
                Part::Specimen if !on => specimen.take().map(|s| {
                    grouped::section(grouped::header(t("In use"), Some(t("The shell keeps drawing with these while Typography is off.").into()), Vec::new(), p), s).into_any_element()
                }),
                Part::Specimen => specimen.take(),
                Part::Handoff => {
                    let (notice, in_home) = self.ensure_fontconfig_diag(cfg, cx);
                    self.fontconfig_notice_card(notice, in_home, cfg, p, cx)
                }
                Part::Settings => Some(self.rows(registry::in_section(Section::Typography), cfg, p, cx)),
            };
            page = page.children(el);
        }
        page.into_any_element()
    }

    fn fontconfig_notice_card(&mut self, notice: Option<FontconfigNotice>, in_home: bool, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if notice.is_none() && self.font_sync_message.is_none() && !self.font_sync_busy {
            return None;
        }
        let has_notice = notice.is_some();
        let mut children: Vec<AnyElement> = Vec::new();
        if let Some(notice) = notice {
            let (title, detail, action_key, can_elevate) = fontconfig_notice_copy(&notice, in_home)?;
            let action_label = if action_key.is_empty() { "" } else { t(action_key) };

            let action_btn = (can_elevate && !self.font_sync_busy).then(|| {
                let need = notice.need;
                let cfg_snapshot = cfg.clone();
                let ink = Ink { bg: Some(p.primary), hover: p.primary.mix(p.on_primary, ALPHA_8), outline: None };
                let id = gpui::ElementId::from("typography-fontconfig-admin");
                designed(div().id(id.clone()).h(px(DIM_32_PX)).px(px(SPACE_12_PX)).flex_none(), id, DIM_32_PX, false, ink, Some(p), |el| {
                    el.rounded(px(RADIUS_11_PX)).bg(p.primary.hsla()).hover(|s| s.opacity(ALPHA_90))
                })
                .row()
                .items_center()
                .gap(px(SPACE_7_PX))
                .cursor_pointer()
                .text_size(px(TEXT_12_5_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.on_primary.hsla())
                .child(div().child(action_label))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_fontconfig_admin(need, &cfg_snapshot, cx);
                }))
                .into_any_element()
            });

            children.push(
                div()
                    .w_full()
                    .row()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_12_PX))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .row()
                            .items_start()
                            .gap(px(SPACE_10_PX))
                            .child(div().pt(px(SPACE_3_PX)).child(icon("alert", ICON_16_PX, p.warning_amber)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .row()
                                    .flex_col()
                                    .gap(px(SPACE_4_PX))
                                    .child(div().text_size(px(TEXT_13_5_PX)).font_weight(FontWeight::SEMIBOLD).text_color(p.on_surface.hsla()).child(title))
                                    .child(div().text_size(px(TEXT_12_PX)).line_height(px(LEADING_16_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(detail))),
                            ),
                    )
                    .when_some(action_btn, |el, btn| el.child(btn))
                    .into_any_element(),
            );
        }

        if let Some((ok, msg)) = &self.font_sync_message {
            let color = if *ok { p.success_emerald } else { p.urgent_coral };
            let glyph = if self.font_sync_busy {
                "timer"
            } else if *ok {
                "check"
            } else {
                "alert"
            };
            children.push(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(icon(glyph, ICON_14_PX, if self.font_sync_busy { p.on_surface_variant } else { color }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(TEXT_12_PX))
                            .text_color(if self.font_sync_busy { p.on_surface_variant.hsla() } else { color.hsla() })
                            .child(msg.clone()),
                    )
                    .into_any_element(),
            );
        }

        let card_fill = if has_notice { p.warning_amber.with_alpha(ALPHA_10) } else { p.surface_container };
        Some(
            div()
                .w_full()
                .clipped_card_surface(grouped::radius(), Fill(card_fill, None), Vec::new(), p)
                .p(px(SPACE_14_PX))
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .children(children)
                .into_any_element(),
        )
    }

    fn run_fontconfig_admin(&mut self, need: FontconfigNeed, cfg: &ShellConfig, cx: &mut Context<Self>) {
        if self.font_sync_busy {
            return;
        }
        self.font_sync_busy = true;
        self.font_sync_message = Some((true, admin_run::waiting_message()));
        let env = ApplyEnv::current();
        let config_dir = env.config.as_os_str().to_owned();
        let families = Families::from_typography(&cfg.typography);
        let submitted_families = families.clone();
        let args: Vec<OsString> = match need {
            FontconfigNeed::Apply => {
                let mut v: Vec<OsString> = vec![
                    "fonts-admin".into(),
                    "apply".into(),
                    "--ui".into(),
                    families.ui.into(),
                    "--display".into(),
                    families.display.into(),
                    "--arabic".into(),
                    families.arabic.into(),
                    "--mono".into(),
                    families.mono.into(),
                ];
                for fallback in families.fallback {
                    v.push("--fallback".into());
                    v.push(fallback.into());
                }
                v.push("--config-dir".into());
                v.push(config_dir);
                v
            }
            FontconfigNeed::Restore => ["fonts-admin".into(), "restore".into(), "--config-dir".into(), config_dir].into_iter().collect(),
        };
        let ipc = cx.try_global::<crate::perf::ShellIpc>().cloned();
        let admin_task = cx.background_executor().spawn(async move { admin_run::as_root(args) });
        cx.spawn(async move |this, cx| {
            let admin_res = admin_task.await;
            if let Err(err) = admin_res {
                let _ = this.update(cx, |this, cx| {
                    this.font_sync_busy = false;
                    let (ok, msg, _) = format_admin_outcome(need, Err(err));
                    this.font_sync_message = Some((ok, msg));
                    cx.notify();
                });
                return;
            }
            let plan = this
                .update(cx, |_, cx| {
                    let live_cfg = super::config(cx).read(cx).snapshot();
                    (admin_followup_plan(need, &submitted_families, &live_cfg), live_cfg)
                })
                .ok();
            let Some((plan, live_cfg)) = plan else { return };
            match plan {
                AdminFollowupPlan::SettingsChanged => {
                    let _ = this.update(cx, |this, cx| {
                        this.font_sync_busy = false;
                        this.fontconfig_diag.get_or_insert_with(Default::default).reset_cache();
                        let msg = match need {
                            FontconfigNeed::Apply => t("Fontconfig aliases were updated, but font settings changed during authorization. Review the banner above to finish syncing."),
                            FontconfigNeed::Restore => t("Fontconfig was restored to its previous state, but font settings changed during authorization. Review the banner above to finish syncing."),
                        };
                        this.font_sync_message = Some((false, msg.to_string()));
                        cx.notify();
                    });
                }
                AdminFollowupPlan::ReconcileLive => {
                    let followup = cx
                        .background_executor()
                        .spawn(async move { font_sync::reconcile(&live_cfg, &env, &FontGsettingsCommand).map(|_| ()) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.font_sync_busy = false;
                        let (ok, msg, notify_shell) = format_admin_outcome(need, Ok(followup));
                        if notify_shell {
                            this.fontconfig_diag.get_or_insert_with(Default::default).reset_cache();
                            if let Some(ipc) = ipc {
                                ipc.fire(vec!["fonts".into(), "sync".into()]);
                            }
                        }
                        this.font_sync_message = Some((ok, msg));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }
}

/// The page's parts, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// The plugin's offer, while it is off.
    Offer,
    /// The four families in their own faces.
    Specimen,
    /// Fontconfig's permission card, when it needs one, and the outcome
    /// of the last authorization.
    Handoff,
    /// The settings, while the plugin is on.
    Settings,
}

/// With Typography off the settings wait behind its offer, but the
/// Fontconfig handoff stays: `fonts sync` is core, runs with the plugin
/// off, and its error sends you to this page to grant permission.
fn parts(on: bool) -> &'static [Part] {
    if on { &[Part::Specimen, Part::Handoff, Part::Settings] } else { &[Part::Offer, Part::Handoff, Part::Specimen] }
}

/// The specimen line follows the text scale within its setting's range.
const SCALE_MIN: f32 = 0.75;
const SCALE_MAX: f32 = 1.5;

const TYPOGRAPHY_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        mandara_i18n::tk("Lets you choose the interface, display, Arabic and monospace fonts, their size and weight"),
        mandara_i18n::tk("Syncs your fonts to GTK, Qt and fontconfig when System font sync is on"),
        mandara_i18n::tk("Installs more fonts for you, from open libraries or your own files"),
    ],
    wont: &[mandara_i18n::tk("Change the fonts in use when you switch it off"), mandara_i18n::tk("Remove fonts you installed when you switch it off")],
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Another tab or a hidden window lets go of the library, its pictures
    /// and its preview thread; only names stay.
    #[cfg(target_os = "linux")]
    #[test]
    fn hiding_the_library_releases_all_of_it() {
        use font_library::tests;
        let _turn = tests::previews_turn();
        tests::in_app(async |dir, cx| {
            let library = tests::loaded(tests::one_family(dir.path(), "127.0.0.1:9", 4), &cx).await;
            let weak = library.downgrade();
            let picture = cx.update(|cx| library.update(cx, |library, cx| library.show_first(cx)));
            tests::until(&cx, "the preview thread", |_| tests::preview_threads() == 1).await;
            let mut tabs = Tabs { tab: TypographyTab::Library, library: Some(library), kept: Kept::default() };
            cx.update(|cx| tabs.hide_library(cx));
            assert!(tabs.library.is_none());
            tests::until(&cx, "the library to go", |_| weak.upgrade().is_none() && picture.upgrade().is_none() && tests::preview_threads() == 0).await;
        });
    }

    /// Hiding Studio's window is enough: nothing has to draw for the
    /// library to go, and what was typed waits for its return.
    #[test]
    fn a_hidden_window_lets_go_of_the_library() {
        use font_library::tests;
        use gpui::AppContext as _;
        struct Bare;
        impl gpui::Render for Bare {
            fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
                gpui::Empty
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut cx = gpui::TestAppContext::single();
        cx.update(|cx| mandara_ui::init_state(mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap(), cx));
        let window = cx.add_window(|_, _| Bare);
        let kept = Kept::typed("https://fonts.example/");
        let view = window
            .update(&mut cx, |_, window, cx| {
                cx.new(|cx| {
                    crate::follow_visibility(window, cx);
                    let mut view = StudioView::new(cx);
                    let env = tests::one_family(dir.path(), "127.0.0.1:9", 4);
                    view.fonts = Tabs { tab: TypographyTab::Library, library: Some(cx.new(|cx| FontLibrary::new(env, kept.clone(), cx))), kept: Kept::default() };
                    view
                })
            })
            .unwrap();
        cx.run_until_parked();
        let library = view.read_with(&cx, |view, _| view.fonts.library.as_ref().unwrap().downgrade());
        cx.simulate_window_visibility_change(window.into(), gpui::WindowVisibility::Hidden);
        cx.run_until_parked();
        assert!(library.upgrade().is_none());
        view.read_with(&cx, |view, _| {
            assert!(view.fonts.library.is_none() && view.fonts.tab == TypographyTab::Library);
            assert_eq!(view.fonts.kept, kept);
        });
    }

    /// `fonts sync` keeps working with Typography off and, when Fontconfig
    /// is owned by root, sends you to Studio → Typography to authorize it:
    /// the page must still offer that there.
    #[test]
    fn the_fontconfig_handoff_stays_while_typography_is_off() {
        assert!(parts(false).contains(&Part::Handoff));
        assert!(parts(true).contains(&Part::Handoff));
        assert!(!parts(false).contains(&Part::Settings), "the settings wait behind the offer");
        assert_eq!(parts(false)[0], Part::Offer);
        assert!(!parts(true).contains(&Part::Offer));
        let notice = FontconfigNotice { access: FontconfigAccess::OwnedByRoot { path: "/home/u/.config/fontconfig".into() }, need: FontconfigNeed::Apply };
        assert!(fontconfig_notice_copy(&notice, true).is_some_and(|(_, _, action, can)| can && !action.is_empty()), "with a button to grant it");
        let restore = FontconfigNotice { need: FontconfigNeed::Restore, ..notice };
        assert!(fontconfig_notice_copy(&restore, true).is_some_and(|(_, _, action, can)| can && !action.is_empty()));
    }

    #[test]
    fn fontconfig_diag_state_discards_stale_results() {
        let cfg = ShellConfig::default();
        let k1 = FontconfigDiagKey::from_cfg(&cfg, 1);
        let k2 = FontconfigDiagKey::from_cfg(&cfg, 2);
        let mut st = FontconfigDiagState { seq: 2, ..Default::default() };
        let stale = FontconfigNotice { access: FontconfigAccess::OwnedByRoot { path: "/tmp/fc".into() }, need: FontconfigNeed::Apply };
        assert!(!st.apply_result(1, k1, Some(stale), true), "stale seq 1 must be ignored");
        assert!(st.current().0.is_none());

        let fresh = FontconfigNotice { access: FontconfigAccess::OwnedByRoot { path: "/tmp/fc".into() }, need: FontconfigNeed::Restore };
        assert!(st.apply_result(2, k2, Some(fresh.clone()), true));
        assert_eq!(st.current(), (Some(fresh), true));
    }

    #[test]
    fn outside_home_config_disables_elevation_button_and_gives_manual_guidance() {
        let notice = FontconfigNotice { access: FontconfigAccess::OwnedByRoot { path: "/opt/cfg/fontconfig".into() }, need: FontconfigNeed::Apply };
        let (_, _, key_in, can_in) = fontconfig_notice_copy(&notice, true).unwrap();
        assert!(can_in && !key_in.is_empty());

        let (_, detail_out, key_out, can_out) = fontconfig_notice_copy(&notice, false).unwrap();
        assert!(!can_out && key_out.is_empty());
        assert!(detail_out.contains("outside your home"));

        let restore_out = FontconfigNotice { access: FontconfigAccess::OwnedByRoot { path: "/opt/cfg/fontconfig".into() }, need: FontconfigNeed::Restore };
        let (_, restore_detail, restore_key, restore_can) = fontconfig_notice_copy(&restore_out, false).unwrap();
        assert!(!restore_can && restore_key.is_empty());
        assert!(restore_detail.contains("Adjust permissions") && !restore_detail.contains("Remove it manually"));

        let custom = FontconfigNotice { access: FontconfigAccess::PreservedCustom { path: "/home/u/.config/fontconfig/conf.d/50-mandara-fonts.conf".into() }, need: FontconfigNeed::Apply };
        let (_, custom_detail, custom_key, custom_can) = fontconfig_notice_copy(&custom, true).unwrap();
        assert!(!custom_can && custom_key.is_empty());
        assert!(custom_detail.contains("Move or rename"));
    }

    #[test]
    fn admin_outcome_separates_host_success_from_follow_up_sync_errors() {
        let (ok1, msg1, notify1) = format_admin_outcome(FontconfigNeed::Apply, Ok(Ok(())));
        assert!(ok1 && notify1 && msg1.contains("Fontconfig aliases"));

        let (ok2, msg2, notify2) = format_admin_outcome(FontconfigNeed::Apply, Ok(Err("gtk readonly".into())));
        assert!(!ok2 && notify2 && msg2.contains("Fontconfig aliases") && msg2.contains("gtk readonly"));

        let (ok3, msg3, notify3) = format_admin_outcome(FontconfigNeed::Restore, Err("auth cancelled".into()));
        assert!(!ok3 && !notify3 && msg3.contains("auth cancelled"));

        let (ok4, msg4, notify4) = format_admin_outcome(FontconfigNeed::Restore, Ok(Ok(())));
        assert!(ok4 && notify4 && msg4.contains("previous state"));

        let (ok5, msg5, notify5) = format_admin_outcome(FontconfigNeed::Restore, Ok(Err("gtk err".into())));
        assert!(!ok5 && notify5 && msg5.contains("previous state") && msg5.contains("gtk err"));
    }

    #[test]
    fn admin_followup_plan_detects_settings_changed_during_authorization() {
        let mut cfg = ShellConfig::default();
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = true;
        let submitted = Families::from_typography(&cfg.typography);

        assert_eq!(admin_followup_plan(FontconfigNeed::Apply, &submitted, &cfg), AdminFollowupPlan::ReconcileLive);

        // Changing unrelated target still reconciles live config.
        cfg.typography.sync.gtk = true;
        assert_eq!(admin_followup_plan(FontconfigNeed::Apply, &submitted, &cfg), AdminFollowupPlan::ReconcileLive);

        // Changing font families or disabling fontconfig during Apply invalidates follow-up.
        let mut changed_family = cfg.clone();
        changed_family.typography.ui_font = "Cairo".into();
        assert_eq!(admin_followup_plan(FontconfigNeed::Apply, &submitted, &changed_family), AdminFollowupPlan::SettingsChanged);

        cfg.typography.sync.enabled = false;
        assert_eq!(admin_followup_plan(FontconfigNeed::Apply, &submitted, &cfg), AdminFollowupPlan::SettingsChanged);
        assert_eq!(admin_followup_plan(FontconfigNeed::Restore, &submitted, &cfg), AdminFollowupPlan::ReconcileLive);

        // Re-enabling fontconfig during Restore invalidates follow-up.
        cfg.typography.sync.enabled = true;
        assert_eq!(admin_followup_plan(FontconfigNeed::Restore, &submitted, &cfg), AdminFollowupPlan::SettingsChanged);
    }
}
