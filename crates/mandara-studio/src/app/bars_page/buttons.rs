//! Bar buttons of your own ([`mandara_config::bar_buttons`]): made and edited
//! under the items of a bar, and placed on it like any other item.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_buttons::{self, BarButton, MAX_BUTTONS};
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId, ranges::MAX_CUSTOM};
use mandara_config::desktop_menu::split_argv;
use mandara_i18n::t;
use mandara_plugins::PluginManifest;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::notice::{Level, notice};
use mandara_ui::state::update_config;
use mandara_ui::text_field::TextField;
use std::rc::Rc;

use super::super::plugin_pool::WrongCommand;
use super::super::{StudioView, designer, grouped, keyboard, plugin_icon, plugin_tile};
use super::BarsTab;
use super::menus::{custom_error, custom_form, item_label, item_rows, menu_button, room, small_button};
use crate::tokens::*;

const NEW_NAME: &str = "bar-button-new-name";
const NEW_COMMAND: &str = "bar-button-new-command";
const ROW_NAME: &str = "bar-button-row-name";
const ROW_COMMAND: &str = "bar-button-row-command";

/// The symbol of bar item `id`: a button's own, else its plugin's.
pub(crate) fn item_icon(id: &str, cx: &App) -> &'static str {
    match own(id, cx) {
        Some(button) => mandara_ui::desktop_menu::icon_named(mandara_ui::bar_buttons::icon_of(button)),
        None => plugin_icon(id),
    }
}

/// [`plugin_tile`] for anything a bar holds.
pub(crate) fn item_tile(m: &PluginManifest, side: f32, shows: bool, scale: f32, p: &MandaraPalette, cx: &App) -> AnyElement {
    if own(&m.id, cx).is_none() {
        return plugin_tile(m, side, shows, scale, p);
    }
    super::super::store_page::symbol_tile(item_icon(&m.id, cx), side, shows, p)
}

/// The button of your own behind bar item `id` (a plugin keeps its id).
fn own<'a>(id: &str, cx: &'a App) -> Option<&'a BarButton> {
    let registry = cx.try_global::<mandara_plugins::PluginRegistry>()?;
    registry.is_own_item(id).then(|| mandara_ui::state::config(cx).read(cx).get().bar_buttons.get(id)).flatten()
}

/// The `n`th button, in the settings' order.
fn nth(c: &mut ShellConfig, n: usize) -> Option<&mut BarButton> {
    c.bar_buttons.values_mut().nth(n)
}

impl StudioView {
    pub(super) fn bar_buttons_editor(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.designer.button.clone();
        // In the order they were made: `button-2` before `button-10`.
        let mut order: Vec<(usize, &String, &BarButton)> = cfg.bar_buttons.iter().enumerate().map(|(n, (id, button))| (n, id, button)).collect();
        order.sort_by(|a, b| (a.1.len(), a.1).cmp(&(b.1.len(), b.1)));
        let mut rows = Vec::new();
        for (n, id, button) in order {
            let open = editing.as_ref() == Some(id);
            let row = self.bar_button_row(id, button, open, p, cx);
            let shown = open && std::mem::take(&mut self.designer.show_button);
            rows.push(if shown { in_view(row, self.content_scroll.clone(), cx.entity().downgrade()) } else { row });
            if open {
                // Under the name of the button they belong to.
                let under = px(GROUP_MARK_PX + GROUP_ROW_GAP_PX);
                rows.extend(self.bar_button_fields(n, id, button, p, cx).into_iter().map(|row| div().w_full().pad_start(under).child(row).into_any_element()));
            }
        }
        rows.push(custom_form(NEW_NAME, NEW_COMMAND, "bar-button-add", cfg.bar_buttons.len() < MAX_BUTTONS, self.stack_rows, p, cx, |c, item| {
            let button = BarButton { name: item.label, command: item.command, ..BarButton::default() };
            if let Some(id) = bar_buttons::add(&mut c.bar_buttons, button) {
                designer::with_selected_bar(c, |c| designer::place_in(c, &id, designer::Lane::Tray, designer::Lane::Right, Some(0)));
            }
        }));
        grouped::section(
            grouped::header(t("Your buttons"), Some(t("Each runs a program or opens a menu of yours. A new one goes on this bar; drag it wherever you like.").into()), Vec::new(), p),
            grouped::group(rows, true, p),
        )
        .into_any_element()
    }

