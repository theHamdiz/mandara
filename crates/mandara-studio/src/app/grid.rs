//! Responsive card grids, shared by every Studio page.
//!
//! The page column's width is known analytically from the window width
//! ([`PageMetrics`]), so every grid gets its column count in the same frame
//! the window resizes (no measure-then-relayout flicker). [`fit`] turns an
//! available width and a [`CardGrid`] (min / max card width + gap) into a
//! [`GridFit`]: as many columns as fit at the minimum width, cards widened
//! to fill the row exactly and never past the maximum. [`GridFit::render`]
//! lays the cards out on a CSS grid of equal `1fr` columns, so rows always
//! end flush with the column (no ragged trailing gap, no fractional-scale
//! wrap), the last row keeps the same column widths and starts at the
//! leading edge, and right-to-left languages mirror the order.

use mandara_ui::bidi::Bidi as _;
use gpui::{AnyElement, App, Div, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder as _, px};
use mandara_theme::MandaraPalette;
use mandara_ui::hstrip::HStrip;

use crate::tokens::*;

/// Page geometry for a window width: the same numbers Studio's frame uses
/// to place the sidebar, gutters and page column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMetrics {
    /// The sidebar is collapsed to its icon rail.
    pub rail: bool,
    /// Controls stack under their labels; two-column sections stack.
    pub stack_rows: bool,
    /// Horizontal page padding on each side.
    pub gutter: f32,
    /// Width of the page column (the body every page draws into).
    pub column_w: f32,
}

impl PageMetrics {
    pub fn for_width(window_w: f32) -> Self {
        Self::with_frame(window_w, None)
    }

    pub fn with_frame(window_w: f32, frame: Option<&mandara_config::studio::StudioFrame>) -> Self {
        let inset = frame.map_or(0.0, |f| f.inset * 2.0 + f.border * 2.0);
        let window_w = (window_w - inset).max(0.0);
        let rail = window_w < RAIL_BELOW_PX;
        let content_w = (window_w - super::studio_frame::sidebar_width(frame, rail) - frame.map_or(0.0, |f| f.sidebar_inset * 2.0)).max(0.0);
        let gutter = if content_w < GUTTER_SMALL_BELOW_PX {
            GUTTER_SMALL_PX
        } else if content_w < GUTTER_MEDIUM_BELOW_PX {
            GUTTER_MEDIUM_PX
        } else {
            GUTTER_LARGE_PX
        };
        Self { rail, stack_rows: content_w < STACK_ROWS_BELOW_PX, gutter, column_w: (content_w - 2.0 * gutter).clamp(0.0, PAGE_MAX_W_PX) }
    }

    pub fn of(window: &Window, cx: &App) -> Self {
        let config = mandara_ui::state::config(cx).read(cx).snapshot();
        let frame = super::studio_frame::frame(&config);
        Self::with_frame(f32::from(window.viewport_size().width), frame.as_ref())
    }
}

/// Columns and card width for one grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridFit {
    pub cols: usize,
    /// Each card's width (every column is this wide).
    pub card_w: f32,
    pub gap: f32,
    /// The whole grid's width: the available width, unless the cards hit
    /// their maximum (then the grid is narrower and sits at the leading edge).
    pub width: f32,
    max_w: f32,
    avail: f32,
}

/// Fits cards of `spec` into `avail` logical px.
pub fn fit(avail: f32, spec: CardGrid) -> GridFit {
    let avail = avail.max(0.0);
    // As many columns as fit at the minimum width; the cards then widen to
    // fill the row, up to their maximum (past it the grid stops growing and
    // stays at the leading edge — pick `max_w ≥ 1.5 × min_w + gap` so that
    // only happens to a single column).
    let cols = ((avail + spec.gap) / (spec.min_w + spec.gap)).floor().max(1.0) as usize;
    GridFit { cols: 0, card_w: 0.0, gap: spec.gap, width: 0.0, max_w: spec.max_w, avail }.with_cols(cols)
}

impl GridFit {
    fn with_cols(mut self, cols: usize) -> Self {
        let cols = cols.max(1);
        let gaps = self.gap * (cols - 1) as f32;
        self.cols = cols;
        self.card_w = ((self.avail - gaps) / cols as f32).clamp(0.0, self.max_w);
        self.width = (self.card_w * cols as f32 + gaps).min(self.avail.max(self.card_w));
        self
    }

