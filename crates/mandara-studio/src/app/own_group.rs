//! Themes → Looks and Designed themes in two groups: yours, then the ones
//! that come with Mandara. Yours can be put away one by one
//! ([`mandara_config::looks::LooksState::hidden`]), shown again for a
//! moment with "Show hidden", or folded away together. Without any of your
//! own a gallery is one plain grid.

use mandara_ui::components::glass::Lit as _;
use gpui::{AnyElement, App, BorrowAppContext as _, ClickEvent, Context, FontWeight, Global, InteractiveElement as _, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_config::looks::LooksState;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;

use super::compositor_page::{chip, tip};
use super::StudioView;
use super::grid::GridFit;
use crate::tokens::*;

/// What a gallery holds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Gallery {
    Looks,
    Themes,
}

/// The galleries that show what you put away, until Studio closes.
#[derive(Default)]
struct Revealed {
    looks: bool,
    themes: bool,
}

impl Global for Revealed {}

impl Gallery {
    /// The group's name in [`crate::ui_state::UiState::sections`].
    fn key(self) -> &'static str {
        match self {
            Gallery::Looks => "Themes/Your looks",
            Gallery::Themes => "Themes/Your themes",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Gallery::Looks => t("Your looks"),
            Gallery::Themes => t("Your themes"),
        }
    }

    pub(super) fn hidden(self, cfg: &ShellConfig, id: &str) -> bool {
        let list = match self {
            Gallery::Looks => &cfg.looks.hidden,
            Gallery::Themes => &cfg.looks.hidden_themes,
        };
        list.iter().any(|x| x == id)
    }

    fn set_hidden(self, id: String, hidden: bool, cx: &mut App) {
        update_config(cx, move |c| {
            let list = match self {
                Gallery::Looks => &mut c.looks.hidden,
                Gallery::Themes => &mut c.looks.hidden_themes,
            };
            LooksState::set_hidden(list, &id, hidden);
        });
    }

    fn revealed(self, cx: &mut App) -> bool {
        let state = cx.default_global::<Revealed>();
        match self {
            Gallery::Looks => state.looks,
            Gallery::Themes => state.themes,
        }
    }

    /// Whether the card of yours `id` is in the gallery now.
    pub(super) fn listed(self, cfg: &ShellConfig, id: &str, cx: &mut App) -> bool {
        !self.hidden(cfg, id) || self.revealed(cx)
    }

    /// The button that puts one of yours away, or brings it back.
    pub(super) fn hide_button(self, cfg: &ShellConfig, id: &str, p: &MandaraPalette) -> AnyElement {
        let hidden = self.hidden(cfg, id);
        let hover = p.on_surface.with_alpha(ALPHA_8);
        let own = id.to_string();
        let label = if hidden { t("Show") } else { t("Hide") };
        super::keyboard::key_target(div().id(SharedString::from(format!("{}-hide-{id}", self.key()))), p)
            .role(gpui::Role::Button)
            .aria_label(label)
            .size(px(DIM_26_PX))
            .flex_none()
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover.hsla()))
            .lit_button(DIM_26_PX)
            .child(icon(if hidden { "eye" } else { "eye-off" }, ICON_12_PX, p.on_surface_variant))
            .tooltip(tip(label, p))
            .on_click(move |_: &ClickEvent, _, cx| {
                cx.stop_propagation();
                self.set_hidden(own.clone(), !hidden, cx);
            })
            .into_any_element()
    }
}

/// How many of yours a gallery has, and how many of them you put away.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Count {
    pub all: usize,
    pub hidden: usize,
}

impl Count {
    pub(super) fn of<'a>(gallery: Gallery, cfg: &ShellConfig, ids: impl Iterator<Item = &'a str>) -> Self {
        ids.fold(Count::default(), |n, id| Count { all: n.all + 1, hidden: n.hidden + usize::from(gallery.hidden(cfg, id)) })
    }
}

