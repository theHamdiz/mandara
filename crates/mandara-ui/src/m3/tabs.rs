//! Primary tabs: the sections of a panel as plain labels on a divider, the
//! chosen one in the accent over a rounded bar as wide as its content. The
//! bar slides to the next tab. Options of a setting and filters are a
//! [`super::choices`] group instead.

use gpui::{FontWeight, InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Stateful, Styled as _, Div, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use super::{CORNER_S, Choice, HOVER, Roles, TITLE_SMALL, corner, set};
use crate::bidi::Bidi as _;
use crate::components::glass;
use crate::icons::icon;

/// Tabs with their icon beside the label, and with it above.
const ROW_H: f32 = 48.0;
const STACKED_H: f32 = 64.0;
/// So many fit a panel side by side with their icons beside the labels.
const IN_A_ROW: usize = 3;
/// The bar under the chosen tab.
pub const BAR: f32 = 3.0;
const MIN_BAR_W: f32 = 24.0;
const PAD_X: f32 = 8.0;
const ICON: (f32, f32) = (20.0, 24.0);
const ICON_GAP: (f32, f32) = (8.0, 2.0);

/// The height of `count` tabs.
pub const fn tabs_h(count: usize) -> f32 {
    if count > IN_A_ROW { STACKED_H } else { ROW_H }
}

/// The sections of `tabs` over the width of the panel.
pub fn tabs<C>(id: &'static str, tabs: C, p: &MandaraPalette) -> Stateful<Div>
where
    C: IntoIterator<Item = Choice, IntoIter: ExactSizeIterator>,
{
    let tabs = tabs.into_iter();
    let count = tabs.len();
    let stacked = count > IN_A_ROW;
    let pick = |(row, stack): (f32, f32)| px(if stacked { stack } else { row });
    let roles = Roles::of(p);
    div()
        .id(id)
        .role(Role::TabList)
        .relative()
        .h(px(tabs_h(count)))
        .flex_none()
        .row()
        .border_b_1()
        .border_color(roles.outline_variant.hsla())
        .child(glass::underline(glass::mark_id(id), p.primary.hsla(), px(BAR)))
        .children(tabs.enumerate().map(|(i, tab)| {
            let ink = if tab.chosen { roles.accent_text } else { p.on_surface_variant };
            let hover = ink.with_alpha(HOVER).hsla();
            let el = div()
                .id((id, i))
                .role(Role::Tab)
                .aria_selected(tab.chosen)
                .flex_auto()
                .min_w(px(0.0))
                .h_full()
                .px(px(PAD_X))
                .row()
                .justify_center()
                .rounded_t(corner(CORNER_S))
                .hover(move |s| s.bg(hover))
                .cursor_pointer();
            let content = set(div(), TITLE_SMALL)
                .relative()
                .h_full()
                .min_w(px(MIN_BAR_W))
                .row()
                .when(stacked, |el| el.flex_col())
                .items_center()
                .justify_center()
                .gap(pick(ICON_GAP))
                .text_color(ink.hsla())
                .when(tab.chosen, |el| el.font_weight(FontWeight::SEMIBOLD).child(glass::Chosen(i)))
                .children(tab.icon.map(|name| icon(name, f32::from(pick(ICON)), ink)))
                .child(div().min_w(px(0.0)).max_w_full().truncate().child(crate::bidi::paragraph(tab.label)));
            crate::plugins::panel_fx::controls::action(el.child(content), p, tab.on_click)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_tabs_put_their_icons_above_the_labels() {
        assert_eq!([2, 3, 4, 5].map(tabs_h), [ROW_H, ROW_H, STACKED_H, STACKED_H]);
    }
}
