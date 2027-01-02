//! The system monitor as a pill for each reading, filled as far as it goes,
//! and as one reading in huge numerals over the others.

use mandara_config::desktop_widgets::{PILLS_MIN_W, MonitorRow, MonitorWidget, Plate, ranges};

use super::layout::{Composition, InkRole, Mark, MarkKind, Measure, MonitorLine, TextStyle, badge_shape, caps, face, fit, style, tracked};
use super::monitor_more::{Status, status, status_ink};

/// Reference sizes. Two columns of pills are as wide as the column of rows
/// they stand for, and no taller.
const GAP: f32 = 8.0;
const PILL_H: f32 = 44.0;
/// A reading with its history has the whole width.
const WIDE_H: f32 = 72.0;
const BADGE_INSET: f32 = 6.0;
const ICON: f32 = 0.56;
const VALUE: f32 = 16.0;
const WIDE_VALUE: f32 = 32.0;
const LABEL: f32 = 10.5;
const PAD: f32 = 10.0;
const GRAPH_W: f32 = 2.0;
/// The history takes this much of a wide pill.
const GRAPH_SHARE: f32 = 0.42;
const FILL_ALPHA: f32 = 0.24;
const SECOND_ALPHA: f32 = 0.5;
const LABEL_ALPHA: f32 = 0.72;
/// A text is set smaller before it is cut, down to this.
const SHRINK: f32 = 0.7;
/// Widths of small sizes are rounded: what just fits has this much of it.
const ROUNDING: f32 = 0.98;
/// The headline: its numerals, and the name over them.
const HEAD_VALUE: f32 = 92.0;
const HEAD_LABEL: f32 = 16.0;
const HEAD_BADGE: f32 = 30.0;
const HEAD_ROW_H: f32 = 32.0;
const HEAD_ROW_GAP: f32 = 6.0;
const ROW_ALPHA: f32 = 0.08;
const TRACKING: f32 = 0.06;

/// The icon of a reading.
fn icon(row: Option<MonitorRow>) -> &'static str {
    match row {
        Some(MonitorRow::Cpu | MonitorRow::CpuGraph) => "cpu",
        Some(MonitorRow::Gpu) => "monitor",
        Some(MonitorRow::Vram | MonitorRow::Shared | MonitorRow::Swap) => "layers",
        Some(MonitorRow::Memory) => "memory",
        Some(MonitorRow::GpuPower) => "bolt",
        Some(MonitorRow::CpuTemp | MonitorRow::GpuTemp) => "thermometer",
        Some(MonitorRow::Fan) => "wind",
        Some(MonitorRow::Battery) => "battery",
        Some(MonitorRow::Disk) => "disk",
        Some(MonitorRow::Download | MonitorRow::NetGraph) => "arrow-down",
        Some(MonitorRow::Upload) => "arrow-up",
        None => "gauge",
    }
}

/// `text` in `st`, set smaller and then cut to be no wider than `width`.
fn fitted(text: &str, st: TextStyle, width: f32, m: &mut dyn Measure) -> (String, TextStyle, (f32, f32)) {
    let (w, _) = m.measure(text, &st);
    let st = TextStyle { size: st.size * (width * ROUNDING / w.max(1.0)).clamp(SHRINK, 1.0), ..st };
    let text = fit(text, &st, width, m);
    let size = m.measure(&text, &st);
    (text, st, size)
}

/// How far a reading goes: a share, or a heat within its usual range.
fn level(l: &MonitorLine) -> Option<f32> {
    l.share.or(l.level).filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0))
}

/// What a reading's badge is filled with: the accent, or a colour that warns.
fn badge_ink(l: &MonitorLine) -> InkRole {
    level(l).filter(|f| status(l.row, *f) != Status::Normal).map_or(InkRole::Accent, |f| status_ink(l.row, f))
}

/// What the pills are made of: the plate's colour, or a tint of the ink where
/// they stand on a plate already. The ground, how strong it is, and the ink.
fn grounds(w: &MonitorWidget) -> (InkRole, f32, InkRole) {
    if w.look.plate == Plate::None { (InkRole::Plate, 1.0, InkRole::OnPlate) } else { (InkRole::Fg, ROW_ALPHA, InkRole::Fg) }
}

