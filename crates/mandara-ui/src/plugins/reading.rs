//! A text shown whole: a hadith, a verse or a reminder from its first word
//! to its last, in one scrolling view.
//!
//! [`view`] sets the content in a bounded scroller: short texts take the
//! room they need, long ones scroll. Nothing is folded, shortened or
//! continued elsewhere, so what follows on the screen is never mistaken for
//! the rest of the text:
//!
//! * a soft fade at an edge says there is more that way, and the kit's
//!   scroll bar shows while it moves. A view never ends in the blank between
//!   the words and their meaning: the meaning's first line shows in the fade
//!   ([`Page::words`], [`Page::then`]);
//! * another item starts at its top ([`Page`] follows the item's key);
//! * the wheel moves the text first; at either end it moves the surface
//!   around it (a page, the sidebar). The arrow keys, Page Up / Down, Home
//!   and End move it when it is focused;
//! * [`end_mark`] closes the text: a rule on either side of what ended.
//!
//! What names the text (its reference and collection) and what leads away
//! from it (previous, next) belong outside the scroller, where they stay in
//! sight ([`nav`]).
//!
//! The state lives with the surface while it is drawn (GPUI keyed state).
//! The wrapped text is kept there too ([`crate::bidi::Kept`]): scrolling
//! shapes nothing. Nothing animates and nothing waits on a timer beyond the
//! scroll bar's own fade.

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::{Color, MandaraPalette};

use crate::bidi::{Bidi as _, Kept};
use crate::icons::icon;
use crate::kit::{text, tokens};
use crate::scrollbar::{ScrollbarState, overlay_scrollbar};

/// Room at either side of the text for the scroll bar's thumb.
pub(crate) const GUTTER_PX: f32 = 10.0;
/// How tall the fade at an edge is, at most this share of the view.
const FADE_PX: f32 = 36.0;
const FADE_SHARE: f32 = 0.25;
/// The fade grows with what is hidden behind it, so it never pops in.
const FADE_FULL_AFTER_PX: f32 = 24.0;
/// Less than this left to scroll counts as arrived.
const REST_PX: f32 = 1.0;
/// Arrow keys move this far; Page Up / Down leave this much in sight.
const KEY_STEP_PX: f32 = 48.0;
const PAGE_OVERLAP_PX: f32 = 40.0;
/// Room a reading page always leaves on the screen around its panel (the
/// bar and the gaps), so its own controls stay in sight on a short screen.
const SCREEN_MARGIN_PX: f32 = 96.0;
/// A text's view is never shorter than this.
const VIEW_MIN_PX: f32 = 120.0;
/// A text that is only this much taller than its view (a last line and the
/// end mark) is shown whole instead of being cut there.
const SPARE_PX: f32 = 56.0;
/// The most a view grows so that the first line after the words shows.
const PEEK_PX: f32 = 96.0;
/// The blank a line of the words has under its letters: a view that ends in
/// it already looks as if the text were over.
const LEADING_PX: f32 = 16.0;
/// The end mark's rules.
const RULE_ALPHA: f32 = 0.35;

/// One surface's text: where it is scrolled to and its wrapped paragraphs.
#[derive(Clone)]
pub(crate) struct Page {
    /// The item shown (its key, hashed).
    key: u64,
    handle: ScrollHandle,
    /// Where the wheel last left it (0 at the top, negative below).
    rest: Rc<Cell<f32>>,
    /// How tall the whole text was when it was last painted (0: not yet).
    whole: Rc<Cell<f32>>,
    /// Where in it the words end and the first line after them ends.
    next: Rc<Cell<(f32, f32)>>,
    bar: Rc<ScrollbarState>,
    kept: Kept,
}

impl Page {
    fn new(key: u64) -> Self {
        Self { key, handle: ScrollHandle::new(), rest: Rc::default(), whole: Rc::default(), next: Rc::default(), bar: ScrollbarState::new(), kept: Kept::default() }
    }

    /// Another item starts at its top, with nothing kept of the last one.
    fn follow(&mut self, key: u64) {
        if self.key != key {
            *self = Self::new(key);
        }
    }

    /// A paragraph of this text; put it in a styled container (font, size,
    /// line height, alignment).
    pub(crate) fn paragraph(&self, words: &str) -> AnyElement {
        crate::bidi::reading_paragraph(words, &self.kept)
    }

    /// `el` holds the words themselves (the Arabic).
    pub(crate) fn words(&self, el: Div) -> Div {
        self.measured(el, |(_, line), _, bottom, _| (bottom, line))
    }

