//! Studio editors for the bar shortcuts menu, per-item capsules, and
//! hover menus or the sidebar on screen edges.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId, EdgeMenu, EdgeOpen, EdgeSide, ranges};
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::components::notice::{Level, notice};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::apps_page::icon_button;
use super::super::compositor_page::{button, chip, heading};
use super::super::grouped;
use mandara_config::desktop_menu::CustomError;
use crate::tokens::*;

/// A control with nothing to do right now.
const OFF_ALPHA: f32 = ALPHA_35;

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
pub(super) fn item_label(item: &BarMenuItem) -> String {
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
        EdgeOpen::Sidebar => tk("Widget sidebar"),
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
        let mut rows = item_rows(
            "bar-menu",
            &items,
            false,
            self.stack_rows,
            p,
            cx,
            |c, i, up| {
                c.bar_menu.move_item(i, up);
            },
            |c, i, on| c.bar_menu.set_enabled(i, on),
            |c, i| c.bar_menu.remove_custom(i),
        );
        rows.extend(self.profile_row(&items, p, cx));
        rows.push(custom_form(BAR_LABEL, BAR_COMMAND, "bar-menu-add", room(&items), self.stack_rows, p, cx, |c, item| c.bar_menu.add_custom(item)));
        let opens = if let Some(why) = crate::registry::surface_settings::locked("/bar/right_click", cfg) {
            // Clicks on the empty bar pass through to the windows below.
            grouped::status(t(why), p.on_surface_variant, p)
        } else if cfg.bar().right_click == mandara_config::surfaces::BarRightClick::Menu {
            grouped::status(t("Opens on right-click"), p.success_emerald, p)
        } else {
            menu_button("bar-menu-use-right-click", "pointer", t("Open on right-click"), false, p)
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    update_config(cx, |c| {
                        edit_selected_bar(c, |bar| {
                            bar.right_click = mandara_config::surfaces::BarRightClick::Menu;
                        });
                    });
                }))
                .into_any_element()
        };
        let menu = grouped::section(
            grouped::header(t("Shortcuts menu"), Some(t("What the menu offers, top to bottom. Add your own programs at the end.").into()), vec![opens], p),
            grouped::group(rows, true, p),
        );
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_26_PX))
            .child(menu)
            .children(item_capsules(cfg, p, cx))
            .into_any_element()
    }

    /// The saved profiles the menu doesn't have yet, to add with a click.
    fn profile_row(&mut self, items: &[BarMenuItem], p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing: Vec<String> = mandara_config::profiles::list()
            .into_iter()
            .map(|profile| profile.name)
            .filter(|name| !items.iter().any(|i| i.profile.eq_ignore_ascii_case(name)))
            .collect();
        if missing.is_empty() {
            return None;
        }
        let row = missing.into_iter().fold(grouped::row(Some("layers"), t("A saved profile")).caption(t("Adds a row that applies that profile.")), |row, name| {
            row.trailing(
                menu_button(SharedString::from(format!("bar-menu-profile-{name}")), "plus", name.clone(), false, p)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        let name = name.clone();
                        update_config(cx, move |c| c.bar_menu.add_profile(&name));
                    })),
            )
        });
        Some(row.render(true, SharedString::default(), p))
    }

    pub(super) fn edge_menu_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menus = cfg.edges.menus.clone();
        let mut list = div().row().flex_col().gap(px(SPACE_22_PX));
        for (i, menu) in menus.iter().enumerate() {
            let on = menu.enabled;
            let edge = menu.edge;
            let open = menu.open;
            let items = menu.as_bar_menu().items();
            let name: SharedString = t(edge_name(edge)).into();
            let controls = vec![
                menu_button(SharedString::from(format!("edge-menu-{i}-side")), "arrow-right", t("Next edge"), false, p)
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
                            ))
                    .into_any_element(),
                menu_button(SharedString::from(format!("edge-menu-{i}-open")), "layers", t(open_name(open)), false, p)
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
                            ))
                    .into_any_element(),
                small_button(format!("edge-menu-{i}-del"), "trash", t("Remove"), true, true, p)
                    .on_click(cx.listener(
                move |_, _: &ClickEvent, _, cx| {
                    update_config(cx, move |c| {
                        if i < c.edges.menus.len() {
                            c.edges.menus.remove(i);
                        }
                    });
                },
                            ))
                    .into_any_element(),
                super::super::keyboard::switch(SharedString::from(format!("edge-menu-{i}-on")), name.clone(), on, p)
                    .on_click(cx.listener(
                move |_, _: &ClickEvent, _, cx| {
                    update_config(cx, move |c| {
                        if let Some(m) = c.edges.menus.get_mut(i) {
                            m.enabled = !on;
                        }
                    });
                },
                            ))
                    .into_any_element(),
            ];
            let head = grouped::header(name, Some(t(open_name(open)).into()), controls, p);
            let block = if open == EdgeOpen::Menu {
                let mut rows = item_rows(
                    &format!("edge-menu-{i}"),
                    &items,
                    false,
                    self.stack_rows,
                    p,
                    cx,
                    move |c, at, up| edit_edge_menu(c, i, |bar| {
                        bar.move_item(at, up);
                    }),
                    move |c, at, on| edit_edge_menu(c, i, |bar| bar.set_enabled(at, on)),
                    move |c, at| edit_edge_menu(c, i, |bar| bar.remove_custom(at)),
                );
                rows.push(custom_form(
                    &format!("edge-menu-{}-label", edge_name(edge)),
                    &format!("edge-menu-{}-command", edge_name(edge)),
                    &format!("edge-menu-{}-add", edge_name(edge)),
                    room(&items),
                    self.stack_rows,
                    p,
                    cx,
                    move |c, item| edit_edge_menu(c, i, |bar| bar.add_custom(item)),
                ));
                grouped::section(head, grouped::group(rows, true, p)).into_any_element()
            } else {
                head
            };
            list = list.child(block);
        }
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(heading(t("Hover menus"), t("Rest the pointer on a screen edge to open a shortcuts menu or the sidebar. Each shortcuts menu has its own items."), p))
            .child(list)
            .child(div().row().child(menu_button("edge-menu-add", "plus", t("Add a hover menu"), false, p)
                .when(menus.len() >= ranges::MAX_EDGE_MENUS, |el| el.opacity(OFF_ALPHA)).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                update_config(cx, |c| {
                    if c.edges.menus.len() < ranges::MAX_EDGE_MENUS {
                        c.edges.menus.push(EdgeMenu {
                            edge: free_edge(&c.edges.menus),
                            ..EdgeMenu::default()
                        });
                    }
                });
            }))))
            .into_any_element()
    }
}

