//! Studio editors for the bar shortcuts menu, per-item capsules, and
//! hover menus or the sidebar on screen edges.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId, EdgeMenu, EdgeOpen, EdgeSide, ranges};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::compositor_page::{button, heading};
use mandara_config::desktop_menu::CustomError;
use crate::tokens::*;

const BAR_LABEL: &str = "bar-menu-custom-label";
const BAR_COMMAND: &str = "bar-menu-custom-command";

thread_local! {
    /// Validation text for a custom-action form, keyed by that form's label field.
    static FORM_ERROR: std::cell::RefCell<Option<(String, &'static str)>> =
        const { std::cell::RefCell::new(None) };
}

fn custom_error(e: CustomError) -> &'static str {
    match e {
        CustomError::NoLabel => t("Give the item a name"),
        CustomError::LongLabel => t("The name is too long"),
        CustomError::NoCommand => t("Type the program to run"),
        CustomError::TooManyArgs => t("The command has too many arguments"),
        CustomError::LongArg => t("An argument is too long"),
        CustomError::Nul => t("The command holds a character no program accepts"),
        CustomError::Unclosed => t("A quote isn't closed"),
    }
}

/// A bar button that keyboard users can reach.
pub(super) fn menu_button(
    id: impl Into<SharedString>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    filled: bool,
    p: &MandaraPalette,
) -> gpui::Stateful<gpui::Div> {
    super::super::keyboard::key_target(button(id, icon_name, label, filled, p), p)
}
fn item_label(item: &BarMenuItem) -> String {
    if !item.label.trim().is_empty() {
        return item.label.trim().to_string();
    }
    if !item.profile.is_empty() {
        return item.profile.clone();
    }
    match item.id {
        BarMenuItemId::MainMenu => t("Main menu").into(),
        BarMenuItemId::Studio => t("Mandara Studio").into(),
        BarMenuItemId::Launcher => t("Launcher").into(),
        BarMenuItemId::Screenshot => t("Screenshot").into(),
        BarMenuItemId::Clipboard => t("Clipboard").into(),
        BarMenuItemId::Wallpaper => t("Wallpaper").into(),
        BarMenuItemId::NextWallpaper => t("Next wallpaper").into(),
        BarMenuItemId::Profiles => t("Profiles").into(),
        BarMenuItemId::Custom | BarMenuItemId::Unknown => t("Action").into(),
    }
}

/// First screen edge that does not already have a hover menu. Left is
/// last so a new menu does not cover the sidebar reveal.
fn free_edge(menus: &[EdgeMenu]) -> EdgeSide {
    [
        EdgeSide::Top,
        EdgeSide::Right,
        EdgeSide::Bottom,
        EdgeSide::Left,
    ]
    .into_iter()
    .find(|edge| menus.iter().all(|menu| menu.edge != *edge))
    .unwrap_or(EdgeSide::Top)
}

fn edge_name(edge: EdgeSide) -> &'static str {
    match edge {
        EdgeSide::Left => tk("Left"),
        EdgeSide::Right => tk("Right"),
        EdgeSide::Top => tk("Top"),
        EdgeSide::Bottom => tk("Bottom"),
    }
}

/// Edits the bar selected on the Bars page, not always the primary bar.
fn edit_selected_bar(
    c: &mut ShellConfig,
    edit: impl FnOnce(&mut mandara_config::schema::BarConfig),
) {
    super::super::designer::with_selected_bar(c, |c| edit(c.bar_mut()));
}

fn open_name(open: EdgeOpen) -> &'static str {
    match open {
        EdgeOpen::Menu => tk("Shortcuts menu"),
        EdgeOpen::Sidebar => tk("Sidebar"),
    }
}

