//! What the main menu's pages hold: its Home cards, and its Apps & tools
//! tiles with programs of your own.

use gpui::{AnyElement, ClickEvent, Context, IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px};
use mandara_config::ShellConfig;
use mandara_config::main_menu::HomeCard;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::grouped;
use super::menus::{custom_form, item_rows};
use crate::tokens::*;

fn card(card: HomeCard) -> Option<(&'static str, &'static str)> {
    Some(match card {
        HomeCard::Profile => ("user", tk("Profile")),
        HomeCard::Media => ("music", tk("Now playing")),
        HomeCard::Clock => ("clock", tk("Clock")),
        HomeCard::Toggles => ("sliders", tk("Quick toggles")),
        HomeCard::Volume => ("volume-high", tk("Volume")),
        HomeCard::Unknown => return None,
    })
}

impl StudioView {
    pub(super) fn main_menu_editor(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let menu = &cfg.main_menu;
        let stack = self.stack_rows;
        let cards = HomeCard::ALL
            .into_iter()
            .filter_map(|which| {
                let (glyph, name) = card(which)?;
                let on = !menu.hidden.contains(&which);
                let switch = super::super::keyboard::switch(SharedString::from(format!("main-menu-card-{glyph}")), t(name), on, p)
                    .on_click(move |_: &ClickEvent, _, cx| update_config(cx, move |c| c.main_menu.show(which, !on)));
                // The switch stays beside the name however narrow the page is.
                Some(grouped::row(Some(glyph), t(name)).trailing(switch).render(false, SharedString::default(), p))
            })
            .collect();
        let mut tiles = item_rows(
            "main-menu",
            &menu.rows(),
            false,
            stack,
            p,
            cx,
            |c, i, up| c.main_menu.move_tile(i, up),
            |c, i, on| c.main_menu.set_enabled(i, on),
            |c, i| c.main_menu.remove(i),
        );
        tiles.push(custom_form("main-menu-label", "main-menu-command", "main-menu-add", menu.has_room(), stack, p, cx, |c, item| c.main_menu.add(item)));
        let home = t("The cards the main menu opens with. The clock stays while nothing else would fill the page.");
        let apps = t("The Apps & tools page, in order. Add your own programs at the end.");
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_22_PX))
            .child(grouped::section(grouped::header(t("Main menu's home page"), Some(home.into()), Vec::new(), p), grouped::group(cards, true, p)))
            .child(grouped::section(grouped::header(t("Main menu's tiles"), Some(apps.into()), Vec::new(), p), grouped::group(tiles, true, p)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_card_has_a_name_and_an_icon_that_exists() {
        for which in HomeCard::ALL {
            let (glyph, _) = card(which).expect("a card people can switch");
            assert!(mandara_ui::icons::ICON_NAMES.contains(&glyph), "{glyph}");
        }
    }
}