/// One reading in a box of `w × h`; `history` is drawn at its end.
#[expect(clippy::too_many_arguments, reason = "a pill's box, what it says and how")]
fn pill(l: &MonitorLine, history: Option<&MonitorLine>, (x, y, width, h): (f32, f32, f32, f32), w: &MonitorWidget, k: f32, rtl: bool, marks: &mut Vec<Mark>, m: &mut dyn Measure) {
    let px = |v: f32| v * k;
    let (radius, role) = (h / 2.0, w.look.font);
    let (ground, strength, ink) = grounds(w);
    marks.push(Mark::new(MarkKind::Rect { x, y, w: width, h, radius, width: 0.0 }, ground).dim(strength));
    if let Some(f) = level(l) {
        // Never shorter than its badge's end, so it stays a pill.
        let fw = h + (width - h) * f;
        let at = if rtl { x + width - fw } else { x };
        marks.push(Mark::new(MarkKind::Rect { x: at, y, w: fw, h, radius, width: 0.0 }, badge_ink(l)).dim(FILL_ALPHA).live());
    }
    // The plane holds the whole pill, whatever it reads and however far it goes.
    marks.push(Mark::new(MarkKind::Rect { x, y, w: width, h, radius, width: 0.0 }, InkRole::Fg).dim(0.0).live());
    let side = px(PILL_H - 2.0 * BADGE_INSET);
    let inset = (h - side) / 2.0;
    let bx = if rtl { x + width - inset - side } else { x + inset };
    let by = y + inset;
    marks.push(Mark::new(MarkKind::Shaped { x: bx, y: by, w: side, h: side, shape: badge_shape(), width: 0.0 }, InkRole::Accent));
    let glyph = side * ICON;
    marks.push(Mark::new(MarkKind::Icon { name: icon(l.row), x: bx + (side - glyph) / 2.0, y: by + (side - glyph) / 2.0, size: glyph }, InkRole::OnAccent));
    let start = inset + side + px(PAD) * 0.7;
    let graph_w = if history.is_some() { width * GRAPH_SHARE } else { 0.0 };
    let room = width - start - graph_w - px(PAD) - if history.is_some() { px(PAD) } else { 0.0 };
    let big = if history.is_some() { WIDE_VALUE } else { VALUE };
    // A long value leaves its unit to the line under it: the icon already
    // says which way a rate goes.
    let whole = fitted(&l.value, style(role, px(big), face::BOLD), room, m);
    let split = l.value.split_once(char::is_whitespace);
    // (Where a value has a unit, the line under it may change with it.)
    let moves = split.is_some();
    let split = split.filter(|_| whole.0 != l.value);
    let (_, full_h) = m.measure("0", &style(role, px(big), face::BOLD));
    let (unit, (value, vs, (vw, vh))) = match split {
        Some((number, unit)) => (Some(unit), fitted(number, style(role, px(big), face::BOLD), room, m)),
        None => (None, whole),
    };
    let name = unit.or_else(|| l.short.as_deref().filter(|_| m.measure(&l.label, &style(role, px(LABEL), face::SEMIBOLD)).0 > room)).unwrap_or(&l.label);
    let (label, ls, (lw, lh)) = fitted(name, style(role, px(LABEL), face::SEMIBOLD), room, m);
    // The lines stay where they are when a long value is set smaller.
    let top = y + (h - full_h - lh) / 2.0;
    let at = |wide: f32| if rtl { x + width - start - wide } else { x + start };
    marks.push(Mark::new(MarkKind::Text { text: value, style: vs, x: at(vw), y: top + (full_h - vh) / 2.0, w: vw, h: vh }, ink).live());
    let name = Mark::new(MarkKind::Text { text: label, style: ls, x: at(lw), y: top + full_h, w: lw, h: lh }, ink).dim(LABEL_ALPHA);
    marks.push(if moves { name.live() } else { name });
    if let Some((first, second)) = history.and_then(|l| l.graph.as_ref()) {
        let gx = if rtl { x + px(PAD) * 1.6 } else { x + width - graph_w - px(PAD) * 1.6 };
        graph(first, second.as_deref(), (gx, y + h * 0.24, graph_w, h * 0.52), k, ink, marks);
    }
}

/// A history and, fainter, a second one.
fn graph(first: &[f32], second: Option<&[f32]>, (x, y, w, h): (f32, f32, f32, f32), k: f32, faint: InkRole, marks: &mut Vec<Mark>) {
    let line = |values: &[f32], ink| Mark::new(MarkKind::Graph { x, y, w, h, values: values.to_vec(), width: GRAPH_W * k }, ink).live();
    if let Some(second) = second {
        marks.push(line(second, faint).dim(SECOND_ALPHA));
    }
    marks.push(line(first, InkRole::Accent));
}

fn width(w: &MonitorWidget) -> f32 {
    w.width.clamp(ranges::MONITOR_WIDTH_PX.0, ranges::MONITOR_WIDTH_PX.1)
}

