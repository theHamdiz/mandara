//! Bars → Items: the main menu's tile grid (`[main_menu]`).

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use mandara_config::ShellConfig;
use mandara_core::ToGpui as _;
use mandara_config::main_menu::{CUSTOM, GridTile, MAX_COLUMNS, MAX_TILES, MIN_COLUMNS};
use mandara_i18n::{t, tr};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::plugins::main_menu::{menu_panels, menu_tiles};
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::compositor_page::{chip, heading};
use super::super::keyboard::{key_target, switch};
use super::menus::{custom_form, menu_button};
use crate::tokens::*;

/// Edits the tile list, writing the built-in grid out first if needed.
fn edit_tiles(c: &mut ShellConfig, change: impl FnOnce(&mut Vec<GridTile>)) {
    let builtin: Vec<String> = menu_tiles(c).into_iter().map(|(id, _)| id).collect();
    let mut tiles = c.main_menu.resolved(&builtin);
    change(&mut tiles);
    c.main_menu.tiles = tiles;
}

impl StudioView {
    pub(super) fn main_menu_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let builtin = menu_tiles(cfg);
        let ids: Vec<String> = builtin.iter().map(|(id, _)| id.clone()).collect();
        let tiles = cfg.main_menu.resolved(&ids);
        let room = tiles.len() < MAX_TILES;
        let mut list = div().row().flex_col().gap(px(SPACE_8_PX)).child(heading(
            t("Main menu"),
            t("The tiles on the Apps & tools page: reorder them, switch them off or add your own."),
            p,
        ));

        let mut columns = div()
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .child(div().text_size(px(TEXT_12_PX)).child(t("Columns")));
        for n in MIN_COLUMNS..=MAX_COLUMNS {
            let key = format!("main-menu-columns-{n}");
            columns = columns.child(
                key_target(chip(key, n.to_string(), cfg.main_menu.columns() == n, p), p).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| c.main_menu.columns = n);
                    }),
                ),
            );
        }
        list = list.child(columns);

        let n = tiles.len();
        for (i, tile) in tiles.iter().enumerate() {
            let known = builtin.iter().find(|(id, _)| *id == tile.id);
            let panel = menu_panels().iter().find(|(_, id, _)| *id == tile.id);
            let name = match (known, panel) {
                _ if !tile.label.is_empty() => tile.label.clone(),
                (Some((_, label)), _) => tr(label).to_string(),
                (None, Some((_, _, label))) => tr(label).to_string(),
                // A built-in not on offer right now.
                (None, None) => continue,
            };
            let on = tile.enabled;
            let removable = tile.id == CUSTOM || panel.is_some();
            let mut row = div()
                .p(px(SPACE_8_PX))
                .rounded(px(RADIUS_12_PX))
                .bg(p.surface_container_high.with_alpha(ALPHA_50).hsla())
                .row()
                .items_center()
                .gap(px(SPACE_8_PX));
            for (suffix, icon, label, enabled, to) in [
                ("up", "arrow-up", t("Up"), i > 0, i.saturating_sub(1)),
                ("down", "arrow-down", t("Down"), i + 1 < n, i + 1),
            ] {
                let key = format!("main-menu-{i}-{suffix}");
                row = row.child(
                    menu_button(key, icon, label, enabled, p).on_click(cx.listener(
                        move |_, _: &ClickEvent, _, cx| {
                            update_config(cx, move |c| {
                                edit_tiles(c, |tiles| {
                                    if i < tiles.len() && to < tiles.len() {
                                        tiles.swap(i, to);
                                    }
                                });
                            });
                        },
                    )),
                );
            }
            let key = SharedString::from(format!("main-menu-{i}-on"));
            row = row.child(div().flex_1().child(name.clone())).child(
                switch(key, name, on, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    update_config(cx, move |c| {
                        edit_tiles(c, |tiles| {
                            if let Some(tile) = tiles.get_mut(i) {
                                tile.enabled = !on;
                            }
                        });
                    });
                })),
            );
            if removable {
                let key = format!("main-menu-{i}-del");
                row = row.child(menu_button(key, "trash", t("Remove"), false, p).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| {
                            edit_tiles(c, |tiles| {
                                if i < tiles.len() {
                                    tiles.remove(i);
                                }
                            });
                        });
                    }),
                ));
            }
            list = list.child(row);
        }

        let mut add = div().row().flex_wrap().gap(px(SPACE_8_PX));
        for &(_, id, label) in menu_panels() {
            if !room || tiles.iter().any(|tile| tile.id == id) {
                continue;
            }
            let key = format!("main-menu-add-{id}");
            add = add.child(
                key_target(chip(key, tr(label), false, p), p).on_click(cx.listener(
                    move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| {
                            edit_tiles(c, |tiles| tiles.push(GridTile::named(id)));
                        });
                    },
                )),
            );
        }
        let form = custom_form(
            "main-menu-label",
            "main-menu-command",
            "main-menu-add",
            room,
            self.stack_rows,
            p,
            cx,
            |c, item| {
                edit_tiles(c, |tiles| {
                    tiles.push(GridTile {
                        label: item.label,
                        icon: item.icon,
                        command: item.command,
                        ..GridTile::named(CUSTOM)
                    })
                });
            },
        );
        let reset = menu_button("main-menu-reset", "refresh", t("Reset"), false, p).on_click(
            cx.listener(|_, _: &ClickEvent, _, cx| {
                update_config(cx, |c| c.main_menu = Default::default());
            }),
        );
        list.child(add).child(form).child(reset).into_any_element()
    }
}
