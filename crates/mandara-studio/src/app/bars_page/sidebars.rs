//! Studio → Bars → Sidebars: what each side edge holds, then what is there.
//! A side bar is a slim bar of items, like the top bar standing on its side;
//! the sidebar is the slide-out panel of tabs and cards. The picker at the
//! top gives each edge one of them or nothing
//! ([`mandara_config::side_edges`] keeps the rules). Under it is one of the
//! two at a time: what it holds, or its settings, so nothing else is built.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px, relative,
};
use mandara_config::side_edges::{EdgeBlock, EdgeUse};
use mandara_config::{BarPosition, ShellConfig};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk, tr};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::choice::{ChoiceItem, Room, SETTING_CHOICE, segmented};
use super::super::compositor_page::{button, card, heading};
use crate::registry::bars::{BarsTab, SidebarsPart};
use crate::registry::{self, Section, Setting};
use crate::tokens::*;

/// Switches the picker stands for; the sections leave them out.
const EDGE_PATHS: [&str; 5] = [
    "/side_bars/enabled",
    "/side_bars/left/enabled",
    "/side_bars/right/enabled",
    "/sidebar/enabled",
    "/sidebar/side",
];

/// Height of an option's little screen.
const PREVIEW_H_PX: f32 = DIM_56_PX;
/// The drawn main bar's thickness, the side bar's width and the panel's
/// share of the screen in the previews.
const PREVIEW_BAR_PX: f32 = DIM_5_PX;
const PREVIEW_SIDE_BAR_PX: f32 = DIM_6_PX;
const PREVIEW_PANEL_SHARE: f32 = 0.42;
/// Space round the drawn pieces inside a preview.
const PREVIEW_INSET_PX: f32 = SPACE_4_PX;
const PREVIEW_GAP_PX: f32 = SPACE_3_PX;
/// An option that can't be chosen right now.
const BLOCKED_ALPHA: f32 = ALPHA_45;

/// The sidebar's look the power dock (attachment, margin, corners,
/// opacity) and the cards in panels (radius, padding) share, so it stays
/// while the sidebar is off.
const SHARED_LOOK: [&str; 6] = [
    "/sidebar/look/attach",
    "/sidebar/look/margin",
    "/sidebar/look/radius",
    "/sidebar/look/opacity",
    "/sidebar/look/card_radius",
    "/sidebar/look/card_padding",
];

/// The settings shown in `part` under `cfg`: the edge switches stay with
/// the picker, a side bar's own settings show while it does, and with the
/// sidebar off only the look others share remains.
fn shows(setting: &Setting, part: SidebarsPart, cfg: &ShellConfig) -> bool {
    let path = setting.path;
    if BarsTab::for_path(path) != Some(BarsTab::Sidebars)
        || SidebarsPart::for_path(path) != Some(part)
        || EDGE_PATHS.contains(&path)
    {
        return false;
    }
    match part {
        SidebarsPart::SideBar => {
            let left = path.starts_with("/side_bars/left/");
            let right = path.starts_with("/side_bars/right/");
            (!left || cfg.side_bar_on(false))
                && (!right || cfg.side_bar_on(true))
                && (cfg.side_bar_on(false) || cfg.side_bar_on(true))
        }
        SidebarsPart::Panel => cfg.sidebar_active() || SHARED_LOOK.contains(&path),
    }
}

/// What the tab shows under the picker.
#[derive(Default)]
pub struct SidebarsView {
    /// The side bars or the sidebar; `None` until one is picked: whichever
    /// an edge holds.
    part: Option<SidebarsPart>,
    /// Its settings instead of what it holds.
    settings: bool,
}

impl StudioView {
    /// Opens Bars → Sidebars on `part` (`mandara studio
    /// bars/sidebars/<side-bar|sidebar>`, and the former tabs' routes).
    pub fn show_sidebars_part(&mut self, part: SidebarsPart, cx: &mut Context<Self>) {
        self.show_bars_tab(BarsTab::Sidebars, cx);
        self.sidebars = SidebarsView { part: Some(part), settings: false };
        cx.notify();
    }