    /// `el` is the first thing to read after the words (their meaning).
    pub(crate) fn then(&self, el: Div) -> Div {
        self.measured(el, |(words, _), top, bottom, line| (words, bottom.min(top + line)))
    }

    /// Keeps what `place` makes of `el`'s top, bottom and line height, in px
    /// from the top of the text.
    fn measured(&self, el: Div, place: fn((f32, f32), f32, f32, f32) -> (f32, f32)) -> Div {
        let (handle, next) = (self.handle.clone(), self.next.clone());
        let mark = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let start = handle.bounds().top() + handle.offset().y;
                next.set(place(next.get(), f32::from(bounds.top() - start), f32::from(bounds.bottom() - start), f32::from(window.line_height())));
            },
        );
        el.relative().child(mark.absolute().inset_0())
    }
}

/// The page of surface `id` for `item` (any stable key: the reference).
pub(crate) fn page(id: &'static str, item: &str, window: &mut Window, cx: &mut App) -> Page {
    let mut h = DefaultHasher::new();
    item.hash(&mut h);
    let key = h.finish();
    let state = window.use_keyed_state((id, 0usize), cx, |_, _| Page::new(key));
    state.update(cx, |p, _| {
        p.follow(key);
        p.clone()
    })
}

/// The tallest a text may be on a page with `chrome` px of its own around
/// it: `most`, or what this screen leaves.
pub(crate) fn room(most: f32, chrome: f32, window: &Window) -> f32 {
    room_in(most, chrome, f32::from(window.viewport_size().height))
}

fn room_in(most: f32, chrome: f32, screen: f32) -> f32 {
    most.min(screen - SCREEN_MARGIN_PX - PEEK_PX - chrome).max(VIEW_MIN_PX)
}

/// How tall the view of a text `whole` px tall may be, `max_h` wanted. Its
/// words end at `next.0`, the first line after them at `next.1`.
fn reach(whole: f32, max_h: f32, next: (f32, f32)) -> f32 {
    if whole <= max_h {
        return max_h;
    }
    if whole <= max_h + SPARE_PX {
        return whole.ceil();
    }
    let ((words, line), most) = (next, max_h + PEEK_PX);
    let blank = words > 0.0 && (words - LEADING_PX..line).contains(&max_h);
    match blank {
        true if whole <= most => whole.ceil(),
        true if line <= most => line.ceil(),
        _ => max_h,
    }
}