impl StudioView {
    pub(super) fn bar_menu_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = cfg.bar_menu.items();
        let list = item_rows(
            "bar-menu",
            &items,
            p,
            cx,
            |c, i, up| {
                c.bar_menu.move_item(i, up);
            },
            |c, i, on| c.bar_menu.set_enabled(i, on),
            |c, i| c.bar_menu.remove_custom(i),
        );
        let placed: Vec<String> = cfg
            .bar()
            .left
            .iter()
            .chain(cfg.bar().center.iter())
            .chain(cfg.bar().right.iter())
            .cloned()
            .collect();
        let mut caps = div().row().flex_col().gap(px(SPACE_6_PX));
        for id in placed {
            let on = cfg.bar().item_capsule.iter().any(|c| c == &id);
            let id_click = id.clone();
            caps = caps.child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(div().flex_1().child(id.clone()))
                    .child(
                        super::super::keyboard::switch(
                            SharedString::from(format!("bar-capsule-{id}")),
                            id.clone(),
                            on,
                            p,
                        )
                        .on_click(cx.listener(
                            move |_, _: &ClickEvent, _, cx| {
                                let id = id_click.clone();
                                update_config(cx, move |c| {
                                    edit_selected_bar(c, |bar| {
                                        if let Some(at) =
                                            bar.item_capsule.iter().position(|x| x == &id)
                                        {
                                            bar.item_capsule.remove(at);
                                        } else {
                                            bar.item_capsule.push(id);
                                        }
                                    });
                                });
                            },
                        )),
                    ),
            );
        }
        let saved = mandara_config::profiles::list();
        let mut profiles = div().row().flex_wrap().gap(px(SPACE_6_PX));
        for profile in saved {
            let name = profile.name.clone();
            let already = items.iter().any(|i| i.profile.eq_ignore_ascii_case(&name));
            profiles = profiles.child(
                menu_button(
                    SharedString::from(format!("bar-menu-profile-{name}")),
                    "layers",
                    name.clone(),
                    !already,
                    p,
                )
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    let name = name.clone();
                    update_config(cx, move |c| c.bar_menu.add_profile(&name));
                })),
            );
        }
        let using_menu = cfg.bar().right_click == mandara_config::surfaces::BarRightClick::Menu;
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(heading(t("Shortcuts menu"), t("What a right-click opens when Bars → Right-click is Shortcuts menu. Turn rows off, reorder them, add a saved profile, or add a program."), p))
            .when(!using_menu, |el| {
                el.child(
                    menu_button(
                        "bar-menu-use-right-click",
                        "menu",
                        t("Use the shortcuts menu on right-click"),
                        true,
                        p,
                    )
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        update_config(cx, |c| {
                            edit_selected_bar(c, |bar| {
                                bar.right_click = mandara_config::surfaces::BarRightClick::Menu;
                            });
                        });
                    })),
                )
            })
            .child(list)
            .child(custom_form(BAR_LABEL, BAR_COMMAND, "bar-menu-add", items.iter().filter(|i| i.id == BarMenuItemId::Custom).count() < ranges::MAX_CUSTOM, p, cx, |c, item| c.bar_menu.add_custom(item)))
            .child(heading(t("A saved profile"), t("Adds a row that applies that profile."), p))
            .child(profiles)
            .child(heading(t("Capsule on one item"), t("A capsule under just these bar items, without turning capsules on for the whole group."), p))
            .child(caps)
            .into_any_element()
    }

    pub(super) fn edge_menu_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menus = cfg.edges.menus.clone();
        let mut list = div().row().flex_col().gap(px(SPACE_12_PX));
        for (i, menu) in menus.iter().enumerate() {
            let on = menu.enabled;
            let edge = menu.edge;
            let open = menu.open;
            let items = menu.as_bar_menu().items();
            let mut block = div()
                .p(px(SPACE_10_PX))
                .rounded(px(RADIUS_12_PX))
                .bg(p.surface_container_high.with_alpha(ALPHA_50).hsla())
                .row()
                .flex_col()
                .gap(px(SPACE_8_PX))
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .child(div().flex_1().child(format!(
                            "{} · {}",
                            t(edge_name(edge)),
                            t(open_name(open))
                        )))
                        .child(
                            menu_button(
                                SharedString::from(format!("edge-menu-{i}-side")),
                                "arrow-right",
                                t("Next edge"),
                                false,
                                p,
                            )
                            .on_click(cx.listener(
                                move |_, _: &ClickEvent, _, cx| {
                                    update_config(cx, move |c| {
                                        let taken: Vec<EdgeSide> = c
                                            .edges
                                            .menus
                                            .iter()
                                            .enumerate()
                                            .filter(|(at, _)| *at != i)
                                            .map(|(_, menu)| menu.edge)
                                            .collect();
                                        if let Some(m) = c.edges.menus.get_mut(i) {
                                            for _ in 0..4 {
                                                m.edge = match m.edge {
                                                    EdgeSide::Left => EdgeSide::Right,
                                                    EdgeSide::Right => EdgeSide::Top,
                                                    EdgeSide::Top => EdgeSide::Bottom,
                                                    EdgeSide::Bottom => EdgeSide::Left,
                                                };
                                                if !taken.contains(&m.edge) {
                                                    break;
                                                }
                                            }
                                        }
                                    });
                                },
                            )),
                        )
                        .child(
                            menu_button(
                                SharedString::from(format!("edge-menu-{i}-open")),
                                "layers",
                                t(open_name(open)),
                                false,
                                p,
                            )
                            .on_click(cx.listener(
                                move |_, _: &ClickEvent, _, cx| {
                                    update_config(cx, move |c| {
                                        if let Some(m) = c.edges.menus.get_mut(i) {
                                            m.open = match m.open {
                                                EdgeOpen::Menu => EdgeOpen::Sidebar,
                                                EdgeOpen::Sidebar => EdgeOpen::Menu,
                                            };
                                        }
                                    });
                                },
                            )),
                        )
                        .child(
                            super::super::keyboard::switch(
                                SharedString::from(format!("edge-menu-{i}-on")),
                                t(edge_name(edge)),
                                on,
                                p,
                            )
                            .on_click(cx.listener(
                                move |_, _: &ClickEvent, _, cx| {
                                    update_config(cx, move |c| {
                                        if let Some(m) = c.edges.menus.get_mut(i) {
                                            m.enabled = !on;
                                        }
                                    });
                                },
                            )),
                        )
                        .child(
                            menu_button(
                                SharedString::from(format!("edge-menu-{i}-del")),
                                "trash",
                                t("Remove"),
                                false,
                                p,
                            )
                            .on_click(cx.listener(
                                move |_, _: &ClickEvent, _, cx| {
                                    update_config(cx, move |c| {
                                        if i < c.edges.menus.len() {
                                            c.edges.menus.remove(i);
                                        }
                                    });
                                },
                            )),
                        ),
                );
            if open == EdgeOpen::Menu {
                block = block.child(item_rows(
                    &format!("edge-menu-{i}"),
                    &items,
                    p,
                    cx,
                    move |c, at, up| {
                        if let Some(m) = c.edges.menus.get_mut(i) {
                            let mut bar = m.as_bar_menu();
                            bar.move_item(at, up);
                            m.set_items(bar);
                        }
                    },
                    move |c, at, on| {
                        if let Some(m) = c.edges.menus.get_mut(i) {
                            let mut bar = m.as_bar_menu();
                            bar.set_enabled(at, on);
                            m.set_items(bar);
                        }
                    },
                    move |c, at| {
                        if let Some(m) = c.edges.menus.get_mut(i) {
                            let mut bar = m.as_bar_menu();
                            bar.remove_custom(at);
                            m.set_items(bar);
                        }
                    },
                ));
                block = block.child(custom_form(
                    &format!("edge-menu-{}-label", edge_name(edge)),
                    &format!("edge-menu-{}-command", edge_name(edge)),
                    &format!("edge-menu-{}-add", edge_name(edge)),
                    items
                        .iter()
                        .filter(|it| it.id == BarMenuItemId::Custom)
                        .count()
                        < ranges::MAX_CUSTOM,
                    p,
                    cx,
                    move |c, item| {
                        if let Some(m) = c.edges.menus.get_mut(i) {
                            let mut bar = m.as_bar_menu();
                            bar.add_custom(item);
                            m.set_items(bar);
                        }
                    },
                ));
            }
            list = list.child(block);
        }
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(heading(t("Hover menus"), t("Rest the pointer on a screen edge to open a shortcuts menu or the sidebar. Each shortcuts menu has its own items."), p))
            .child(list)
            .child(menu_button("edge-menu-add", "plus", t("Add a hover menu"), menus.len() < ranges::MAX_EDGE_MENUS, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                update_config(cx, |c| {
                    if c.edges.menus.len() < ranges::MAX_EDGE_MENUS {
                        c.edges.menus.push(EdgeMenu {
                            edge: free_edge(&c.edges.menus),
                            ..EdgeMenu::default()
                        });
                    }
                });
            })))
            .into_any_element()
    }
}

