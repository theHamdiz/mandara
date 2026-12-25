//! A text longer than its widget: the whole of it laid out once, shown a
//! window at a time and scrolled by whole lines. A widget never cuts a
//! verse or a hadith short nor turns it into parts: what fits is shown
//! whole ([`place`]); what doesn't scrolls in place, with a slim position
//! mark beside it and a line that says so, and a click opens it in full.
//!
//! Rows move by whole lines, so none is ever drawn half (no clipping), and
//! a step repaints the kept layout without wrapping the text again.

use mandara_i18n::tk;

use super::jannah::lines_block;
use super::lingo::Lingo;
use super::layout::{face, Composition, InkRole, Mark, MarkKind, Measure, TextStyle};

/// Rows a wheel step moves.
pub const STEP_ROWS: usize = 2;
/// The position mark: width, shortest length, its distance from the text
/// and the strength of its track and thumb.
const BAR_W: f32 = 3.0;
const BAR_MIN_H: f32 = 24.0;
const BAR_GAP: f32 = 12.0;
const TRACK_ALPHA: f32 = 0.16;
const THUMB_ALPHA: f32 = 0.7;
/// The line under the card sits this much of its height lower.
const CUE_GAP: f32 = 0.4;
/// The end row sits this much of its height below the text.
const END_GAP: f32 = 0.6;
/// Rounding slack when rows are fitted into the window.
const FIT_EPSILON: f32 = 0.5;

/// The rows of a text and the window they scroll in (composition px).
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    /// One mark per row, from the window's top down, as if it had no end.
    rows: Vec<Mark>,
    /// The window's top and height.
    top: f32,
    height: f32,
    /// Where the position mark stands, and its scale.
    bar_x: f32,
    k: f32,
    /// How many of the composition's marks are not the flow's own.
    fixed: Option<usize>,
}

impl Flow {
    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.top += dy;
        self.bar_x += dx;
        for row in &mut self.rows {
            row.shift(dx, dy);
        }
    }

    /// What the window and the position mark take up, for the size of the
    /// composition.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.bar_x, self.top, self.bar_x + BAR_W * self.k, self.top + self.height)
    }

    fn bottom(&self) -> f32 {
        self.rows.last().map_or(self.top, |r| r.bounds().3)
    }

    /// The furthest first row: the end of the text is in sight there.
    pub fn last_step(&self) -> usize {
        let bottom = self.bottom();
        self.rows.iter().position(|r| bottom - r.bounds().1 <= self.height + FIT_EPSILON).unwrap_or(self.rows.len().saturating_sub(1))
    }

    /// The first row in sight once a finger that went down with `first` on
    /// top has moved `dy` down (negative: up): the text follows it, by whole
    /// rows.
    pub fn dragged(&self, first: usize, dy: f32) -> usize {
        let top = |i: usize| self.rows.get(i).map_or(0.0, |r| r.bounds().1);
        let want = top(first) - dy;
        (0..=self.last_step()).min_by(|a, b| (top(*a) - want).abs().total_cmp(&(top(*b) - want).abs())).unwrap_or(first)
    }

    /// The rows in sight with row `first` on top, and the position mark.
    fn window(&self, first: usize) -> impl Iterator<Item = Mark> + '_ {
        let first = first.min(self.last_step());
        let up = self.rows.get(first).map_or(0.0, |r| r.bounds().1 - self.top);
        let floor = self.top + self.height + FIT_EPSILON;
        let rows = self.rows[first..].iter().take_while(move |r| r.bounds().3 - up <= floor).map(move |r| {
            let mut r = r.clone();
            r.shift(0.0, -up);
            r
        });
        let (w, whole) = (BAR_W * self.k, (self.bottom() - self.top).max(self.height));
        let thumb = (self.height * self.height / whole).max(BAR_MIN_H * self.k).min(self.height);
        let steps = self.last_step().max(1) as f32;
        let y = self.top + (self.height - thumb) * first as f32 / steps;
        let bar = move |y: f32, h: f32| MarkKind::Rect { x: self.bar_x, y, w, h, radius: w / 2.0, width: 0.0 };
        let track = Mark::new(bar(self.top, self.height), InkRole::Fg).dim(TRACK_ALPHA).flat();
        let thumb = Mark::new(bar(y, thumb), InkRole::Accent).dim(THUMB_ALPHA).flat();
        rows.chain([track, thumb])
    }
}