/// `content` whole, in a view at most `max_h` tall (a little more when that
/// is all it takes, or to show that a meaning follows) on surface `id`; its
/// words fade into `ground` (its colour at the top and at the bottom of the
/// view) while there is more that way. The view reaches
/// [`GUTTER_PX`] past its place on both sides (the scroll bar's room) and
/// sets the content back in, so it lines up with what is around it.
pub(crate) fn view(id: &'static str, page: &Page, max_h: f32, ground: (Color, Color), palette: &MandaraPalette, content: Div) -> AnyElement {
    let (wheel, keys, cue) = (page.handle.clone(), page.handle.clone(), page.handle.clone());
    let (from, painted) = (page.rest.clone(), page.rest.clone());
    let (whole, next) = (page.whole.clone(), page.next.clone());
    let given = reach(whole.get(), max_h, next.get());
    let scroller = div()
        .id((id, 1usize))
        .w_full()
        .max_h(px(given))
        .overflow_y_scroll()
        .track_scroll(&page.handle)
        .tab_index(0)
        // GPUI scrolls every scroller under the pointer; the wheel belongs
        // to the text until it has reached that end. This runs after the
        // text's own scrolling, so where it was comes from `rest`.
        .on_scroll(move |ev, window, cx| {
            let step = f32::from(ev.delta.pixel_delta(window.line_height()).y);
            let max = f32::from(wheel.max_offset().y);
            let before = from.replace(f32::from(wheel.offset().y).clamp(-max, 0.0));
            if moves(before, step, max) {
                cx.stop_propagation();
            }
        })
        .on_key_down(move |ev, window, cx| {
            if ev.keystroke.modifiers.modified() {
                return;
            }
            let (max, seen) = (f32::from(keys.max_offset().y), f32::from(keys.bounds().size.height));
            let now = -f32::from(keys.offset().y);
            if let Some(to) = key_target(&ev.keystroke.key, now, seen, max) {
                keys.set_offset(point(keys.offset().x, px(-to)));
                window.refresh();
                cx.stop_propagation();
            }
        })
        .child(content.w_full().px(px(GUTTER_PX)));
    let fades = canvas(
        // After the scroller, so it reads this very frame's position.
        |_, _, _| {},
        move |bounds, (), window, _| {
            let max = f32::from(cue.max_offset().y);
            let scrolled = -f32::from(cue.offset().y);
            painted.set(-scrolled);
            // Known only once it is laid out: the next frame gives it the
            // little more it needs.
            whole.set(f32::from(bounds.size.height) + max);
            if reach(whole.get(), max_h, next.get()) != given {
                window.on_next_frame(|window, _| window.refresh());
            }
            paint_cues(bounds, (scrolled, max - scrolled), ground, window);
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(px(GUTTER_PX))
    .right(px(GUTTER_PX));
    div().relative().flex_none().mx(px(-GUTTER_PX)).child(scroller).child(fades).child(overlay_scrollbar(&page.handle, &page.bar, palette)).into_any_element()
}

/// The tallest a text is on a small surface (a sidebar card, the step's
/// evidence) before it scrolls there.
const COMPACT_MAX_PX: f32 = 220.0;

/// The paragraphs `texts` (each in its styled container) whole on a small
/// surface: up to [`COMPACT_MAX_PX`] tall, then scrolling in place, closed
/// by `end`; `open` (the way into the reader) stays under it, beside what is
/// left out here (`aside`, see [`chain_note`]).
#[expect(clippy::too_many_arguments, reason = "a surface needs its id, its item, its look and its way on; bundling them would only rename the list")]
pub(crate) fn compact(id: &'static str, item: &str, texts: impl IntoIterator<Item = (Div, String)>, end: &'static str, tint: Color, ground: Color, aside: bool, open: AnyElement, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let page = page(id, item, window, cx);
    let content = div().flex().flex_col().gap(px(tokens::XS)).children(texts.into_iter().enumerate().map(|(n, (style, words))| {
        let text = style.w_full().child(page.paragraph(&words));
        if n == 0 { page.words(text) } else { page.then(text) }
    })).child(end_mark(end, tint, palette));
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(tokens::XS))
        .child(view(id, &page, COMPACT_MAX_PX, (ground, ground), palette, content))
        .child(div().w_full().row().items_center().justify_end().gap(px(tokens::SM)).when(aside, |el| el.child(div().flex_1().min_w(px(0.0)).child(chain_note(palette)))).child(div().flex_none().child(open)))
        .into_any_element()
}

/// Says that these words begin after their narrators, wherever a hadith is
/// shown without its chain: nothing of the hadith itself is missing.
pub(crate) fn chain_note(palette: &MandaraPalette) -> Div {
    div().text_size(px(text::LABEL)).text_color(palette.on_surface_variant.hsla()).child(t(CHAIN_NOTE))
}

/// The way to a hadith's chain of narrators, and with it `shown` the way
/// back, over its words: they begin after it.
pub(crate) fn chain_toggle(id: &'static str, shown: bool, tint: Color, on_activate: impl Fn(&mut App) + 'static) -> AnyElement {
    let label = if shown { t("Hide the chain of narrators") } else { t("Show the chain of narrators") };
    let on_activate = Rc::new(on_activate);
    let on_key = on_activate.clone();
    div()
        .id(id)
        .tab_index(0)
        .aria_label(SharedString::from(label))
        .row()
        .items_center()
        .gap(px(tokens::XS))
        .cursor_pointer()
        .text_size(px(text::LABEL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint.hsla())
        .child(icon(if shown { "eye-off" } else { "eye" }, text::LABEL + 1.0, tint))
        .child(label)
        .on_click(move |_, _, cx| on_activate(cx))
        .on_key_down(move |event, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.keystroke.modifiers.modified() {
                on_key(cx);
                cx.stop_propagation();
            }
        })
        .into_any_element()
}

/// [`chain_note`]'s words, for the surfaces drawn elsewhere (desktop
/// widgets, images).
pub(crate) const CHAIN_NOTE: &str = tk("Chain of narrators not shown");

/// Whether a wheel step of `step` px (positive: up) from `offset` (0 at the
/// top, `-max` at the end) moves the text at all.
fn moves(offset: f32, step: f32, max: f32) -> bool {
    if step > 0.0 { offset < -REST_PX } else { step < 0.0 && offset > REST_PX - max }
}

/// Where `key` scrolls a text `seen` px of which are in sight, from `now`
/// (0 at the top, `max` at the end); `None` when it is not a scroll key or
/// there is nowhere to go.
fn key_target(key: &str, now: f32, seen: f32, max: f32) -> Option<f32> {
    let screen = (seen - PAGE_OVERLAP_PX).max(KEY_STEP_PX);
    let to = match key {
        "down" => now + KEY_STEP_PX,
        "up" => now - KEY_STEP_PX,
        "pagedown" | "space" => now + screen,
        "pageup" => now - screen,
        "home" => 0.0,
        "end" => max,
        _ => return None,
    };
    let to = to.clamp(0.0, max.max(0.0));
    ((to - now).abs() > REST_PX).then_some(to)
}

/// The same cue over a virtualized list (the Qur'an's reader): its edges
/// fade into `ground` while there is more that way. Lay it over the list.
/// A row that starts right at the top is whole, so nothing dims its first
/// line (a verse just opened).
pub(crate) fn list_cue(list: &gpui::ListState, ground: Color) -> impl IntoElement + use<> {
    let list = list.clone();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let max = f32::from(list.max_offset_for_scrollbar().y);
            let scrolled = -f32::from(list.scroll_px_offset_for_scrollbar().y);
            let above = if f32::from(list.logical_scroll_top().offset_in_item) <= REST_PX { 0.0 } else { scrolled };
            paint_cues(bounds, (above, max - scrolled), (ground, ground), window);
        },
    )
    .absolute()
    .inset_0()
}