    /// The whole tab: the picker, then the side bars or the sidebar, one at
    /// a time, and of it what it holds or its settings.
    pub(super) fn sidebars_tab(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side_bars = cfg.side_bar_on(false) || cfg.side_bar_on(true);
        let part = self.sidebars.part.unwrap_or(if side_bars && !cfg.sidebar_active() { SidebarsPart::SideBar } else { SidebarsPart::Panel });
        let held = match part {
            SidebarsPart::SideBar => side_bars,
            SidebarsPart::Panel => cfg.sidebar_active(),
        };
        let settings = !held || self.sidebars.settings;
        let picker = self.edge_picker(cfg, p, cx);
        let choices = self.sidebars_choices(part, held, settings, p, cx);
        let body = if settings {
            let rows = held || part == SidebarsPart::Panel;
            let rows = rows.then(|| self.rows(registry::in_section(Section::Bars).filter(|s| shows(s, part, cfg)), cfg, p, cx));
            let why = (!held).then(|| match part {
                SidebarsPart::SideBar => t("No edge holds a regular sidebar. Choose Regular sidebar for an edge above to set one up."),
                SidebarsPart::Panel => t("No edge holds the widget sidebar. The settings below also shape the power dock and the cards in panels."),
            });
            div().row().flex_col().gap(px(SPACE_14_PX)).children(why.map(|why| note("info", why, p))).children(rows).into_any_element()
        } else {
            match part {
                SidebarsPart::SideBar => self.side_bars_designer(cfg, p, window, cx),
                SidebarsPart::Panel => self.sidebar_tabs_editor(cfg, p, window, cx),
            }
        };
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_22_PX))
            .child(picker)
            .child(div().row().flex_col().gap(px(SPACE_16_PX)).child(choices).child(body))
            .into_any_element()
    }

    /// Which of the two, and what it holds or its settings.
    fn sidebars_choices(&mut self, part: SidebarsPart, held: bool, settings: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let room = Room::beside(self.page.column_w);
        let parts = [(SidebarsPart::Panel, t("Widget sidebar")), (SidebarsPart::SideBar, t("Regular sidebar"))].map(|(to, label)| {
            ChoiceItem::new(("sidebars-part", to as usize), label, to == part, cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.sidebars.part = Some(to);
                cx.notify();
            }))
        });
        let holds = match part {
            SidebarsPart::Panel => t("Tabs and widgets"),
            SidebarsPart::SideBar => t("Items"),
        };
        let views = held.then(|| {
            let items = [(false, holds), (true, t("Settings"))].map(|(to, label)| {
                ChoiceItem::new(("sidebars-view", usize::from(to)), label, to == settings, cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.sidebars.settings = to;
                    cx.notify();
                }))
            });
            segmented(room, &SETTING_CHOICE, items.into(), p)
        });
        div()
            .row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(SPACE_12_PX))
            .child(segmented(room, &SETTING_CHOICE, parts.into(), p))
            .children(views)
            .into_any_element()
    }

    /// What each edge holds: three illustrated choices per edge, with the
    /// reason beside any that can't be taken.
    fn edge_picker(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edges = div()
            .ltr_row()
            .when(self.stack_rows, |el| el.flex_col())
            .gap(px(SPACE_14_PX))
            .child(self.edge_column(false, cfg, p, cx))
            .child(self.edge_column(true, cfg, p, cx));
        let dock = cfg.sidebar_active().then(|| {
            note(
                "info",
                t("The power dock opens from the edge opposite the sidebar."),
                p,
            )
        });
        card(p)
            .child(heading(t("What each edge holds"), t("The widget sidebar is the panel that slides out with tabs and widgets. A regular sidebar is a slim bar of items, like the top bar standing on its side. Each edge holds one of them, or nothing."), p))
            .child(edges)
            .children(dock)
            .into_any_element()
    }

    /// One edge: its title, the three choices and any note.
    fn edge_column(
        &mut self,
        right: bool,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = cfg.edge_use(right);
        let options: Vec<AnyElement> = EdgeUse::ALL
            .into_iter()
            .map(|choice| option(right, choice, current, cfg, p))
            .collect();
        let mut notes: Vec<AnyElement> = Vec::new();
        if let Some(style) = cfg.edge_rail(right) {
            let name = super::super::designer::preset_name(style)
                .map_or_else(|| style.id().to_string(), tr);
            let text = tf(
                "This regular sidebar is the rail of the {preset} preset. It changes with the preset.",
                &[("preset", &name)],
            );
            notes.push(self.note_with_link(
                if right {
                    "edge-rail-right"
                } else {
                    "edge-rail-left"
                },
                text,
                t("Bar presets").into(),
                BarsTab::Presets,
                p,
                cx,
            ));
        } else if cfg.edge_allows(right, EdgeUse::SideBar) == Err(EdgeBlock::BarHere) {
            let text = t(
                "The bar itself stands on this edge, so a regular sidebar can't. The widget sidebar slides out beside it.",
            );
            notes.push(self.note_with_link(
                if right {
                    "edge-bar-right"
                } else {
                    "edge-bar-left"
                },
                text.into(),
                t("Bar position").into(),
                BarsTab::Layout,
                p,
                cx,
            ));
        }
        if current == EdgeUse::Sidebar && cfg.sidebar.side == mandara_config::SidebarSide::Auto {
            notes.push(note(
                "globe",
                t("Placed by the interface language: left, or right for right-to-left languages."),
                p,
            ));
        }
        div()
            .flex_1()
            .min_w(px(0.0))
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary.hsla())
                    .child(if right {
                        t("Right edge")
                    } else {
                        t("Left edge")
                    }),
            )
            .child(div().ltr_row().gap(px(SPACE_8_PX)).children(options))
            .children(notes)
            .into_any_element()
    }

    /// A note with a button that opens the tab of Bars that has the control.
    fn note_with_link(
        &mut self,
        id: &'static str,
        text: String,
        action: SharedString,
        tab: BarsTab,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .flex_1()
                    .min_w(px(DIM_150_PX))
                    .child(note("sidebar", text, p)),
            )
            .child(button(id, "window", action, false, p).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.show_bars_tab(tab, cx)),
            ))
            .into_any_element()
    }
}