/// Where a text goes: `y` its top, `max` the tallest it may be, `less` how
/// much of that the display has no room for ([`Fit`]), `width` its column and `rtl` the reading direction (the position mark stands at the
/// reading end).
pub struct Room {
    pub y: f32,
    pub max: f32,
    pub less: f32,
    pub width: f32,
    pub rtl: bool,
    pub k: f32,
}

/// Puts `rows` (laid out from 0 to `bottom`) into `room`: whole into `marks`
/// when they fit, otherwise as a [`Flow`] that closes with the row `end`
/// lays out at the height it is given. Returns the bottom.
pub fn place(mut rows: Vec<Mark>, bottom: f32, room: &Room, end: impl FnOnce(f32) -> Mark, marks: &mut Vec<Mark>) -> (f32, Option<Flow>) {
    let fits = room.less <= 0.0 && bottom <= room.max + FIT_EPSILON;
    if !fits {
        rows.push(end(bottom));
    }
    let height = if room.less > 0.0 { cut(&rows, bottom.min(room.max) - room.less) } else { room.max };
    let moved = rows.into_iter().map(|mut r| {
        r.shift(0.0, room.y);
        r
    });
    if fits {
        marks.extend(moved);
        return (room.y + bottom, None);
    }
    let gap = BAR_GAP * room.k;
    let bar_x = if room.rtl { -gap - BAR_W * room.k } else { room.width + gap };
    (room.y + height, Some(Flow { rows: moved.collect(), top: room.y, height, bar_x, k: room.k, fixed: None }))
}

/// The height of the whole rows that fit in `want`; at least as many as a
/// wheel step moves, or some would never be in sight.
fn cut(rows: &[Mark], want: f32) -> f32 {
    let top = rows.first().map_or(0.0, |r| r.bounds().1);
    let least = rows.windows(STEP_ROWS).map(|r| r[STEP_ROWS - 1].bounds().3 - r[0].bounds().1).fold(0.0, f32::max);
    let whole = rows.iter().map(|r| r.bounds().3 - top).take_while(|h| *h <= want + FIT_EPSILON).last();
    whole.unwrap_or(0.0).max(least)
}

/// How a card is made to fit its display: first with fewer rows of its text
/// in sight, then, when two rows are too many, smaller as a whole.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Fit {
    /// Of the size asked for.
    pub scale: f32,
    /// Taken off the height of the text, composition px.
    pub less: f32,
    /// The height of the scrolling card this came from.
    was: Option<f32>,
}

/// Layouts tried at most: one shows by how much a card is too tall, the next
/// ones what the position mark's line adds and that no row is left to give.
pub const FIT_TRIES: usize = 8;
/// A card turned further than this (sine or cosine) gets no shorter on that
/// side by losing rows.
const FIT_LEAN: f32 = 0.2;
/// Scaled down a hair more than needed: line heights are whole pixels.
const FIT_SLACK: f32 = 0.99;

impl Fit {
    pub const WHOLE: Self = Self { scale: 1.0, less: 0.0, was: None };