/// A pill for each reading, two beside each other. One that is followed by
/// its history has the whole width, and so has each in a narrow column; a
/// history of its own has a pill too.
pub fn pills(w: &MonitorWidget, lines: &[MonitorLine], k: f32, rtl: bool, m: &mut dyn Measure) -> Composition {
    let px = |v: f32| v * k;
    let full = px(width(w));
    let (gap, h) = (px(GAP), px(PILL_H));
    let half = (full - gap) / 2.0;
    let narrow = width(w) < PILLS_MIN_W;
    let mut marks = Vec::new();
    let mut y = 0.0;
    // Of the row at `y`, whether its first half is taken.
    let mut open = false;
    let close = |y: &mut f32, open: &mut bool| {
        if std::mem::take(open) {
            *y += h + gap;
        }
    };
    let mut at = 0;
    while let Some(l) = lines.get(at) {
        at += 1;
        if let Some((first, second)) = &l.graph {
            close(&mut y, &mut open);
            let (ground, strength, ink) = grounds(w);
            marks.push(Mark::new(MarkKind::Rect { x: 0.0, y, w: full, h, radius: h / 2.0, width: 0.0 }, ground).dim(strength));
            graph(first, second.as_deref(), (h / 2.0, y + h * 0.22, full - h, h * 0.56), k, ink, &mut marks);
            y += h + gap;
            continue;
        }
        if let Some(history) = lines.get(at).filter(|next| next.graph.is_some() && level(l).is_some()) {
            close(&mut y, &mut open);
            pill(l, Some(history), (0.0, y, full, px(WIDE_H)), w, k, rtl, &mut marks, m);
            y += px(WIDE_H) + gap;
            at += 1;
            continue;
        }
        let first = !open;
        let last = first && (narrow || lines.get(at).is_none_or(|next| next.graph.is_some()));
        // The one left over has the row to itself.
        let (x, pw) = if last { (0.0, full) } else { (if first == rtl { half + gap } else { 0.0 }, half) };
        pill(l, None, (x, y, pw, h), w, k, rtl, &mut marks, m);
        open = first && !last;
        if !open {
            y += h + gap;
        }
    }
    super::layout::monitor_title(Composition::of(marks), w, k, rtl, m)
}

/// The first reading in huge numerals, the others as rows under it.
pub fn headline(w: &MonitorWidget, lines: &[MonitorLine], k: f32, rtl: bool, m: &mut dyn Measure) -> Composition {
    let px = |v: f32| v * k;
    let role = w.look.font;
    let full = px(width(w));
    let mut rest: Vec<&MonitorLine> = lines.iter().filter(|l| l.graph.is_none()).collect();
    if rest.is_empty() {
        return Composition::default();
    }
    let first = rest.remove(0);
    let place = |from: f32, width: f32| if rtl { full - from - width } else { from };
    let mut marks = Vec::new();
    let side = px(HEAD_BADGE);
    let bx = place(0.0, side);
    marks.push(Mark::new(MarkKind::Shaped { x: bx, y: 0.0, w: side, h: side, shape: badge_shape(), width: 0.0 }, InkRole::Accent));
    let glyph = side * ICON;
    marks.push(Mark::new(MarkKind::Icon { name: icon(first.row), x: bx + (side - glyph) / 2.0, y: (side - glyph) / 2.0, size: glyph }, InkRole::OnAccent));
    let from = side + px(PAD);
    let (name, ns, (nw, nh)) = fitted(&caps(&first.label), tracked(style(role, px(HEAD_LABEL), face::BOLD), TRACKING), full - from, m);
    marks.push(Mark::new(MarkKind::Text { text: name, style: ns, x: place(from, nw), y: (side - nh) / 2.0, w: nw, h: nh }, InkRole::Fg));
    let (value, vs, (vw, vh)) = fitted(&first.value, style(role, px(HEAD_VALUE), face::BOLD), full, m);
    // (The rows under it stay where they are when a long one is set smaller.)
    let (_, full_h) = m.measure("0", &style(role, px(HEAD_VALUE), face::BOLD));
    marks.push(Mark::new(MarkKind::Text { text: value, style: vs, x: place(0.0, vw), y: side + (full_h - vh) / 2.0, w: vw, h: vh }, badge_ink(first)).live());
    marks.push(Mark::new(MarkKind::Rect { x: 0.0, y: side, w: full, h: full_h, radius: 0.0, width: 0.0 }, InkRole::Fg).dim(0.0).live());
    let mut y = side + full_h + px(HEAD_ROW_GAP);
    let h = px(HEAD_ROW_H);
    for l in rest {
        marks.push(Mark::new(MarkKind::Rect { x: 0.0, y, w: full, h, radius: h * 0.3, width: 0.0 }, InkRole::Fg).dim(ROW_ALPHA));
        let (value, vs, (vw, vh)) = fitted(&l.value, style(role, px(VALUE), face::BOLD), full / 2.0 - px(PAD) * 1.5, m);
        let (label, ls, (lw, lh)) = fitted(&l.label, style(role, px(VALUE) * 0.9, face::MEDIUM), full / 2.0 - px(PAD) * 1.5, m);
        marks.push(Mark::new(MarkKind::Text { text: label, style: ls, x: place(px(PAD), lw), y: y + (h - lh) / 2.0, w: lw, h: lh }, InkRole::Fg).dim(LABEL_ALPHA));
        marks.push(Mark::new(MarkKind::Text { text: value, style: vs, x: place(full - vw - px(PAD), vw), y: y + (h - vh) / 2.0, w: vw, h: vh }, InkRole::Fg).live());
        y += h + px(HEAD_ROW_GAP);
    }
    super::layout::monitor_title(Composition::of(marks), w, k, rtl, m)
}