/// One choice for an edge: a little screen showing it, its name and a
/// line. The current choice is outlined; a blocked one is dimmed and
/// does nothing (the note under the edge says why).
fn option(
    right: bool,
    choice: EdgeUse,
    current: EdgeUse,
    cfg: &ShellConfig,
    p: &MandaraPalette,
) -> AnyElement {
    let on = choice == current;
    let blocked = !on && cfg.edge_allows(right, choice).is_err();
    let blurb = match choice {
        EdgeUse::Nothing => tk("Leave the edge free"),
        EdgeUse::SideBar => tk("A slim bar of items"),
        EdgeUse::Sidebar if !on && cfg.sidebar_active() => tk("Moves here from the other edge"),
        EdgeUse::Sidebar => tk("Slides out with tabs and cards"),
    };
    let name = match choice {
        EdgeUse::Nothing => tk("Nothing"),
        EdgeUse::SideBar => tk("Regular sidebar"),
        EdgeUse::Sidebar => tk("Widget sidebar"),
    };
    div()
        .id((
            "edge-option",
            usize::from(right) * EdgeUse::ALL.len() + choice as usize,
        ))
        .flex_1()
        .min_w(px(0.0))
        .rounded(px(RADIUS_14_PX))
        .p(px(SPACE_8_PX))
        .row()
        .flex_col()
        .gap(px(SPACE_6_PX))
        .bg(if on {
            p.primary.with_alpha(ALPHA_12).hsla()
        } else {
            p.surface_container_high.hsla()
        })
        .border_2()
        .border_color(if on {
            p.primary.hsla()
        } else {
            gpui::transparent_black()
        })
        .when(blocked, |el| el.opacity(BLOCKED_ALPHA))
        .when(!on && !blocked, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
                .on_click(move |_: &ClickEvent, _, cx| {
                    update_config(cx, |c| {
                        // Refused only if the config changed meanwhile; then
                        // nothing changes.
                        let _ = c.set_edge_use(right, choice);
                    });
                })
        })
        .child(preview(right, choice, cfg.bar().position, p))
        .child(
            div()
                .text_size(px(TEXT_12_5_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .child(mandara_ui::bidi::paragraph(tr(name))),
        )
        .child(
            div()
                .text_size(px(TEXT_11_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(mandara_ui::bidi::paragraph(tr(blurb))),
        )
        .into_any_element()
}

/// A little screen with the main bar where it stands and the choice drawn
/// on its edge (physical sides: never mirrored).
fn preview(right: bool, choice: EdgeUse, bar: BarPosition, p: &MandaraPalette) -> AnyElement {
    let inset = px(PREVIEW_INSET_PX);
    let piece = p.surface_container_high.hsla();
    let accent = p.primary.with_alpha(ALPHA_75).hsla();
    let dot = || {
        div()
            .flex_none()
            .size(px(DIM_5_PX))
            .rounded_full()
            .bg(accent)
    };
    let line = |w: f32| {
        div()
            .h(px(DIM_5_PX))
            .w(relative(w))
            .rounded_full()
            .bg(p.on_surface.with_alpha(ALPHA_12).hsla())
    };
    // The free area: inside the inset, clear of the main bar.
    let beside_bar = |edge: BarPosition| {
        PREVIEW_INSET_PX
            + if bar == edge {
                PREVIEW_BAR_PX + PREVIEW_GAP_PX
            } else {
                0.0
            }
    };
    let (top, bottom) = (
        px(beside_bar(BarPosition::Top)),
        px(beside_bar(BarPosition::Bottom)),
    );
    let (left, far) = (
        beside_bar(BarPosition::Left),
        beside_bar(BarPosition::Right),
    );
    let (near, other) = if right { (far, left) } else { (left, far) };
    let at_edge = |el: Div| {
        if right {
            el.right(px(near))
        } else {
            el.left(px(near))
        }
    };
    let main_bar = {
        let el = div().absolute().rounded_full().bg(piece);
        match bar {
            BarPosition::Top => el.top(inset).left(inset).right(inset).h(px(PREVIEW_BAR_PX)),
            BarPosition::Bottom => el
                .bottom(inset)
                .left(inset)
                .right(inset)
                .h(px(PREVIEW_BAR_PX)),
            BarPosition::Left => el
                .left(inset)
                .top(inset)
                .bottom(inset)
                .w(px(PREVIEW_BAR_PX)),
            BarPosition::Right => el
                .right(inset)
                .top(inset)
                .bottom(inset)
                .w(px(PREVIEW_BAR_PX)),
        }
    };
    // A window filling the free space beside a side bar.
    let window_near = near
        + if choice == EdgeUse::SideBar {
            PREVIEW_SIDE_BAR_PX + PREVIEW_GAP_PX
        } else {
            0.0
        };
    let window = {
        let el = div()
            .absolute()
            .top(top)
            .bottom(bottom)
            .rounded(px(RADIUS_4_PX))
            .bg(p.on_surface.with_alpha(ALPHA_6).hsla());
        if right {
            el.left(px(other)).right(px(window_near))
        } else {
            el.right(px(other)).left(px(window_near))
        }
    };
    let held = match choice {
        EdgeUse::Nothing => None,
        EdgeUse::SideBar => Some(
            at_edge(
                div()
                    .absolute()
                    .top(top)
                    .bottom(bottom)
                    .w(px(PREVIEW_SIDE_BAR_PX)),
            )
            .rounded_full()
            .bg(piece)
            .py(px(PREVIEW_GAP_PX))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(dot())
            .child(dot())
            .child(dot()),
        ),
        EdgeUse::Sidebar => Some(
            at_edge(
                div()
                    .absolute()
                    .top(top)
                    .bottom(bottom)
                    .w(relative(PREVIEW_PANEL_SHARE)),
            )
            .rounded(px(RADIUS_5_PX))
            .bg(piece)
            .shadow_sm()
            .p(px(PREVIEW_GAP_PX))
            .flex()
            .flex_col()
            .gap(px(PREVIEW_GAP_PX))
            .child(
                div()
                    .flex()
                    .gap(px(PREVIEW_GAP_PX))
                    .child(dot())
                    .child(dot())
                    .child(dot()),
            )
            .child(line(1.0))
            .child(line(0.7)),
        ),
    };
    div()
        .relative()
        .h(px(PREVIEW_H_PX))
        .w_full()
        .rounded(px(RADIUS_8_PX))
        .overflow_hidden()
        .bg(mandara_ui::glass::recess(p.surface_base, p).hsla())
        .child(window)
        .child(main_bar)
        .children(held)
        .into_any_element()
}

/// A short explanation with an icon.
fn note(glyph: &'static str, text: impl Into<SharedString>, p: &MandaraPalette) -> AnyElement {
    div()
        .row()
        .items_start()
        .gap(px(SPACE_8_PX))
        .text_size(px(TEXT_11_5_PX))
        .line_height(px(LEADING_16_PX))
        .text_color(p.on_surface_variant.hsla())
        .child(
            div()
                .pt(px(SPACE_3_PX / 2.0))
                .child(icon(glyph, ICON_13_PX, p.on_surface_variant)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(mandara_ui::bidi::paragraph(text.into())),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::SidebarSide;

    fn shown(part: SidebarsPart, cfg: &ShellConfig) -> Vec<&'static str> {
        registry::in_section(Section::Bars)
            .filter(|s| shows(s, part, cfg))
            .map(|s| s.path)
            .collect()
    }

    #[test]
    fn each_section_shows_only_what_applies_to_the_choice() {
        let mut cfg = ShellConfig::default();
        cfg.sidebar.side = SidebarSide::Right;
        // Nothing on either edge: no side bar settings, only the look the
        // power dock shares.
        cfg.set_edge_use(true, EdgeUse::Nothing).unwrap();
        assert!(shown(SidebarsPart::SideBar, &cfg).is_empty());
        let panel = shown(SidebarsPart::Panel, &cfg);
        assert_eq!(panel.len(), SHARED_LOOK.len(), "{panel:?}");
        assert!(panel.iter().all(|p| SHARED_LOOK.contains(p)), "{panel:?}");

        // A side bar on the left: its own settings and the shared ones, not
        // the right one's.
        cfg.set_edge_use(false, EdgeUse::SideBar).unwrap();
        let side = shown(SidebarsPart::SideBar, &cfg);
        assert!(side.contains(&"/side_bars/left/pinned") && side.contains(&"/side_bars/width"));
        assert!(
            !side.iter().any(|p| p.starts_with("/side_bars/right/")),
            "{side:?}"
        );
        assert!(
            side.iter().all(|p| !EDGE_PATHS.contains(p)),
            "the picker owns the switches"
        );

        // The sidebar on the right: its tabs, behaviour and look.
        cfg.set_edge_use(true, EdgeUse::Sidebar).unwrap();
        let panel = shown(SidebarsPart::Panel, &cfg);
        assert!(
            panel.contains(&"/sidebar/mode")
                && panel.contains(&"/sidebar/width")
                && panel.contains(&"/sidebar/look/radius")
        );
        assert!(!panel.contains(&"/sidebar/enabled") && !panel.contains(&"/sidebar/side"));
        assert!(
            !panel.contains(&"/sidebar/hover_reveal"),
            "hover stays on Edges & corners"
        );
        assert!(
            !shown(SidebarsPart::SideBar, &cfg)
                .iter()
                .any(|p| p.starts_with("/side_bars/right/"))
        );
    }

    #[test]
    fn every_sidebars_setting_shows_somewhere_once_both_are_chosen() {
        // A side bar on the left and the sidebar on the right, then the
        // other way round: between them every setting has its place.
        let mut cfg = ShellConfig::default();
        cfg.set_edge_use(false, EdgeUse::SideBar).unwrap();
        cfg.set_edge_use(true, EdgeUse::Sidebar).unwrap();
        let mut mirrored = ShellConfig::default();
        mirrored.set_edge_use(false, EdgeUse::Sidebar).unwrap();
        mirrored.set_edge_use(true, EdgeUse::SideBar).unwrap();
        for s in registry::in_section(Section::Bars).filter(|s| {
            BarsTab::for_path(s.path) == Some(BarsTab::Sidebars) && !EDGE_PATHS.contains(&s.path)
        }) {
            let seen = SidebarsPart::ALL
                .into_iter()
                .any(|part| shows(s, part, &cfg) || shows(s, part, &mirrored));
            assert!(seen, "{} is never shown", s.path);
        }
    }
}