/// The fades of a view with `hidden` px of text above and below what is in
/// sight.
fn paint_cues(bounds: Bounds<Pixels>, hidden: (f32, f32), ground: (Color, Color), window: &mut Window) {
    let h = FADE_PX.min(f32::from(bounds.size.height) * FADE_SHARE);
    for (bottom, hidden, ground) in [(false, hidden.0, ground.0), (true, hidden.1, ground.1)] {
        let strength = cue_strength(hidden);
        if strength > 0.0 {
            paint_fade(bounds, h, bottom, ground.with_alpha(ground.alpha() * strength), window);
        }
    }
}

/// How strong the fade over `hidden` px of text is (0: nothing there).
fn cue_strength(hidden: f32) -> f32 {
    if hidden <= REST_PX { 0.0 } else { (hidden / FADE_FULL_AFTER_PX).min(1.0) }
}

/// Where a fade `h` tall lies at the top or bottom edge of `bounds`. A clip
/// shows every device pixel it touches while a fill rounds to the nearest, so
/// the fade reaches to the end of the pixel its edge falls in: a view
/// scrolled to between two pixels would show a row of its words under it.
fn fade_area(bounds: Bounds<Pixels>, h: f32, bottom: bool, scale: f32) -> Bounds<Pixels> {
    let (top, end) = if bottom {
        (bounds.bottom() - px(h), px((f32::from(bounds.bottom()) * scale).ceil() / scale))
    } else {
        (px((f32::from(bounds.top()) * scale).floor() / scale), bounds.top() + px(h))
    };
    Bounds::from_corners(point(bounds.left(), top), point(bounds.right(), end))
}

/// A fade `h` tall at the top or bottom edge of `bounds`, from nothing to
/// `ground` at the edge.
fn paint_fade(bounds: Bounds<Pixels>, h: f32, bottom: bool, ground: Color, window: &mut Window) {
    let area = fade_area(bounds, h, bottom, window.scale_factor());
    let (from, to) = if bottom { (ground.with_alpha(0.0), ground) } else { (ground, ground.with_alpha(0.0)) };
    window.paint_quad(fill(area, linear_gradient(180.0, linear_color_stop(from.hsla(), 0.0), linear_color_stop(to.hsla(), 1.0))));
}

/// Where a text ends: `label` ("End of the hadith") between two rules.
pub(crate) fn end_mark(label: impl Into<SharedString>, tint: Color, palette: &MandaraPalette) -> AnyElement {
    let rule = || div().flex_1().h(px(1.0)).bg(tint.with_alpha(RULE_ALPHA).hsla());
    div()
        .w_full()
        .pt(px(tokens::SM))
        .row()
        .items_center()
        .gap(px(tokens::SM + 2.0))
        .child(rule())
        .child(div().flex_none().text_size(px(text::LABEL)).text_color(palette.on_surface_variant.hsla()).child(label.into()))
        .child(rule())
        .into_any_element()
}