#[cfg(test)]
mod tests {
    use super::super::layout::tests::Fixed;
    use super::*;

    fn lines() -> Vec<MonitorLine> {
        let value = |row, label: &str, value: &str| MonitorLine { row: Some(row), label: label.into(), value: value.into(), ..Default::default() };
        vec![
            MonitorLine { share: Some(0.42), ..value(MonitorRow::Cpu, "CPU", "42%") },
            MonitorLine { graph: Some((vec![0.2, 0.9], None)), ..value(MonitorRow::CpuGraph, "", "") },
            MonitorLine { share: Some(0.91), short: Some("RAM".into()), ..value(MonitorRow::Memory, "A very long name for the memory", "91%") },
            MonitorLine { level: Some(0.5), ..value(MonitorRow::CpuTemp, "CPU temp", "50°") },
            value(MonitorRow::Download, "Download", "11112.5\u{a0}MB/s"),
            value(MonitorRow::Upload, "Upload", "8\u{a0}KB/s"),
        ]
    }

    fn boxes(c: &Composition) -> Vec<(f32, f32, f32, f32)> {
        c.marks.iter().filter(|m| m.ink == InkRole::Plate).map(Mark::bounds).collect()
    }

    #[test]
    fn pills_stand_apart_and_hold_their_words_either_way_round() {
        for rtl in [false, true] {
            let c = pills(&MonitorWidget::default(), &lines(), 1.0, rtl, &mut Fixed);
            let pills = boxes(&c);
            assert_eq!(pills.len(), 5, "the history is part of its reading's pill");
            for (i, a) in pills.iter().enumerate() {
                for b in &pills[i + 1..] {
                    assert!(a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1, "{a:?} {b:?}");
                }
            }
            for mark in c.marks.iter().filter(|m| matches!(m.kind, MarkKind::Text { .. })) {
                let t = mark.bounds();
                assert!(pills.iter().any(|p| t.0 >= p.0 - 0.1 && t.2 <= p.2 + 0.1 && t.1 >= p.1 - 0.1 && t.3 <= p.3 + 0.1), "{mark:?}");
            }
            assert!(c.marks.iter().any(|m| matches!(&m.kind, MarkKind::Text { text, .. } if text == "11112.5")), "a long rate keeps its number");
            // The line under a rate moves with its unit; what a share is called stays.
            let live = |words: &str| c.marks.iter().find(|m| matches!(&m.kind, MarkKind::Text { text, .. } if text.starts_with(words))).is_some_and(|m| m.live);
            assert!(live("MB/s") && !live("RAM"), "{rtl}");
            assert!((c.size.0 - width(&MonitorWidget::default())).abs() < 0.5);
        }
    }

    #[test]
    fn they_take_no_more_room_than_the_column() {
        let w = MonitorWidget::default();
        let all: Vec<MonitorLine> = MonitorRow::DEFAULT
            .iter()
            .map(|row| match row {
                MonitorRow::CpuGraph | MonitorRow::NetGraph => MonitorLine { row: Some(*row), graph: Some((vec![0.1, 0.5], None)), ..Default::default() },
                _ => MonitorLine { row: Some(*row), label: "Reading".into(), value: "42%".into(), share: (*row == MonitorRow::Cpu).then_some(0.4), ..Default::default() },
            })
            .collect();
        let column = super::super::layout::monitor(&w, &all, 1.0, false, &mut Fixed).size;
        let pills = pills(&w, &all, 1.0, false, &mut Fixed).size;
        assert!(pills.0 <= column.0 + 0.5 && pills.1 <= column.1 + 0.5, "{pills:?} over {column:?}");
    }

    #[test]
    fn the_headline_is_the_first_reading() {
        for rtl in [false, true] {
            let c = headline(&MonitorWidget::default(), &lines(), 1.0, rtl, &mut Fixed);
            let largest = c.marks.iter().filter_map(|m| if let MarkKind::Text { text, style, .. } = &m.kind { Some((style.size, text.clone())) } else { None }).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            assert_eq!(largest.1, "42%");
            assert_eq!(c.marks.iter().filter(|m| matches!(m.kind, MarkKind::Rect { radius, .. } if radius > 0.0)).count(), 4, "a row each for the others");
        }
        assert!(headline(&MonitorWidget::default(), &[], 1.0, false, &mut Fixed).marks.is_empty());
    }
}