    fn bar_button_row(&self, id: &str, button: &BarButton, open: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let does = match button.rows().count() {
            0 if button.command.is_empty() => t("Does nothing yet").to_string(),
            0 => mandara_ui::bidi::ltr_isolate(&button.command_line()),
            _ => button.rows().map(|row| item_label(&row)).collect::<Vec<_>>().join(" · "),
        };
        let (edit, gone) = (id.to_string(), id.to_string());
        grouped::row(Some(mandara_ui::desktop_menu::icon_named(mandara_ui::bar_buttons::icon_of(button))), button.name.clone())
            .caption(does)
            .accent(open)
            .trailing(small_button(format!("bar-{id}-del"), "trash", t("Delete"), true, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.delete_bar_button(&gone, cx))))
            .trailing(
                small_button(format!("bar-{id}-edit"), if open { "check" } else { "pencil" }, if open { t("Done") } else { t("Edit") }, false, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.designer.button = if open { None } else { Some(edit.clone()) };
                    this.designer.wrong_command = None;
                    cx.notify();
                })),
            )
            .render(false, SharedString::default(), p)
    }

    /// What a button is made of, under its row.
    fn bar_button_fields(&mut self, n: usize, id: &str, button: &BarButton, p: &MandaraPalette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let stack = self.stack_rows;
        let field = |el: Entity<TextField>| div().w(px(DIM_280_PX)).max_w_full().child(el);
        let name_id = id.to_string();
        let name = self.list_field(format!("bar-button-name-{id}"), &button.name, t("Name, e.g. Files"), Rc::new(move |c, value| {
            if let Some(button) = c.bar_buttons.get_mut(&name_id) {
                button.name = value;
            }
        }), cx);
        let line = self.bar_button_command(id, button, cx);
        let wrong = self.designer.wrong_command.as_ref().filter(|wrong| wrong.button == id).map(|wrong| wrong.why);
        let named = button.show_name;
        let icon_id = id.to_string();
        let icons = super::super::desktop_page::icon_choices("bar-button-icon", mandara_ui::bar_buttons::icon_of(button), p, cx, move |_, icon, cx| {
            let id = icon_id.clone();
            update_config(cx, move |c| {
                if let Some(button) = c.bar_buttons.get_mut(&id) {
                    button.icon = icon.into();
                }
            });
        });
        let mut rows = vec![
            grouped::row(None, t("Name")).trailing(field(name)).render(stack, SharedString::default(), p),
            grouped::row(None, t("Show the name on the bar"))
                .caption(t("A bar on a side edge shows only the icon."))
                .trailing(keyboard::switch("bar-button-show-name", t("Show the name on the bar"), named, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    update_config(cx, move |c| {
                        if let Some(button) = nth(c, n) {
                            button.show_name = !named;
                        }
                    });
                })))
                .render(false, SharedString::default(), p),
            grouped::row(None, t("Icon")).trailing(icons).render(true, SharedString::default(), p),
            grouped::row(None, t("Program")).caption(t("What a click runs while the menu below is empty.")).trailing(field(line)).render(stack, SharedString::default(), p),
        ];
        rows.extend(wrong.map(|why| div().px(px(GROUP_ROW_PAD_X_PX)).pb(px(SPACE_12_PX)).child(notice(Level::Error, why).draw(p)).into_any_element()));
        rows.extend(item_rows(
            "bar-button-item",
            &button.items,
            true,
            stack,
            p,
            cx,
            move |c, i, up| {
                if let Some(button) = nth(c, n) {
                    button.move_item(i, up);
                }
            },
            move |c, i, on| {
                if let Some(item) = nth(c, n).and_then(|button| button.items.get_mut(i)) {
                    item.enabled = on;
                }
            },
            move |c, i| {
                if let Some(button) = nth(c, n).filter(|button| i < button.items.len()) {
                    button.items.remove(i);
                }
            },
        ));
        rows.extend(add_shortcuts(n, button, p, cx));
        rows.push(custom_form(ROW_NAME, ROW_COMMAND, "bar-button-item-add", room(&button.items) && button.items.len() < MAX_CUSTOM, stack, p, cx, move |c, item| {
            if let Some(button) = nth(c, n) {
                button.add_item(item);
            }
        }));
        rows
    }

    /// The field for what button `id` runs. A command that can't be taken
    /// apart stays in it, with the reason under it, and what the button ran
    /// before stays too.
    fn bar_button_command(&mut self, id: &str, button: &BarButton, cx: &mut Context<Self>) -> Entity<TextField> {
        let wrong = self.designer.wrong_command.as_ref().filter(|wrong| wrong.button == id);
        let shown = wrong.map_or_else(|| button.command_line(), |wrong| wrong.typed.clone());
        let key = format!("bar-button-command-{id}");
        if let Some(field) = self.list_fields.get(&key) {
            field.update(cx, |field, _| field.sync(&shown));
            return field.clone();
        }
        let (view, id) = (cx.entity().downgrade(), id.to_string());
        let field = cx.new(|cx| {
            TextField::new(shown, "nautilus --new-window", false, Rc::new(move |typed, _, cx| {
                let wrong = match split_argv(&typed) {
                    Ok(command) => {
                        let id = id.clone();
                        update_config(cx, move |c| {
                            if let Some(button) = c.bar_buttons.get_mut(&id) {
                                button.command = command;
                            }
                        });
                        None
                    }
                    Err(error) => Some(WrongCommand { button: id.clone(), typed, why: custom_error(error) }),
                };
                let _ = view.update(cx, |this, cx| {
                    this.designer.wrong_command = wrong;
                    cx.notify();
                });
            }), cx)
        });
        self.list_fields.insert(key, field.clone());
        field
    }

    /// Opens the editor of button `id`, further down the page, and goes there.
    pub(crate) fn edit_bar_button(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.bars_tab != BarsTab::Items {
            self.show_bars_tab(BarsTab::Items, cx);
        }
        self.designer.button = Some(id.to_owned());
        self.designer.show_button = true;
        cx.notify();
    }

    /// Deletes button `id` and takes it off every bar.
    pub(crate) fn delete_bar_button(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.designer.button.as_deref() == Some(id) {
            self.designer.button = None;
            self.designer.wrong_command = None;
        }
        for field in ["name", "command"] {
            self.list_fields.remove(&format!("bar-button-{field}-{id}"));
        }
        // A plugin with the same id is what the bars hold: it stays there.
        let placed = own(id, cx).is_some();
        let id = id.to_string();
        update_config(cx, move |c| {
            if placed {
                bar_buttons::remove(c, &id);
            } else {
                c.bar_buttons.remove(&id);
            }
        });
        cx.notify();
    }
}