/// One side of [`nav`]: what it goes to ("Next hadith") and how.
pub(crate) type Go = (SharedString, Rc<dyn Fn(&mut App)>);

/// The way to the neighbours of a text, under it and outside its scroller:
/// each side names what it opens, `middle` sits between them (`#104 of
/// 230`). A side with nowhere to go stays empty: paging never wraps.
pub(crate) fn nav(id: &'static str, prev: Option<Go>, next: Option<Go>, middle: Option<AnyElement>, tint: Color, palette: &MandaraPalette) -> AnyElement {
    let side = |n: usize, start: bool, go: Option<Go>| {
        let button = go.map(|(label, go)| {
            let glyph = crate::bidi::dir_icon(if start { "chevron-left" } else { "chevron-right" });
            // The arrow stands on the side it points to.
            let button = super::panel_fx::pill_button((id, n), start.then_some(glyph), label, tint, palette, move |_, cx| go(cx));
            if start { button } else { button.child(icon(glyph, super::panel_fx::PILL_ICON_PX, tint)) }
        });
        div().flex_1().min_w(px(0.0)).row().when(!start, |el| el.justify_end()).when_some(button, |el, b| el.child(b))
    };
    div()
        .w_full()
        .flex_none()
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .child(side(0, true, prev))
        .when_some(middle, |el, m| el.child(div().flex_none().child(m)))
        .child(side(1, false, next))
        .into_any_element()
}

/// A small focusable text link with a reading-direction chevron (e.g.
/// "Open in the reader"), in `tint`.
pub(crate) fn link(id: &'static str, label: impl Into<SharedString>, tint: Color, on_activate: impl Fn(&mut App) + 'static) -> AnyElement {
    let label = label.into();
    let on_activate = Rc::new(on_activate);
    let on_key = on_activate.clone();
    div()
        .id(id)
        .tab_index(0)
        .aria_label(label.clone())
        .row()
        .items_center()
        .gap(px(tokens::XS))
        .cursor_pointer()
        .text_size(px(text::LABEL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint.hsla())
        .child(label)
        .child(icon(crate::bidi::dir_icon("chevron-right"), text::LABEL + 1.0, tint))
        .on_click(move |_, _, cx| {
            on_activate(cx);
            cx.stop_propagation();
        })
        .on_key_down(move |event, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.keystroke.modifiers.modified() {
                on_key(cx);
                cx.stop_propagation();
            }
        })
        .into_any_element()
}

/// The line of an Arabic list row (em): marks and tails stay inside it.
const LIST_LINE: f32 = 2.4;
/// What a row's line has too much above and below its letters (em), by
/// where the font sets them: a Qur'an font keeps its room above.
pub(super) const SCRIPTURE_TRIM: (f32, f32) = (0.4, 0.1);
pub(super) const HADITH_TRIM: (f32, f32) = (0.1, 0.4);