/// Edits the items of the hover menu at `i`.
fn edit_edge_menu(c: &mut ShellConfig, i: usize, edit: impl FnOnce(&mut mandara_config::bar_menu::BarMenuConfig)) {
    if let Some(menu) = c.edges.menus.get_mut(i) {
        let mut bar = menu.as_bar_menu();
        edit(&mut bar);
        menu.set_items(bar);
    }
}

/// Whether a menu takes another program of your own.
pub(super) fn room(items: &[BarMenuItem]) -> bool {
    items.iter().filter(|i| i.id == BarMenuItemId::Custom).count() < ranges::MAX_CUSTOM
}

/// A bare icon button, dimmed and still while it has nothing to do.
pub(super) fn small_button(id: String, glyph: &'static str, hint: &'static str, danger: bool, on: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    super::super::keyboard::key_target(icon_button(id.into(), glyph, hint, danger, p), p)
        .role(gpui::Role::Button)
        .aria_label(hint)
        .when(!on, |el| el.opacity(OFF_ALPHA).cursor_default())
}

/// The bar's items, each a chip that is on while it has its own capsule.
fn item_capsules(cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<StudioView>) -> Option<AnyElement> {
    let bar = cfg.bar();
    let chips: Vec<AnyElement> = [&bar.left, &bar.center, &bar.right]
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(n, id)| {
            let on = bar.item_capsule.contains(id);
            let name = cx.global::<mandara_plugins::PluginRegistry>().manifest(id).map_or_else(|| id.clone(), |m| m.display_name().to_string());
            let id = id.clone();
            super::super::keyboard::switch_role(super::super::keyboard::key_target(chip(format!("bar-capsule-{n}"), name.clone(), on, p), p), name, on)
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    let id = id.clone();
                    update_config(cx, move |c| {
                        edit_selected_bar(c, |bar| {
                            if let Some(at) = bar.item_capsule.iter().position(|x| *x == id) {
                                bar.item_capsule.remove(at);
                            } else {
                                bar.item_capsule.push(id);
                            }
                        });
                    });
                }))
                .into_any_element()
        })
        .collect();
    if chips.is_empty() {
        return None;
    }
    let body = div().px(px(GROUP_ROW_PAD_X_PX)).py(px(SPACE_14_PX)).row().flex_wrap().gap(px(SPACE_8_PX)).children(chips);
    Some(
        grouped::section(
            grouped::header(t("Capsule on one item"), Some(t("A capsule under just these bar items, without turning capsules on for the whole group.").into()), Vec::new(), p),
            grouped::group(vec![body.into_any_element()], false, p),
        )
        .into_any_element(),
    )
}

