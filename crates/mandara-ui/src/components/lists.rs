//! The design of lists (`style.list_design`): rows of panels, cards and
//! menus.
//!
//! - **Classic**: bare rows, drawn by each list's own code.
//! - **Grouped**: one block of filled rows a hair apart, its outer corners
//!   round and the ones between rows small.
//! - **Separated**: every row a rounded plate of its own.
//!
//! A list joins by rounding its rows with [`radius`] and passing each one
//! through [`item`]. A row keeps its height in every design: the gap comes
//! off the row's own padding, so no panel has to measure itself again.

use gpui::{AnyElement, Corners, Div, IntoElement, ParentElement as _, Pixels, Styled as _, div, px};
use mandara_config::components::ListDesign;
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use super::surfaces::Surface as _;
use crate::style::ClipRounded as _;

/// Gap between two rows, px.
pub const GROUPED_GAP_PX: f32 = 2.0;
pub const SEPARATED_GAP_PX: f32 = 6.0;
/// The block's outer corners, the ones between its rows, and a separated
/// row's, px before the corner scale.
pub const OUTER_PX: f32 = 16.0;
pub const INNER_PX: f32 = 4.0;
pub const SEPARATED_PX: f32 = 16.0;

/// The gap between rows in `design`.
pub fn gap(design: ListDesign) -> f32 {
    match design {
        ListDesign::Classic => 0.0,
        ListDesign::Grouped => GROUPED_GAP_PX,
        ListDesign::Separated => SEPARATED_GAP_PX,
    }
}

/// The corner radius a list's row rounds itself with: `classic` (already
/// scaled), or none when the plate around it is what is rounded.
pub fn radius(classic: f32) -> f32 {
    if crate::style::list_design() == ListDesign::Classic { classic } else { 0.0 }
}

/// Corners of the `index`th of `count` rows.
pub fn corners(design: ListDesign, index: usize, count: usize, scale: f32) -> Corners<Pixels> {
    let scale = scale.max(0.0);
    let (outer, inner) = (px(OUTER_PX * scale), px(crate::m3::or(INNER_PX, crate::m3::CORNER_S) * scale));
    match design {
        ListDesign::Classic => Corners::all(px(0.0)),
        ListDesign::Separated => Corners::all(px(SEPARATED_PX * scale)),
        ListDesign::Grouped => {
            let top = if index == 0 { outer } else { inner };
            let bottom = if index + 1 >= count { outer } else { inner };
            Corners { top_left: top, top_right: top, bottom_left: bottom, bottom_right: bottom }
        }
    }
}

/// The plate under a row: a step off the card or panel it lies on.
pub fn fill(palette: &MandaraPalette) -> Color {
    palette.surface_container_high
}

/// `row`, the `index`th of `count` rows that touch, in the list design
/// picked under Themes → Components. Classic is the row itself.
pub fn item(index: usize, count: usize, palette: &MandaraPalette, row: impl IntoElement) -> AnyElement {
    match crate::style::list_design() {
        ListDesign::Classic => row.into_any_element(),
        design => item_as(design, index, count, 0.0, palette, row).into_any_element(),
    }
}

/// [`item`] in `design`, its rows `spacing` apart in the list itself.
pub fn item_as(design: ListDesign, index: usize, count: usize, spacing: f32, palette: &MandaraPalette, row: impl IntoElement) -> Div {
    let half = px((gap(design) - spacing) / 2.0);
    // The row reaches over the gap on both sides and is clipped to the
    // plate: as tall as ever, its hover filling the plate. Columns, since
    // margins would collapse in a block.
    let plate = div()
        .my(half)
        .flex()
        .flex_col()
        .with_corners(corners(design, index, count, crate::style::radius_scale()))
        .clip_rounded()
        .bg(fill(palette).hsla())
        .child(div().my(-half).flex_none().flex().flex_col().child(row));
    div().w_full().flex_none().flex().flex_col().child(plate)
}

/// The rows of one list, `spacing` apart, each through [`item`]. They are
/// made as the list takes them; only their number is known before.
pub fn items<I>(palette: &MandaraPalette, spacing: f32, rows: I) -> impl ExactSizeIterator<Item = AnyElement>
where
    I: IntoIterator<Item: IntoElement, IntoIter: ExactSizeIterator>,
{
    let rows = rows.into_iter();
    counted(palette, spacing, rows.len(), rows)
}

/// [`items`] for `rows` that can't tell they are `count`.
pub fn counted<I>(palette: &MandaraPalette, spacing: f32, count: usize, rows: I) -> std::iter::Map<std::iter::Enumerate<I>, impl FnMut((usize, I::Item)) -> AnyElement>
where
    I: Iterator<Item: IntoElement>,
{
    let design = crate::style::list_design();
    rows.enumerate().map(move |(i, row)| match design {
        ListDesign::Classic => row.into_any_element(),
        design => item_as(design, i, count, spacing, palette, row).into_any_element(),
    })
}

/// Presses in `row` (id `id`, rounded by `radius` in the classic design)
/// answered in the feedback picked under Themes → Components.
pub fn pressed(row: gpui::Stateful<Div>, id: impl Into<gpui::ElementId>, classic: f32, palette: &MandaraPalette) -> gpui::Stateful<Div> {
    super::ripple::feedback(row, id, radius(classic), palette.on_surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_round_outside_and_tight_inside() {
        let g = |i, n| corners(ListDesign::Grouped, i, n, 1.0);
        assert_eq!(g(0, 1), Corners::all(px(OUTER_PX)), "a single row is round all over");
        let (first, middle, last) = (g(0, 3), g(1, 3), g(2, 3));
        assert_eq!((first.top_left, first.bottom_left), (px(OUTER_PX), px(INNER_PX)));
        assert_eq!(middle, Corners::all(px(INNER_PX)));
        assert_eq!((last.top_right, last.bottom_right), (px(INNER_PX), px(OUTER_PX)));
        for i in 0..3 {
            assert_eq!(corners(ListDesign::Separated, i, 3, 0.5), Corners::all(px(SEPARATED_PX / 2.0)));
        }
        // Square looks stay square, and a broken scale is none.
        assert_eq!(corners(ListDesign::Grouped, 0, 2, 0.0), Corners::all(px(0.0)));
        assert_eq!(corners(ListDesign::Grouped, 0, 2, -1.0), Corners::all(px(0.0)));
        assert!(gap(ListDesign::Classic) == 0.0 && GROUPED_GAP_PX < SEPARATED_GAP_PX);
    }

    /// A list makes its rows one at a time, as it takes them.
    #[test]
    fn rows_are_made_as_the_list_takes_them() {
        let made = std::cell::Cell::new(0);
        let p = mandara_theme::catalog::all()[0].palette(true);
        let mut rows = items(&p, 0.0, (0..5).map(|_| {
            made.set(made.get() + 1);
            div()
        }));
        assert_eq!((rows.len(), made.get()), (5, 0));
        assert!(rows.next().is_some());
        assert_eq!((rows.len(), made.get()), (4, 1));
    }

    /// Text and the secondary text stay readable on a row's plate.
    #[test]
    fn rows_stay_readable_on_their_plate() {
        for def in mandara_theme::catalog::all() {
            for dark in [true, false] {
                let p = def.palette(dark);
                let (row, panel) = (fill(&p).with_alpha(1.0), p.surface_container.with_alpha(1.0));
                let (on_row, on_panel) = (p.on_surface.contrast_ratio(row), p.on_surface.contrast_ratio(panel));
                assert!(on_row >= 4.5_f32.min(on_panel), "{} {dark}: {on_row:.2}", p.name);
            }
        }
    }
}
