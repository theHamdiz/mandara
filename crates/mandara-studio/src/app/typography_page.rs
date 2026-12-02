//! Studio → Typography: a live specimen of the four families (each drawn
//! in its own face, at the chosen weight and scale) over the settings.

use std::ffi::OsString;

use gpui::{AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::font_sync::{self, ApplyEnv, Families, FontGsettingsCommand, FontconfigAccess, FontconfigNeed, FontconfigNotice};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::buttons::{Ink, designed};
use mandara_ui::components::surfaces::{CardSurface as _, Fill};

use super::{StudioView, admin_run, grid, grouped, icon};
use crate::registry::{self, Section};
use crate::tokens::*;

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

impl StudioView {
    pub(super) fn typography_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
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
                        .when(rtl, |el| el.text_end())
                        .when(!rtl, |el| el.text_start())
                        .child(SharedString::new_static(sample)),
                )
                .into_any_element()
        });
        // Straight under the page title: the families' own fold follows.
        let specimen = fit.render(cards);
        let rows = self.rows(registry::in_section(Section::Typography), cfg, p, cx);
        let notice = font_sync::fontconfig_action_needed(cfg, &ApplyEnv::current());
        let banner = self.fontconfig_notice_card(notice, cfg, p, cx);
        div()
            .row()
            .flex_col()
            .gap(px(GROUP_SECTION_GAP_PX))
            .child(specimen)
            .when_some(banner, |el, card| el.child(card))
            .child(rows)
            .into_any_element()
    }

    fn fontconfig_notice_card(&mut self, notice: Option<FontconfigNotice>, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if notice.is_none() && self.font_sync_message.is_none() && !self.font_sync_busy {
            return None;
        }
        let has_notice = notice.is_some();
        let mut children: Vec<AnyElement> = Vec::new();
        if let Some(notice) = notice {
            let (title, detail, action_label, can_elevate) = match (&notice.access, notice.need) {
                (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Apply) => (
                    t("Fontconfig folder is owned by root").to_string(),
                    tf(
                        "{path} is owned by root, so automatic font sync cannot write its drop-in there. Approve once to install Mandara's aliases in ~/.config/fontconfig/conf.d without touching your fonts.conf.",
                        &[("path", &path.display().to_string())],
                    ),
                    t("Grant & apply"),
                    true,
                ),
                (FontconfigAccess::OwnedByRoot { path }, FontconfigNeed::Restore) => (
                    t("Fontconfig drop-in is owned by root").to_string(),
                    tf(
                        "{path} is owned by root, so automatic sync cannot remove Mandara's drop-in there. Approve once to remove it cleanly.",
                        &[("path", &path.display().to_string())],
                    ),
                    t("Remove drop-in"),
                    true,
                ),
                (FontconfigAccess::NotWritable { path, reason }, FontconfigNeed::Apply) => (
                    t("Fontconfig folder isn't writable").to_string(),
                    tf("Couldn't write Mandara's fontconfig drop-in at {path} ({reason}).", &[("path", &path.display().to_string()), ("reason", reason)]),
                    "",
                    false,
                ),
                (FontconfigAccess::NotWritable { path, reason }, FontconfigNeed::Restore) => (
                    t("Fontconfig drop-in isn't writable").to_string(),
                    tf("Couldn't remove Mandara's fontconfig drop-in at {path} ({reason}).", &[("path", &path.display().to_string()), ("reason", reason)]),
                    "",
                    false,
                ),
                (FontconfigAccess::Writable, _) => return None,
            };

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
        let args: Vec<OsString> = match need {
            FontconfigNeed::Apply => [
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
                "--config-dir".into(),
                config_dir,
            ]
            .into_iter()
            .collect(),
            FontconfigNeed::Restore => ["fonts-admin".into(), "restore".into(), "--config-dir".into(), config_dir].into_iter().collect(),
        };
        let cfg_clone = cfg.clone();
        let ipc = cx.try_global::<crate::perf::ShellIpc>().cloned();
        let task = cx.background_executor().spawn(async move {
            admin_run::as_root(args)?;
            font_sync::reconcile(&cfg_clone, &env, &FontGsettingsCommand)?;
            Ok::<(), String>(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.font_sync_busy = false;
                this.font_sync_message = Some(match result {
                    Ok(()) => {
                        if let Some(ipc) = ipc {
                            ipc.fire(vec!["fonts".into(), "sync".into()]);
                        }
                        let msg = match need {
                            FontconfigNeed::Apply => t("Done. Fontconfig aliases are in place."),
                            FontconfigNeed::Restore => t("Done. Mandara's fontconfig drop-in was removed."),
                        };
                        (true, msg.to_string())
                    }
                    Err(err) => (false, err),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The specimen line follows the text scale within its setting's range.
const SCALE_MIN: f32 = 0.75;
const SCALE_MAX: f32 = 1.5;