    /// At most `max` columns (a fixed-shape board, e.g. the 3 × 3 tag grid).
    pub fn at_most(self, max: usize) -> Self {
        if self.cols > max { self.with_cols(max) } else { self }
    }

    /// Spreads `n` cards evenly over the fewest rows the current column
    /// count needs: 4 tiles on 3 columns become 2 × 2, 11 chips on 7
    /// columns become 6 + 5, so no row ends with a lone orphan.
    pub fn balanced(self, n: usize) -> Self {
        if n == 0 || self.cols <= 1 {
            return self;
        }
        let rows = n.div_ceil(self.cols);
        self.with_cols(n.div_ceil(rows))
    }

    /// Height for a box `ratio` tall per unit of the card's width, less
    /// `inset` (padding / border) on each side horizontally.
    pub fn aspect_h(&self, ratio: f32, inset: f32) -> f32 {
        ((self.card_w - 2.0 * inset).max(0.0) * ratio).floor()
    }

    /// An empty grid container (for callers that place cells themselves).
    pub fn container(&self) -> Div {
        let rtl = mandara_i18n::language().is_rtl();
        div()
            .grid()
            .grid_cols(self.cols as u16)
            .gap(px(self.gap))
            .w_full()
            .max_w(px(self.width.max(1.0)))
            // A grid narrower than the column sits at the leading edge.
            .when(rtl, |el| el.ml_auto())
    }

    /// Lays `items` out row by row. Each card is wrapped in a cell that
    /// stretches to the row's height; give a card `.flex_1()` (or `.h_full()`)
    /// to make every card in a row the same height.
    pub fn render<E: IntoElement>(&self, items: impl IntoIterator<Item = E>) -> AnyElement {
        let rtl = mandara_i18n::language().is_rtl();
        let cols = self.cols;
        self.container()
            .children(items.into_iter().enumerate().map(|(i, item)| {
                div()
                    .min_w(px(0.0))
                    .row()
                    .flex_col()
                    // Right-to-left: the first card takes the rightmost column.
                    .when(rtl, |el| el.col_start((cols - i % cols) as i16).row_start((i / cols + 1) as i16))
                    .child(item)
            }))
            .into_any_element()
    }
}

/// Rows of cards built beyond the ones on screen, above and below, so a
/// fast scroll never shows a gap before the next frame fills it.
pub(super) const OVERSCAN_ROWS: usize = 2;
/// Rows built before the grid's place on the page is known (its first
/// frame): enough to fill a tall window.
pub(super) const FIRST_FRAME_ROWS: usize = 6;
/// A grid that moved less than this since it was measured keeps its rows.
const MEASURE_EPSILON_PX: f32 = 0.5;

/// Where an element drawn at `drawn_y` (window coordinates) sits in a scroll
/// area's content: the area starts at `area_y`, and its content is shifted
/// by `offset_y` (zero at the top, negative once scrolled down).
pub(super) fn grid_top(drawn_y: f32, area_y: f32, offset_y: f32) -> f32 {
    drawn_y - (area_y + offset_y)
}

/// The rows of a grid to build: the ones that overlap the viewport, plus
/// [`OVERSCAN_ROWS`] either side. `grid_top` is the grid's place in the
/// scrolled content (`None` before it was first drawn), `scrolled` how far
/// the page is scrolled down, `viewport_h` the visible height and `row_h`
/// one row and its gap.
///
/// The offset may be stale: when a filter shortened the page since the last
/// layout, GPUI clamps it only during this frame's layout. So it is clamped
/// here first to the furthest the grid (`grid_h` tall) can be scrolled,
/// which keeps its last rows built instead of an empty range.
pub(super) fn visible_rows(
    grid_top: Option<f32>,
    scrolled: f32,
    viewport_h: f32,
    row_h: f32,
    grid_h: f32,
    rows: usize,
) -> std::ops::Range<usize> {
    let Some(top) = grid_top.filter(|_| row_h > 0.0 && viewport_h > 0.0) else {
        return 0..rows.min(FIRST_FRAME_ROWS);
    };
    let scrolled = scrolled.min((top + grid_h - viewport_h).max(0.0));
    let from = ((scrolled - top) / row_h).floor().max(0.0) as usize;
    let to = ((scrolled + viewport_h - top) / row_h).ceil().max(0.0) as usize;
    let first = from.saturating_sub(OVERSCAN_ROWS).min(rows);
    let last = to.saturating_add(OVERSCAN_ROWS).min(rows).max(first);
    first..last
}