/// One line of `text` for a list row, right to left, ending on a whole word
/// with an ellipsis when there is more: it is a way in, not the text.
pub(super) fn list_line(text: &str, font: &SharedString, size: f32, trim: (f32, f32)) -> Div {
    div()
        .w_full()
        .flex_none()
        .h(px(size * LIST_LINE))
        .mt(px(-size * trim.0))
        .mb(px(-size * trim.1))
        .overflow_hidden()
        .line_clamp(1)
        .font_family(font.clone())
        .text_size(px(size))
        .line_height(px(size * LIST_LINE))
        .text_right()
        .child(crate::bidi::paragraph(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn another_text_starts_at_its_top() {
        let mut p = Page::new(1);
        p.handle.set_offset(point(px(0.0), px(-240.0)));
        p.follow(1);
        assert_eq!(p.handle.offset().y, px(-240.0), "the same text keeps its place");
        p.follow(2);
        assert_eq!(p.handle.offset().y, px(0.0));
    }

    #[test]
    fn the_wheel_moves_the_text_until_its_end_then_what_is_around_it() {
        // At the top of 300 px more: down moves the text, up the page.
        assert!(moves(0.0, -30.0, 300.0) && !moves(0.0, 30.0, 300.0));
        assert!(moves(-150.0, -30.0, 300.0) && moves(-150.0, 30.0, 300.0));
        assert!(!moves(-300.0, -30.0, 300.0) && moves(-300.0, 30.0, 300.0));
        // A text that fits never holds the wheel; nor does a sideways one.
        assert!(!moves(0.0, -30.0, 0.0) && !moves(0.0, 30.0, 0.0) && !moves(-150.0, 0.0, 300.0));
    }

    #[test]
    fn keys_reach_every_line_and_stop_at_the_ends() {
        assert_eq!(key_target("down", 0.0, 400.0, 900.0), Some(KEY_STEP_PX));
        assert_eq!(key_target("pagedown", 0.0, 400.0, 900.0), Some(360.0));
        assert_eq!(key_target("pagedown", 800.0, 400.0, 900.0), Some(900.0));
        assert_eq!(key_target("end", 0.0, 400.0, 900.0), Some(900.0));
        assert_eq!(key_target("home", 500.0, 400.0, 900.0), Some(0.0));
        assert_eq!(key_target("up", 0.0, 400.0, 900.0), None);
        assert_eq!(key_target("end", 0.0, 400.0, 0.0), None, "nothing to scroll");
        assert_eq!(key_target("a", 0.0, 400.0, 900.0), None);
    }

    #[test]
    fn the_fade_shows_only_where_words_are_hidden() {
        assert_eq!(cue_strength(0.0), 0.0);
        assert_eq!(cue_strength(0.5), 0.0);
        assert!(cue_strength(12.0) > 0.0 && cue_strength(12.0) < 1.0);
        assert_eq!(cue_strength(500.0), 1.0);
    }

    /// The words show in every device pixel the view touches; so must the
    /// fade over them, wherever the view stands.
    #[test]
    fn no_row_of_words_shows_past_the_fade() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0_f32] {
            for step in 0..40_u8 {
                let bounds = Bounds::new(point(px(10.0), px(80.0 + f32::from(step) * 0.17)), size(px(300.0), px(220.3)));
                let (top, bottom) = (f32::from(bounds.top()) * scale, f32::from(bounds.bottom()) * scale);
                let above = f32::from(fade_area(bounds, 36.0, false, scale).top()) * scale;
                let below = f32::from(fade_area(bounds, 36.0, true, scale).bottom()) * scale;
                assert_eq!((above.round(), below.round()), (top.floor(), bottom.ceil()), "at {step}, scale {scale}");
            }
        }
    }

    #[test]
    fn a_text_is_not_cut_for_its_last_line() {
        let reach = |whole, max_h| super::reach(whole, max_h, (0.0, 0.0));
        assert_eq!(reach(0.0, 220.0), 220.0);
        assert_eq!(reach(180.0, 220.0), 220.0);
        // A last line and the end mark: whole, and it stays so.
        assert_eq!(reach(262.4, 220.0), 263.0);
        assert_eq!(reach(263.0, 220.0), 263.0);
        // A long one scrolls.
        assert_eq!(reach(220.0 + SPARE_PX + 1.0, 220.0), 220.0);
        let mut p = Page::new(1);
        p.whole.set(262.4);
        p.next.set((200.0, 240.0));
        p.follow(2);
        assert_eq!((p.whole.get(), p.next.get()), (0.0, (0.0, 0.0)), "another text is measured anew");
    }

    /// The words fill the view to its edge and the meaning begins below it:
    /// a blank strip would say that this is all.
    #[test]
    fn a_view_shows_that_a_meaning_follows_the_words() {
        // The words end right at the edge, a little under it or over it.
        for end in [340.0, 330.0, 300.0, 340.0 + LEADING_PX] {
            assert_eq!(reach(700.0, 340.0, (end, end + 76.4)), (end + 76.4_f32).ceil().max(340.0), "{end}");
        }
        // With the meaning's one line and the end mark, all of it.
        assert_eq!(reach(430.0, 340.0, (338.0, 398.0)), 430.0);
        // The words go on, or the meaning is in sight: nothing to add.
        assert_eq!(reach(900.0, 340.0, (600.0, 676.0)), 340.0);
        assert_eq!(reach(900.0, 340.0, (200.0, 276.0)), 340.0);
        // Never past the room that is kept for it.
        assert_eq!(reach(900.0, 340.0, (338.0, 340.0 + PEEK_PX + 1.0)), 340.0);
    }

    #[test]
    fn a_short_screen_keeps_the_controls_in_sight() {
        assert_eq!(room_in(460.0, 300.0, 1440.0), 460.0);
        assert_eq!(room_in(460.0, 300.0, 768.0), 768.0 - SCREEN_MARGIN_PX - PEEK_PX - 300.0);
        assert_eq!(room_in(460.0, 300.0, 200.0), VIEW_MIN_PX);
    }
}