fn item_rows(
    prefix: &str,
    items: &[BarMenuItem],
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    move_item: impl Fn(&mut ShellConfig, usize, bool) + Copy + 'static,
    set_enabled: impl Fn(&mut ShellConfig, usize, bool) + Copy + 'static,
    remove: impl Fn(&mut ShellConfig, usize) + Copy + 'static,
) -> AnyElement {
    let n = items.len();
    let mut list = div().row().flex_col().gap(px(SPACE_6_PX));
    for (i, item) in items.iter().enumerate() {
        let on = item.enabled;
        let label = item_label(item);
        let detail = (item.id == BarMenuItemId::Custom).then(|| item.command_line());
        list = list.child(
            div()
                .p(px(SPACE_8_PX))
                .rounded(px(RADIUS_12_PX))
                .bg(p.surface_container_high.with_alpha(ALPHA_50).hsla())
                .row()
                .items_center()
                .gap(px(SPACE_8_PX))
                .child(
                    menu_button(
                        SharedString::from(format!("{prefix}-{i}-up")),
                        "arrow-up",
                        t("Up"),
                        i > 0,
                        p,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| move_item(c, i, true));
                    })),
                )
                .child(
                    menu_button(
                        SharedString::from(format!("{prefix}-{i}-down")),
                        "arrow-down",
                        t("Down"),
                        i + 1 < n,
                        p,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| move_item(c, i, false));
                    })),
                )
                .child(
                    div()
                        .flex_1()
                        .child(label.clone())
                        .when_some(detail, |el, line| el.child(div().child(line))),
                )
                .child(
                    super::super::keyboard::switch(
                        SharedString::from(format!("{prefix}-{i}-on")),
                        label,
                        on,
                        p,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| set_enabled(c, i, !on));
                    })),
                )
                .when(
                    item.id == BarMenuItemId::Custom
                        || (item.id == BarMenuItemId::Profiles && !item.profile.is_empty()),
                    |el| {
                    el.child(
                        menu_button(
                            SharedString::from(format!("{prefix}-{i}-del")),
                            "trash",
                            t("Remove"),
                            false,
                            p,
                        )
                        .on_click(cx.listener(
                            move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, move |c| remove(c, i));
                            },
                        )),
                    )
                }),
        );
    }
    list.into_any_element()
}