/// The cards to build for a row range: `[first, last)` into the `len`
/// cards shown, both clamped so the slice is always valid.
pub(super) fn item_span(rows: &std::ops::Range<usize>, cols: usize, len: usize) -> (usize, usize) {
    let last = rows.end.saturating_mul(cols).min(len);
    let first = rows.start.saturating_mul(cols).min(last);
    (first, last)
}

/// One frame of a virtual grid: a grid of `len` cards that are all the
/// same height, of which only the rows on screen (and [`OVERSCAN_ROWS`]
/// either side) are built. The rest is empty space of the right height, so
/// the scroll bar and the page length stay those of the whole grid.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Virtual {
    /// Cards `[first, last)` are the ones to build this frame.
    pub first: usize,
    pub last: usize,
    rows: std::ops::Range<usize>,
    total_rows: usize,
    row_h: f32,
    grid_h: f32,
    scrolled: f32,
    viewport_h: f32,
}

impl GridFit {
    /// Which of `len` cards, each `card_h` tall, to build this frame. `top`
    /// is the grid's place in the page's scrolled content as last measured
    /// (see [`Virtual::render`]), `scroll` the page's scroll area.
    pub(super) fn virtual_rows(&self, len: usize, card_h: f32, top: Option<f32>, scroll: &gpui::ScrollHandle) -> Virtual {
        let viewport_h = f32::from(scroll.bounds().size.height);
        let scrolled = -f32::from(scroll.offset().y);
        self.virtual_at(len, card_h, top, scrolled, viewport_h)
    }

    /// [`GridFit::virtual_rows`] for a known scroll position.
    pub(super) fn virtual_at(&self, len: usize, card_h: f32, top: Option<f32>, scrolled: f32, viewport_h: f32) -> Virtual {
        let cols = self.cols.max(1);
        let total_rows = len.div_ceil(cols);
        let row_h = card_h + self.gap;
        let grid_h = (total_rows as f32 * row_h - self.gap).max(0.0);
        let rows = visible_rows(top, scrolled, viewport_h, row_h, grid_h, total_rows);
        let (first, last) = item_span(&rows, cols, len);
        Virtual { first, last, rows, total_rows, row_h, grid_h, scrolled, viewport_h }
    }
}

impl Virtual {
    /// The whole grid's height.
    #[cfg(test)]
    pub(super) fn height(&self) -> f32 {
        self.grid_h
    }

