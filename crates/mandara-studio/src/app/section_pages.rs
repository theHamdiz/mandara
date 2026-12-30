//! What the tabbed settings pages (the Desktop and System groups) share:
//! their tab bar, a tab's settings and the "Try it" row; plus the On-Screen
//! Displays page, which needs nothing else.
//!
//! A page builds the open tab only, and what it reads or listens to is
//! asked for by that tab ([`StudioView::watching`]).

use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px};
use mandara_config::ShellConfig;
use mandara_i18n::tr;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;

use super::StudioView;
use super::compositor_page::button;
use super::page_tabs::TabCount;
use crate::registry::section_tabs::{self, SectionTab};
use crate::registry::{self, Control, Section, Setting, alert_settings::TRY};
use crate::tokens::*;

/// The settings of `tab`, group by group in the tab's order.
pub(super) fn settings_of(tab: &'static SectionTab) -> impl Iterator<Item = &'static Setting> {
    tab.groups.iter().flat_map(move |group| registry::in_section(tab.section).filter(move |s| s.group == *group))
}

/// Room for a page's tabs without an allocation.
pub(super) const MAX_TABS: usize = 8;

/// How many things the person added on a tab, straight from the config:
/// no tab is loaded to be counted. Nothing while there are none.
fn count(tab: &SectionTab, cfg: &ShellConfig) -> Option<TabCount> {
    let n = match (tab.section, tab.slug) {
        (Section::Dock, "folders") => cfg.dock.stacks.len(),
        (Section::Notifications, "rules") => cfg.notifications.rules.len(),
        (Section::Compositor, "rules") => cfg.compositor.window_rules.len(),
        (Section::Power, "hooks") => cfg.hooks.rules.len(),
        _ => 0,
    };
    (n > 0).then_some(TabCount::of(n))
}

impl StudioView {
    /// Opens the page of `tab` on it, from the top.
    pub fn show_section_tab(&mut self, tab: &'static SectionTab, cx: &mut Context<Self>) {
        // Another tab of the page keeps the bar its display choices are for.
        let bar = self.displays_bar.take().filter(|_| self.section == tab.section);
        self.show(tab.section, cx);
        self.displays_bar = bar;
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

    /// The window was shown or hidden.
    pub(crate) fn on_screen(&mut self, visible: bool) {
        self.on_screen = visible;
    }

    /// Whether one of `slugs`' tabs of `section` is being looked at: what a
    /// page keeps up to date stops as soon as this is false (another tab or
    /// page, search results, a hidden window).
    pub(super) fn watching(&self, section: Section, slugs: &[&str]) -> bool {
        self.on_screen && self.section == section && self.query.is_empty() && self.plugin_page.is_none() && slugs.contains(&self.section_tab_of(section).slug)
    }

    /// A tabbed page: its tab bar over the tab's content.
    pub(super) fn section_page(&mut self, id: &'static str, tab: &'static SectionTab, body: Vec<AnyElement>, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tabs: smallvec::SmallVec<[&'static SectionTab; MAX_TABS]> = section_tabs::of(tab.section).iter().collect();
        self.section_page_of(id, &tabs, tab, body, p, window, cx)
    }

    /// [`Self::section_page`] with only `tabs` of the page's tabs, where some
    /// don't apply right now.
    pub(super) fn section_page_of(&mut self, id: &'static str, tabs: &[&'static SectionTab], tab: &'static SectionTab, body: Vec<AnyElement>, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        let bar = super::page_tabs::bar_with_counts(id, tabs, tab, |tab| count(tab, &cfg), p, |view: &mut Self, tab, _, _, cx| view.show_section_tab(tab, cx), window, cx);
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

    /// Studio → Date & Time: the clock, the calendar, and where you are with
    /// its weather.
    pub(super) fn date_time_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.section_tab_of(Section::DateTime);
        let mut body: Vec<AnyElement> = Vec::with_capacity(2);
        if !super::date_time_on(cfg, cx) {
            // Off, the Date, time & location plugin's offer comes first and
            // only the rows other features own stay below.
            body.push(self.plugin_gate(mandara_ui::plugins::date_time::ID, &super::DATE_TIME_GATE, p, window, cx));
        } else if tab.slug == "clock" {
            // The system clock: time zone, network time and the mismatch
            // warning (time_card.rs).
            body.push(super::time_card::element(cx));
        }
        body.push(self.tab_rows(tab, cfg, p, cx));
        self.section_page("date-time-tabs", tab, body, p, window, cx)
    }
}