/// `row`, which the page scrolls to once it is laid out: near the top, so that
/// what opens under it shows too.
fn in_view(row: AnyElement, scroll: gpui::ScrollHandle, view: gpui::WeakEntity<StudioView>) -> AnyElement {
    let find = gpui::canvas(
        move |bounds, _, cx| {
            let mut offset = scroll.offset();
            let y = offset.y - (bounds.top() - scroll.bounds().top() - px(SPACE_16_PX));
            offset.y = y.clamp(-scroll.max_offset().y, px(0.0));
            if offset != scroll.offset() {
                scroll.set_offset(offset);
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    );
    div().relative().w_full().child(row).child(find.absolute().inset_0()).into_any_element()
}

/// Mandara's own shortcuts the button's menu doesn't have yet.
fn add_shortcuts(n: usize, button: &BarButton, p: &MandaraPalette, cx: &mut Context<StudioView>) -> Option<AnyElement> {
    let missing: Vec<BarMenuItemId> = BarMenuItemId::BUILTIN.into_iter().filter(|id| button.items.iter().all(|item| item.id != *id)).collect();
    if missing.is_empty() || button.items.len() >= MAX_CUSTOM {
        return None;
    }
    let row = missing.into_iter().fold(grouped::row(None, t("Add to the menu")).caption(t("With a row in the menu, a click opens it.")), |row, id| {
        let label = item_label(&BarMenuItem::builtin(id));
        row.trailing(menu_button(format!("bar-button-shortcut-{id:?}"), "plus", label, false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            update_config(cx, move |c| {
                if let Some(button) = nth(c, n) {
                    button.add_item(BarMenuItem::builtin(id));
                }
            });
        })))
    });
    Some(row.render(true, SharedString::default(), p))
}