/// A menu's items as rows of a group: move, remove (your own) and switch.
pub(super) fn item_rows(
    prefix: &str,
    items: &[BarMenuItem],
    // Every row was added by hand, built-in ones too: it can go.
    all_yours: bool,
    stack: bool,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    move_item: impl Fn(&mut ShellConfig, usize, bool) + Copy + 'static,
    set_enabled: impl Fn(&mut ShellConfig, usize, bool) + Copy + 'static,
    remove: impl Fn(&mut ShellConfig, usize) + Copy + 'static,
) -> Vec<AnyElement> {
    let last = items.len().saturating_sub(1);
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let on = item.enabled;
            let label = item_label(item);
            let own = all_yours || item.id == BarMenuItemId::Custom || (item.id == BarMenuItemId::Profiles && !item.profile.is_empty());
            let mut row = grouped::row(Some(mandara_ui::bar_menu::glyph(item)), label.clone());
            if item.id == BarMenuItemId::Custom {
                row = row.caption(mandara_ui::bidi::ltr_isolate(&item.command_line()));
            }
            if own {
                row = row.trailing(
                    small_button(format!("{prefix}-{i}-del"), "trash", t("Remove"), true, true, p)
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| update_config(cx, move |c| remove(c, i)))),
                );
            }
            for (id, glyph, hint, up, can) in [("up", "arrow-up", t("Move up"), true, i > 0), ("down", "arrow-down", t("Move down"), false, i < last)] {
                row = row.trailing(
                    small_button(format!("{prefix}-{i}-{id}"), glyph, hint, false, can, p)
                        .when(can, |el| el.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| update_config(cx, move |c| move_item(c, i, up))))),
                );
            }
            row.trailing(
                super::super::keyboard::switch(SharedString::from(format!("{prefix}-{i}-on")), label, on, p)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| update_config(cx, move |c| set_enabled(c, i, !on)))),
            )
            .render(stack, SharedString::default(), p)
        })
        .collect()
}

/// The last row of a menu's group: a name, a program and Add.
pub(super) fn custom_form(
    label_id: &str,
    command_id: &str,
    add_id: &str,
    room: bool,
    stack: bool,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    add: impl Fn(&mut ShellConfig, BarMenuItem) + Copy + 'static,
) -> AnyElement {
    let name = super::super::form::input(label_id, t("Name, e.g. Files"), false, cx);
    let command = super::super::form::input(command_id, t("Program and arguments, e.g. nautilus --new-window"), false, cx);
    let error = FORM_ERROR.with(|slot| slot.borrow().as_ref().filter(|(id, _)| id == label_id).map(|(_, text)| *text));
    let (label_id, command_id) = (label_id.to_string(), command_id.to_string());
    let button = menu_button(SharedString::from(add_id.to_string()), "plus", t("Add"), false, p)
        .aria_label(t("Add a custom action"))
        .when(!room, |el| el.opacity(OFF_ALPHA))
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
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
                    FORM_ERROR.with(|slot| *slot.borrow_mut() = Some((label_id.clone(), custom_error(error))));
                    cx.notify();
                }
            }
        }));
    let field = |el: gpui::Entity<mandara_ui::text_field::TextField>, share: f32| div().min_w(px(0.0)).when(stack, |d| d.w_full()).when(!stack, |d| d.flex_1().flex_basis(gpui::relative(share))).child(el);
    div()
        .px(px(GROUP_ROW_PAD_X_PX))
        .py(px(SPACE_12_PX))
        .row()
        .flex_col()
        .gap(px(SPACE_8_PX))
        .child(
            div()
                .row()
                .when(stack, |el| el.flex_col().cross_start())
                .when(!stack, |el| el.items_center())
                .gap(px(SPACE_10_PX))
                .child(field(name, 0.3))
                .child(field(command, 0.6))
                .child(button),
        )
        .when_some(error, |el, text| el.child(notice(Level::Error, text).draw(p)))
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