    /// The next try for a card of `height` with (`scrolls`) or without a
    /// scrolling text, that took `outer` once turned by `degrees`, where
    /// there is `room`. `None`: it fits.
    pub fn next(self, height: f32, scrolls: bool, degrees: f32, outer: (f32, f32), room: (f32, f32)) -> Option<Self> {
        let over = (outer.0 - room.0, outer.1 - room.1);
        if over.0 <= FIT_EPSILON && over.1 <= FIT_EPSILON || room.0 <= 0.0 || room.1 <= 0.0 {
            return None;
        }
        // It had rows to give the last time, or hasn't been asked yet.
        let gives = if scrolls { self.was.is_none_or(|was| height < was - FIT_EPSILON) } else { self.less <= 0.0 };
        let (sin, cos) = degrees.to_radians().sin_cos();
        // What the rows must lose for one side, if they can.
        let rows = |over: f32, lean: f32| {
            if over <= FIT_EPSILON { Some(0.0) } else { (gives && lean.abs() > FIT_LEAN).then(|| over / lean.abs()) }
        };
        match (rows(over.0, sin), rows(over.1, cos)) {
            (Some(a), Some(b)) => Some(Self { less: self.less + a.max(b), was: scrolls.then_some(height), ..self }),
            (a, b) => {
                let share = |fits: bool, room: f32, outer: f32| if fits { 1.0 } else { room / outer * FIT_SLACK };
                let by = share(a.is_some(), room.0, outer.0).min(share(b.is_some(), room.1, outer.1));
                Some(Self { scale: self.scale * by, less: self.less * by, was: None })
            }
        }
    }
}

/// The last row of a scrolling text: `label` ("End of the hadith") under
/// the rows that end at `y`.
pub fn end_row(label: &str, st: &TextStyle, width: f32, align: f32, y: f32, m: &mut dyn Measure) -> Mark {
    let text = format!("— {label} —");
    // One row on the narrowest card too.
    let mut st = st.clone();
    let (mut w, mut h) = m.measure(&text, &st);
    if w > width && w > 0.0 {
        st.size *= width / w;
        (w, h) = m.measure(&text, &st);
    }
    Mark::new(MarkKind::Text { text, style: st, x: (width - w) * align, y: y + h * END_GAP, w, h }, InkRole::Accent).dim(face::DIM)
}

/// The line under a scrolling text; returns the bottom.
pub fn cue(st: &TextStyle, width: f32, align: f32, mut y: f32, l: &Lingo, marks: &mut Vec<Mark>, m: &mut dyn Measure) -> f32 {
    let text = l.word(tk("Scroll to read on, click to open"));
    y += m.measure(&text, st).1 * CUE_GAP;
    lines_block(&text, st, width, align, InkRole::Accent, 1.0, y, marks, m)
}

/// A line under a card: that these words begin after their narrators;
/// returns the bottom.
pub fn chain_note(st: &TextStyle, width: f32, align: f32, mut y: f32, l: &Lingo, marks: &mut Vec<Mark>, m: &mut dyn Measure) -> f32 {
    let text = l.word(crate::plugins::reading::CHAIN_NOTE);
    y += m.measure(&text, st).1 * CUE_GAP;
    lines_block(&text, st, width, align, InkRole::Fg, face::DIM, y, marks, m)
}

