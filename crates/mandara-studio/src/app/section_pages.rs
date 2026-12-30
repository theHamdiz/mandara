//! What the tabbed settings pages (Dock, Launcher, Window Switcher,
//! Notifications, On-Screen Displays) share: their tab bar, a tab's settings
//! and the "Try it" row; plus the On-Screen Displays page, which needs
//! nothing else.

use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px};
use mandara_config::ShellConfig;
use mandara_i18n::tr;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;

use super::StudioView;
use super::compositor_page::button;
use crate::registry::section_tabs::{self, SectionTab};
use crate::registry::{self, Control, Section, Setting, alert_settings::TRY};
use crate::tokens::*;

/// The settings of `tab`, group by group in the tab's order.
pub(super) fn settings_of(tab: &'static SectionTab) -> impl Iterator<Item = &'static Setting> {
    tab.groups.iter().flat_map(move |group| registry::in_section(tab.section).filter(move |s| s.group == *group))
}

impl StudioView {
    /// Opens the page of `tab` on it, from the top.
    pub fn show_section_tab(&mut self, tab: &'static SectionTab, cx: &mut Context<Self>) {
        self.show(tab.section, cx);
        if self.section_tab != Some(tab) {
            self.section_tab = Some(tab);
            self.content_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// The tab of `section` on screen: the chosen one, else its first.
    pub(super) fn section_tab_of(&self, section: Section) -> &'static SectionTab {
        self.section_tab.filter(|t| t.section == section).unwrap_or(&section_tabs::of(section)[0])
    }

    /// A tabbed page: its tab bar over the tab's content.
    pub(super) fn section_page(&mut self, id: &'static str, tab: &'static SectionTab, body: Vec<AnyElement>, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tabs: Vec<&'static SectionTab> = section_tabs::of(tab.section).iter().collect();
        let bar = super::page_tabs::bar(id, &tabs, tab, p, |view: &mut Self, tab, _, _, cx| view.show_section_tab(tab, cx), window, cx);
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_22_PX))
            .child(bar)
            .child(div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).children(body))
            .into_any_element()
    }

    /// The settings of `tab` as its groups, open and in order.
    pub(super) fn tab_rows(&mut self, tab: &'static SectionTab, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        self.rows(settings_of(tab), cfg, p, cx)
    }

    /// One row with a button per sample this page can show.
    pub(super) fn try_row(&mut self, section: Section, glyph: &'static str, caption: Option<&'static str>, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = super::grouped::row(Some(glyph), tr(TRY)).caption(caption.unwrap_or_default()).wrap();
        for s in registry::in_section(section).filter(|s| s.group == TRY) {
            let Control::Command { args, .. } = s.control else { continue };
            let sample = button(format!("try{}", s.path), "play", tr(s.label), false, p);
            row = row.trailing(super::keyboard::key_target(sample, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| super::launcher_page::shell_ipc(cx, args))));
        }
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        super::grouped::group(vec![row.render(self.stack_rows, mono, p)], true, p).into_any_element()
    }

    /// Studio → On-Screen Displays.
    pub(super) fn osd_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.section_tab_of(Section::Osd);
        let sample = self.try_row(Section::Osd, "eye", None, p, cx);
        let rows = self.tab_rows(tab, cfg, p, cx);
        self.section_page("osd-tabs", tab, vec![sample, rows], p, window, cx)
    }
}