impl StudioView {
    fn own_open(&self, gallery: Gallery) -> bool {
        !self.query.is_empty() || self.ui.sections.get(gallery.key()).copied().unwrap_or(true)
    }

    /// A gallery's cards: `own` (the listed ones of `count`) under a heading
    /// that folds them away, then the ones that come with Mandara, all in the
    /// columns of `fit` (a few of yours line up with the rest).
    pub(super) fn own_groups(&self, gallery: Gallery, count: Count, own: Vec<AnyElement>, builtin: Vec<AnyElement>, fit: GridFit, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        if count.all == 0 {
            return fit.render(builtin);
        }
        let open = self.own_open(gallery);
        let revealed = gallery.revealed(cx);
        let title = |text: SharedString| div().text_size(px(TEXT_13_5_PX)).font_weight(FontWeight::SEMIBOLD).text_color(p.on_surface.hsla()).child(text);
        let heading = super::keyboard::key_target(div().id(gallery.key()), p)
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .flex_1()
            .min_w(px(0.0))
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .cursor_pointer()
            .child(icon(if open { "chevron-down" } else { mandara_ui::bidi::dir_icon("chevron-right") }, ICON_14_PX, p.on_surface_variant))
            .child(title(gallery.title().into()))
            .child(div().text_size(px(TEXT_11_5_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(p.on_surface_variant.hsla()).child(count.all.to_string()))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let now = !this.own_open(gallery);
                this.ui.sections.insert(gallery.key().to_string(), now);
                crate::ui_state::save(&this.ui);
                cx.notify();
            }));
        let reveal = (open && count.hidden > 0).then(|| {
            let chip = chip(SharedString::from(format!("{}-hidden", gallery.key())), tf("Show hidden ({count})", &[("count", &count.hidden)]), revealed, p);
            super::keyboard::key_target_in(chip, if revealed { p.on_primary } else { p.primary })
                .role(gpui::Role::Button)
                .aria_toggled(if revealed { gpui::Toggled::True } else { gpui::Toggled::False })
                .child(icon(if revealed { "check" } else { "eye" }, ICON_12_PX, if revealed { p.on_primary } else { p.primary }))
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.default_global::<Revealed>();
                    cx.update_global::<Revealed, _>(|state, _| match gallery {
                        Gallery::Looks => state.looks = !revealed,
                        Gallery::Themes => state.themes = !revealed,
                    });
                    cx.notify();
                }))
        });
        let group = || div().row().flex_col().gap(px(SPACE_10_PX));
        let head = || div().row().items_center().gap(px(SPACE_10_PX)).px(px(SPACE_6_PX)).min_h(px(DIM_32_PX));
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_20_PX))
            .child(group().child(head().child(heading).children(reveal)).when(open && !own.is_empty(), |el| el.child(fit.render(own))))
            .child(group().child(head().child(title(t("Included with Mandara").into()))).child(fit.render(builtin)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_you_put_away_is_counted_and_comes_back() {
        let mut cfg = ShellConfig::default();
        let ids = ["evening", "sea", "desk"];
        let count = |cfg: &ShellConfig| Count::of(Gallery::Looks, cfg, ids.iter().copied());
        assert_eq!(count(&cfg), Count { all: 3, hidden: 0 });
        LooksState::set_hidden(&mut cfg.looks.hidden, "sea", true);
        LooksState::set_hidden(&mut cfg.looks.hidden, "sea", true);
        // Of a Look that is gone: not counted.
        LooksState::set_hidden(&mut cfg.looks.hidden, "gone", true);
        assert_eq!(cfg.looks.hidden, ["sea", "gone"]);
        assert_eq!(count(&cfg), Count { all: 3, hidden: 1 });
        assert!(Gallery::Looks.hidden(&cfg, "sea") && !Gallery::Themes.hidden(&cfg, "sea"), "looks and themes apart");
        LooksState::set_hidden(&mut cfg.looks.hidden, "sea", false);
        assert_eq!(count(&cfg), Count { all: 3, hidden: 0 });
    }
}