pub(super) fn custom_form(
    label_id: &str,
    command_id: &str,
    add_id: &str,
    room: bool,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    add: impl Fn(&mut ShellConfig, BarMenuItem) + Copy + 'static,
) -> AnyElement {
    let name = super::super::form::input(label_id, t("Name, e.g. Files"), false, cx);
    let command = super::super::form::input(
        command_id,
        t("Program and arguments, e.g. nautilus --new-window"),
        false,
        cx,
    );
    let add_id = SharedString::from(add_id.to_string());
    let label_id = label_id.to_string();
    let command_id = command_id.to_string();
    div()
        .row()
        .flex_col()
        .gap(px(SPACE_8_PX))
        .child(name)
        .child(command)
        .child(
            menu_button(add_id, "plus", t("Add a custom action"), room, p).on_click({
                let label_id = label_id.clone();
                let command_id = command_id.clone();
                cx.listener(move |_, _: &ClickEvent, _, cx| {
                    if !room {
                        return;
                    }
                    let label = super::super::form::value(&label_id, cx);
                    let line = super::super::form::value(&command_id, cx);
                    match BarMenuItem::custom(&label, "package", &line) {
                        Ok(item) => {
                            FORM_ERROR.with(|slot| *slot.borrow_mut() = None);
                            update_config(cx, move |c| add(c, item));
                            super::super::form::clear(&label_id, cx);
                            super::super::form::clear(&command_id, cx);
                        }
                        Err(error) => {
                            let text = custom_error(error);
                            FORM_ERROR.with(|slot| {
                                *slot.borrow_mut() = Some((label_id.clone(), text));
                            });
                            cx.notify();
                        }
                    }
                })
            }),
        )
        .when_some(
            FORM_ERROR.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .filter(|(id, _)| *id == label_id)
                    .map(|(_, text)| *text)
            }),
            |el, text| {
                el.child(
                    div()
                        .text_size(px(TEXT_12_PX))
                        .text_color(p.urgent_coral.hsla())
                        .child(text),
                )
            },
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_and_right_click_edits_follow_the_selected_bar() {
        let mut cfg = ShellConfig::default();
        let extra = cfg
            .bars
            .add(mandara_config::schema::BarConfig::default(), None)
            .expect("a second bar");
        super::super::super::designer::set_selected_bar(Some(extra.clone()));
        edit_selected_bar(&mut cfg, |bar| {
            bar.item_capsule.push("clock".into());
            bar.right_click = mandara_config::surfaces::BarRightClick::Menu;
        });
        super::super::super::designer::set_selected_bar(None);
        let edited = cfg.bars.bars.get(&extra).expect("the selected bar");
        assert_eq!(edited.item_capsule, ["clock"]);
        assert_eq!(
            edited.right_click,
            mandara_config::surfaces::BarRightClick::Menu
        );
        let primary = cfg.bars.primary().expect("the primary bar");
        assert!(primary.item_capsule.is_empty());
        assert_eq!(
            primary.right_click,
            mandara_config::surfaces::BarRightClick::MainMenu
        );
    }

    #[test]
    fn edge_menu_items_round_trip_through_the_bar_menu() {
        let mut menu = EdgeMenu::default();
        let mut bar = menu.as_bar_menu();
        bar.add_profile("Night");
        menu.set_items(bar);
        assert!(menu.items.iter().any(|i| i.profile == "Night"));
    }
}