    /// Lays the built `cards` (cards `first..last`, in order) out in `fit`'s
    /// columns, inside a box as tall as the whole grid and padded down to
    /// the first built row.
    ///
    /// An empty canvas over the box measures where the grid sits in the
    /// scrolled content into `top`. The rows were picked from the scroll
    /// offset before this frame's layout: when layout moved the grid,
    /// resized the viewport or clamped the offset (a filter shortened the
    /// page), the rows built are not the rows on screen, so `view` is
    /// asked for another frame. Notifying during prepaint is ignored, so it
    /// waits for the frame's end.
    pub(super) fn render<E: IntoElement>(
        self,
        fit: &GridFit,
        cards: impl IntoIterator<Item = E>,
        top: std::rc::Rc<std::cell::Cell<Option<f32>>>,
        scroll: gpui::ScrollHandle,
        view: gpui::WeakEntity<super::StudioView>,
    ) -> AnyElement {
        let Virtual { rows, total_rows, row_h, grid_h, scrolled, viewport_h, .. } = self;
        let pad = rows.start as f32 * row_h;
        let measure = gpui::canvas(
            move |bounds, window, _| {
                let now_top = grid_top(
                    f32::from(bounds.origin.y),
                    f32::from(scroll.bounds().origin.y),
                    f32::from(scroll.offset().y),
                );
                let moved = top.get().is_none_or(|old| (old - now_top).abs() > MEASURE_EPSILON_PX);
                if moved {
                    top.set(Some(now_top));
                }
                let now_scrolled = -f32::from(scroll.offset().y);
                let now_viewport = f32::from(scroll.bounds().size.height);
                let resized = (now_viewport - viewport_h).abs() > MEASURE_EPSILON_PX;
                let clamped = (now_scrolled - scrolled).abs() > MEASURE_EPSILON_PX
                    && visible_rows(Some(now_top), now_scrolled, now_viewport, row_h, grid_h, total_rows) != rows;
                if moved || resized || clamped {
                    let view = view.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .w_full()
            .h(px(grid_h))
            .pt(px(pad))
            .child(fit.render(cards))
            .child(measure)
            .into_any_element()
    }
}

thread_local! {
    /// Each chip strip's scroll and drag state, by key (one Studio window).
    static STRIPS: std::cell::RefCell<std::collections::HashMap<&'static str, HStrip>> = Default::default();
}

/// The strip state for `key`.
pub fn strip(key: &'static str) -> HStrip {
    STRIPS.with(|m| m.borrow_mut().entry(key).or_default().clone())
}

/// A row of chips (filters, categories) that fits its width: on a wide
/// column, equal chips on balanced rows that use the whole width and line
/// up with the card grids under them; on a narrow one, a horizontal strip
/// that scrolls with the wheel, a drag or its chevrons, so no chip is ever
/// out of reach. Give the chips `.justify_center()`; the strip keeps them
/// at their own width. `height` is the chips' height.
pub fn chips(avail: f32, key: &'static str, height: f32, items: Vec<AnyElement>, p: &MandaraPalette) -> AnyElement {
    if avail >= CHIP_STRIP_BELOW_PX {
        let n = items.len();
        return fit(avail, CHIP_GRID).balanced(n).render(items);
    }
    let strip = strip(key);
    let row = strip.row(key).row().items_center().gap(px(CHIP_GRID.gap)).h(px(height)).children(items.into_iter().map(|c| div().flex_none().child(c)));
    strip.with_chevrons(key, row, height, p)
}

/// Two side-by-side sections that stack into one column below `min_each`
/// per section (or when the page stacks its rows).
pub fn pair(avail: f32, min_each: f32, gap: f32, first: impl IntoElement, second: impl IntoElement) -> AnyElement {
    fit(avail, CardGrid { min_w: min_each, max_w: f32::MAX, gap }).at_most(2).render([first.into_any_element(), second.into_any_element()])
}

/// Which of two columns each item goes to (0 or 1), in order, so the
/// columns' total weights stay as even as possible.
pub fn two_columns(weights: &[usize]) -> Vec<usize> {
    let mut totals = [0usize; 2];
    weights
        .iter()
        .map(|w| {
            let side = usize::from(totals[1] < totals[0]);
            totals[side] += w + 1;
            side
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_columns_balance_by_weight() {
        assert_eq!(two_columns(&[5, 2, 2, 1]), [0, 1, 1, 0]);
        assert_eq!(two_columns(&[1, 1]), [0, 1]);
        assert!(two_columns(&[]).is_empty());
    }

    const SPEC: CardGrid = CardGrid { min_w: 200.0, max_w: 300.0, gap: 10.0 };

    fn row_w(f: &GridFit) -> f32 {
        f.card_w * f.cols as f32 + f.gap * (f.cols - 1) as f32
    }

    #[test]
    fn fills_the_row_exactly() {
        for avail in [200.0, 333.3, 419.0, 640.0, 853.33, 1000.0] {
            let f = fit(avail, SPEC);
            assert!(f.card_w >= SPEC.min_w - 0.01 || f.cols == 1, "{avail}: {f:?}");
            assert!(f.card_w <= SPEC.max_w + 0.01, "{avail}: {f:?}");
            if f.card_w < SPEC.max_w {
                assert!((row_w(&f) - avail).abs() < 0.01, "{avail}: {f:?}");
            }
            assert!(row_w(&f) <= avail + 0.01, "{avail}: overflows {f:?}");
        }
    }

    #[test]
    fn never_stretches_past_the_maximum() {
        // One column of a 200..300 card on a 390 px column: capped at 300.
        let f = fit(390.0, SPEC);
        assert_eq!(f.cols, 1);
        assert_eq!(f.card_w, 300.0);
        assert_eq!(f.width, 300.0);
        // Ultra-wide: more columns, never wider cards.
        assert!(fit(5000.0, SPEC).card_w <= SPEC.max_w);
    }

    #[test]
    fn narrower_than_one_card_shrinks_it() {
        let f = fit(120.0, SPEC);
        assert_eq!((f.cols, f.card_w), (1, 120.0));
    }

    #[test]
    fn balanced_rows() {
        let tiles = CardGrid { min_w: 220.0, max_w: 1000.0, gap: 12.0 };
        assert_eq!(fit(1000.0, tiles).balanced(4).cols, 4);
        assert_eq!(fit(720.0, tiles).balanced(4).cols, 2, "3 + 1 becomes 2 × 2");
        assert_eq!(fit(400.0, tiles).balanced(4).cols, 1);
        let chips = CardGrid { min_w: 80.0, max_w: 120.0, gap: 6.0 };
        assert_eq!(fit(600.0, chips).balanced(11).cols, 6, "6 + 5, not 7 + 4");
        assert_eq!(fit(600.0, TAG_GRID).at_most(TAG_GRID_COLS).balanced(9).cols, 3);
    }

    /// Every Studio grid widens its cards enough that a row of two or more
    /// never hits the maximum (only a lone column can be capped).
    #[test]
    fn token_grids_fill_their_rows() {
        for (name, g) in [
            ("THEME", THEME_GRID),
            ("PLUGIN", PLUGIN_GRID),
            ("STORE_CARD", STORE_CARD_GRID),
            ("REMOVED", REMOVED_GRID),
            ("USER", USER_GRID),
            ("AVATAR_PRESET", AVATAR_PRESET_GRID),
            ("LANGUAGE", LANGUAGE_GRID),
            ("BAR_PRESET", BAR_PRESET_GRID),
            ("GREETER_THEME", GREETER_THEME_GRID),
            ("TAG", TAG_GRID),
            ("LAYOUT_CHIP", LAYOUT_CHIP_GRID),
            ("STAT_TILE", STAT_TILE_GRID),
            ("LOCAL_CARD", LOCAL_CARD_GRID),
            ("PANEL", PANEL_GRID),
            ("ICON_TILE", ICON_TILE_GRID),
            ("CHIP", CHIP_GRID),
        ] {
            assert!(g.max_w >= 1.5 * g.min_w + g.gap, "{name}_GRID: max_w must be ≥ 1.5 × min_w + gap");
            let mut w = g.min_w;
            while w < 3000.0 {
                let f = fit(w, g);
                if f.cols > 1 {
                    assert!((row_w(&f) - w).abs() < 0.01, "{name}_GRID at {w}: ragged {f:?}");
                }
                w += 7.3;
            }
        }
    }

    #[test]
    fn page_metrics_match_the_frame() {
        let narrow = PageMetrics::for_width(760.0);
        assert!(narrow.rail && !narrow.stack_rows);
        assert!(PageMetrics::for_width(600.0).stack_rows);
        assert_eq!(narrow.column_w, 760.0 - RAIL_W_PX - 2.0 * GUTTER_MEDIUM_PX);
        let wide = PageMetrics::for_width(2560.0);
        assert!(!wide.rail && !wide.stack_rows);
        assert_eq!(wide.column_w, PAGE_MAX_W_PX);
        let frame = mandara_config::studio::StudioLook::Telemetry.appearance().frame;
        let metrics = PageMetrics::with_frame(1200.0, Some(&frame));
        assert_eq!(metrics.column_w, 1200.0 - 2.0 * (frame.inset + frame.border + frame.sidebar_inset) - frame.sidebar_width - 2.0 * metrics.gutter);
    }

    #[test]
    fn every_studio_frame_keeps_grids_inside_narrow_and_wide_windows() {
        for look in mandara_config::studio::StudioLook::ALL {
            let frame = look.appearance().frame;
            for width in [600.0, 780.0, 1200.0, 2560.0] {
                let page = PageMetrics::with_frame(width, Some(&frame));
                let occupied = 2.0 * (frame.inset + frame.border + frame.sidebar_inset + page.gutter)
                    + super::super::studio_frame::sidebar_width(Some(&frame), page.rail)
                    + page.column_w;
                assert!(occupied <= width, "{look:?} at {width}: {occupied}");
                for spec in [THEME_GRID, ICON_TILE_GRID, CHIP_GRID] {
                    assert!(fit(page.column_w, spec).balanced(9).width <= page.column_w);
                }
            }
        }
    }
}