impl Composition {
    /// Shows the flowing text from row `first` on (nothing for a widget
    /// whose text is shown whole).
    pub fn show(&mut self, first: usize) {
        let Some(flow) = self.flow.as_mut() else { return };
        let fixed = *flow.fixed.get_or_insert(self.marks.len());
        self.marks.truncate(fixed);
        self.marks.extend(flow.window(first));
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::style;
    use super::*;
    use mandara_config::desktop_widgets::FontRole;

    const ROW: f32 = 10.0;

    fn rows(n: usize) -> Vec<Mark> {
        let st = style(FontRole::Ui, ROW, face::REGULAR);
        (0..n).map(|i| Mark::new(MarkKind::Text { text: i.to_string(), style: st.clone(), x: 0.0, y: i as f32 * ROW, w: 50.0, h: ROW }, InkRole::Fg)).collect()
    }

    fn room(max: f32) -> Room {
        Room { y: 5.0, max, less: 0.0, width: 100.0, rtl: false, k: 1.0 }
    }

    fn shown(c: &Composition) -> Vec<(usize, f32)> {
        c.marks.iter().filter_map(|m| if let MarkKind::Text { text, y, .. } = &m.kind { Some((text.parse().unwrap(), *y)) } else { None }).collect()
    }

    fn flowing(n: usize, max: f32) -> Composition {
        let mut marks = Vec::new();
        let (bottom, flow) = place(rows(n - 1), (n - 1) as f32 * ROW, &room(max), |y| rows(n).pop().filter(|r| r.bounds().1 == y).unwrap(), &mut marks);
        assert_eq!(bottom, 5.0 + max);
        Composition { marks, flow, ..Composition::default() }
    }

    #[test]
    fn a_text_that_fits_is_whole_and_still() {
        let mut marks = Vec::new();
        let (bottom, flow) = place(rows(4), 40.0, &room(40.0), |_| unreachable!("it fits"), &mut marks);
        assert_eq!((bottom, flow, marks.len()), (45.0, None, 4));
        let mut c = Composition { marks, ..Composition::default() };
        c.show(3);
        assert_eq!(c.marks.len(), 4);
    }

    #[test]
    fn a_long_text_follows_the_finger() {
        let c = flowing(23, 42.0);
        let flow = c.flow.as_ref().unwrap();
        // Up: on through the text, by the rows the finger covered.
        assert_eq!(flow.dragged(3, -4.0 * ROW), 7);
        assert_eq!(flow.dragged(3, 2.0 * ROW), 1);
        // Less than half a row, or back to where it began: still.
        assert_eq!((flow.dragged(3, 0.4 * ROW), flow.dragged(3, 0.0)), (3, 3));
        // Never past either end.
        assert_eq!((flow.dragged(3, 100.0 * ROW), flow.dragged(3, -100.0 * ROW)), (0, flow.last_step()));
    }

    #[test]
    fn every_row_of_a_long_text_can_be_reached_in_order() {
        let mut c = flowing(23, 42.0);
        let last = c.flow.as_ref().unwrap().last_step();
        let mut seen = Vec::new();
        for first in 0..=last {
            c.show(first);
            let now = shown(&c);
            assert_eq!(now[0], (first, 5.0), "starts at the window's top");
            assert!(now.iter().all(|(_, y)| y + ROW <= 5.0 + 42.0 + FIT_EPSILON), "no row leaves the window");
            assert!(now.windows(2).all(|p| p[1].0 == p[0].0 + 1), "no row is skipped");
            seen.extend(now.into_iter().map(|(i, _)| i));
        }
        assert_eq!(seen.last(), Some(&22), "the end is in sight at the last step");
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen, (0..23).collect::<Vec<_>>());
        // Past the end stays at the end.
        c.show(last);
        let end = c.marks.clone();
        c.show(usize::MAX);
        assert_eq!(c.marks, end);
    }

    #[test]
    fn moving_the_widget_moves_its_text() {
        let mut c = flowing(23, 42.0);
        c.shift(7.0, 100.0);
        c.show(2);
        assert_eq!(shown(&c)[0], (2, 105.0));
        let still = flowing(23, 42.0).flow.unwrap().last_step();
        assert_eq!(c.flow.as_ref().unwrap().last_step(), still);
    }

    #[test]
    fn the_position_mark_reaches_both_ends() {
        let mut c = flowing(50, 60.0);
        let last = c.flow.as_ref().unwrap().last_step();
        let thumb = |c: &Composition| match c.marks.last().map(|m| &m.kind) {
            Some(MarkKind::Rect { y, h, .. }) => (*y, *h),
            other => panic!("{other:?}"),
        };
        c.show(0);
        assert_eq!(thumb(&c).0, 5.0);
        c.show(last);
        let (y, h) = thumb(&c);
        assert!((y + h - 65.0).abs() < FIT_EPSILON);
    }
}
