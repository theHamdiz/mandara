//! Right-to-left mirroring. GPUI's layout (taffy) has no `direction`, so
//! views say what is *reading order* and what is *physical*:
//!
//! * [`Bidi::row`] is a flex row in reading order: start → end, so it runs
//!   right to left in Arabic. Use it for anything a reader scans (label and
//!   control, icon and text, button groups, segmented options, cards).
//!   Inside it, `justify_start`/`justify_end` and `gap` mirror on their own.
//! * [`Bidi::ltr_row`] stays left to right in every language: clock times,
//!   key chords, code, media transport, charts, QR codes.
//! * [`Bidi::text_start`], [`Bidi::cross_start`] and the `*_start`/`*_end`
//!   insets and margins replace `text_left`, `items_start` (in a column),
//!   `left`, `ml_auto`, … wherever the side depends on reading direction.
//!
//! Windows set [`Bidi::text_start`] at their root, so every text block aligns
//! to the reading start unless it asks otherwise.

use std::borrow::Cow;

use gpui::{DefiniteLength, IntoElement as _, Length, ParentElement as _, Styled, div, px};
use mandara_core::material::ToGpui as _;

pub(crate) mod breaks;
mod paragraph;
pub use paragraph::{Kept, LinkHandler, Paragraph, ParagraphLayout, clamped_paragraph, editable_line, editable_paragraph, linked_paragraph, linked_paragraph_with_layout, paragraph, reading_paragraph, styled_paragraph};

/// Whether the UI language reads right to left.
pub fn rtl() -> bool {
    mandara_i18n::language().is_rtl()
}

/// `name` mirrored for the reading direction: forward/back chevrons point
/// the other way in right-to-left languages.
pub fn dir_icon(name: &'static str) -> &'static str {
    mirrored_icon(name, rtl())
}

fn mirrored_icon(name: &'static str, rtl: bool) -> &'static str {
    if !rtl {
        return name;
    }
    match name {
        "chevron-right" => "chevron-left",
        "chevron-left" => "chevron-right",
        other => other,
    }
}

/// The chevron of a row that opens: it points in the reading direction, and
/// down once the row is `expanded`.
pub fn disclosure(expanded: bool, side: f32, icon_side: f32, color: mandara_theme::Color) -> gpui::AnyElement {
    let turn = if expanded { std::f32::consts::FRAC_PI_2 } else { 0.0 };
    let (name, turn) = if rtl() { ("chevron-left", -turn) } else { ("chevron-right", turn) };
    let path = crate::icons::path(name);
    div()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(gpui::svg().path(path).size(px(icon_side)).flex_none().text_color(color.hsla()).with_transformation(gpui::Transformation::rotate(gpui::radians(turn))))
        .into_any_element()
}

/// Hebrew, Arabic, Syriac, Thaana, NKo, Samaritan, Mandaic and Arabic
/// Extended blocks, plus the Hebrew/Arabic presentation forms.
const RTL_RANGES: [std::ops::RangeInclusive<u32>; 3] = [0x0590..=0x08FF, 0xFB1D..=0xFDFF, 0xFE70..=0xFEFF];

/// Whether `text` reads right to left: its first letter is from a
/// right-to-left script (UAX #9 P2, simplified to letters), or a direction
/// mark before it says so, as in translations that open with a Latin name
/// (see `mandara_i18n::pack`).
/// A left-to-right mark on a number or a sign ("-1 to 1") only keeps that in
/// order, so the letters after it decide. Text without letters (numbers,
/// paths of symbols) follows the UI language.
pub fn text_is_rtl(text: &str) -> bool {
    let Some((at, first)) = text.char_indices().find(|(_, c)| is_letter(c) || matches!(*c, LRM | RLM)) else { return rtl() };
    if first != LRM {
        return first == RLM || is_rtl_char(first);
    }
    let marked = &text[at + LRM.len_utf8()..];
    let on_a_word = marked.split_whitespace().next().is_some_and(|word| word.contains(|c: char| is_letter(&c)));
    !on_a_word && marked.chars().find(is_letter).is_some_and(is_rtl_char)
}

/// Whether `c` says which way its text reads. The signs ﷺ and ﷻ are letters
/// to Unicode, but stand in texts of any language.
fn is_letter(c: &char) -> bool {
    c.is_alphabetic() && !matches!(c, '\u{FDFA}' | '\u{FDFB}')
}

/// Left-to-right and right-to-left marks (zero width).
const LRM: char = '\u{200E}';
const RLM: char = '\u{200F}';

/// Whether a wrapped paragraph of `text` reads right to left. Like
/// [`text_is_rtl`], except that in a right-to-left UI a sentence that opens
/// with a Latin name ("MangoWM وNiri وHyprland") still does: only text with
/// more left-to-right words than right-to-left ones reads the other way.
pub(crate) fn paragraph_is_rtl(text: &str, ui_rtl: bool) -> bool {
    if text_is_rtl(text) {
        return true;
    }
    if !ui_rtl {
        return false;
    }
    let (mut rtl_words, mut ltr_words) = (0, 0);
    for first in text.split_whitespace().filter_map(|word| word.chars().find(is_letter)) {
        if is_rtl_char(first) { rtl_words += 1 } else { ltr_words += 1 }
    }
    rtl_words > 0 && rtl_words >= ltr_words
}

/// Whether `c` is from a right-to-left script.
pub fn is_rtl_char(c: char) -> bool {
    RTL_RANGES.iter().any(|r| r.contains(&(c as u32)))
}

/// Whether `text` has any right-to-left character (GPUI's own wrapping
/// breaks such paragraphs, see [`paragraph`]).
pub fn has_rtl(text: &str) -> bool {
    text.chars().any(is_rtl_char)
}

/// A name on up to a few rows under its icon: one with Arabic in it wraps as
/// a [`paragraph`], any other stays GPUI's own text.
pub fn name(text: impl Into<gpui::SharedString>) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    let text = text.into();
    if has_rtl(&text) { paragraph(text) } else { text.into_any_element() }
}

/// Unicode Left-to-Right Isolate and Pop Directional Isolate (UAX #9).
const LRI: char = '\u{2066}';
const PDI: char = '\u{2069}';

/// Whether `c` only opens or closes an isolate: it is never drawn.
pub fn is_isolate(c: char) -> bool {
    matches!(c, LRI | PDI)
}

/// `value` (a number with a word for its unit) after its `sign`, as in
/// "−12 س": the sign stays on the left of Western digits, the text still reads
/// right to left. Eastern Arabic digits keep theirs on the right, as they are
/// written.
pub fn signed(sign: &str, value: &str, rtl: bool) -> String {
    // A translation can open with its own mark, which would part the two.
    if rtl { format!("{RLM}{LRM}{sign}{}", value.trim_start_matches([RLM, LRM])) } else { format!("{sign}{value}") }
}

/// `text` (a number with its unit, a path, a command) kept left to right
/// inside a right-to-left sentence, e.g. "26 px" or "mandara msg". A no-op
/// in left-to-right languages.
pub fn ltr_isolate(text: &str) -> String {
    isolate(text, rtl())
}

/// What someone typed, quoted in a sentence: kept left to right in a
/// right-to-left one unless it is right-to-left itself.
pub fn typed(text: &str) -> String {
    isolate(text, rtl() && !has_rtl(text))
}

fn isolate(text: &str, rtl: bool) -> String {
    if rtl { format!("{LRI}{text}{PDI}") } else { text.to_string() }
}

/// The signs written right after a number.
const SIGNS: [char; 3] = ['°', '%', '٪'];
/// The signs written right before one.
const MINUS: [char; 2] = ['-', '−'];

/// `text` with every number that carries a degree or percent sign kept in
/// one piece ("-5°", "٢٣°C", "٥٨%"). The signs have no direction of their
/// own: beside Arabic digits, or any digits after Arabic words, they go with
/// the words around them, and "٢٠° ١٦°" would read "١٦ °٢٠°". Text without
/// right-to-left characters needs nothing.
pub fn keep_signs(text: &str) -> Cow<'_, str> {
    if !text.contains(SIGNS) || !(has_rtl(text) || text.starts_with(RLM)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 2 * (LRI.len_utf8() + PDI.len_utf8()));
    let mut before = None;
    let mut rest = text;
    // Whether an isolate can still end: looked for no further once none does.
    let mut closes = true;
    while let Some(c) = rest.chars().next() {
        // Inside a word or a number no other one starts.
        let number = if before.is_some_and(char::is_alphanumeric) { None } else { number_run(rest) };
        // What is already kept in one piece stays as it is.
        let isolated = if c == LRI && closes { rest.find(PDI).map(|end| end + PDI.len_utf8()) } else { None };
        closes &= c != LRI || isolated.is_some();
        let (piece, after) = rest.split_at(number.map(|(len, _)| len).or(isolated).unwrap_or(c.len_utf8()));
        if number.is_some_and(|(_, signed)| signed) {
            out.push(LRI);
            out.push_str(piece);
            out.push(PDI);
        } else {
            out.push_str(piece);
        }
        before = piece.chars().next_back();
        rest = after;
    }
    Cow::Owned(out)
}

/// The number that `text` starts with: its length, and whether a sign
/// follows it, which the length then includes. Without one, no number that
/// starts further into it has one either, so it is looked at once.
fn number_run(text: &str) -> Option<(usize, bool)> {
    let digits = text.strip_prefix(MINUS).unwrap_or(text);
    if !digits.starts_with(char::is_numeric) {
        return None;
    }
    let after = digits.trim_start_matches(|c: char| c.is_numeric() || matches!(c, '.' | ',' | '٫' | '٬'));
    let Some(unit) = after.strip_prefix(SIGNS) else {
        return Some((text.len() - after.len(), false));
    };
    // "°C" and "°F" are one unit.
    let unit = unit.strip_prefix(['C', 'F']).filter(|_| after.starts_with('°')).unwrap_or(unit);
    Some((text.len() - unit.len(), true))
}

/// `text`, a line of an interface that reads right to left, marked so that
/// it does too although it opens with a Latin name. A command it opens
/// with ("/note") stays in one piece. Lines without right-to-left letters
/// need no mark.
pub fn rtl_line(text: String) -> String {
    if !has_rtl(&text) || text_is_rtl(&text) {
        return text;
    }
    match text.split_once(' ') {
        Some((command, rest)) if command.starts_with('/') && !has_rtl(command) => format!("{RLM}{} {rest}", isolate(command, true)),
        _ => format!("{RLM}{text}"),
    }
}

/// The mark that keeps `text`, typed so far, left to right although it has
/// no letters that say so: a calculation reads that way in every language.
pub fn typed_mark(text: &str) -> &'static str {
    if rtl() && only_numbers(text) { "\u{200E}" } else { "" }
}

fn only_numbers(text: &str) -> bool {
    text.contains(char::is_numeric) && !text.contains(|c: char| c.is_alphabetic() || matches!(c, LRM | RLM))
}

/// Opening punctuation (and marks) a path, flag or value can follow within
/// its word.
const OPENERS: [char; 10] = [LRM, RLM, '(', '[', '"', '\'', '`', '\u{201c}', '\u{2018}', '«'];

/// Units that follow their number after a space.
const UNITS: [&str; 24] = [
    "B", "kB", "KB", "MB", "GB", "TB", "KiB", "MiB", "GiB", "TiB", "B/s", "kB/s", "KB/s", "MB/s", "GB/s", "kbps", "Mbps", "Gbps", "Hz", "kHz",
    "MHz", "GHz", "dB", "fps",
];

/// Whether `word` is a number that turns around in a right-to-left sentence:
/// one with its sign or its degrees, or one with a Latin unit after it.
fn turns_around(word: &str, next: Option<&str>) -> bool {
    let unsigned = word.trim_start_matches(['+', '-', '−']);
    let digits = unsigned.trim_end_matches('°');
    if !digits.starts_with(|c: char| c.is_ascii_digit()) || !digits.bytes().all(|b| b.is_ascii_digit() || b".,".contains(&b)) {
        return false;
    }
    digits.len() < word.len() || next.is_some_and(|unit| UNITS.contains(&unit.trim_end_matches(['.', ',', ')', '،'])))
}

/// Where `text` (a right-to-left sentence) needs which mark.
///
/// A left-to-right one keeps a path, a flag or a value with its unit in one
/// piece: before its leading `~/.`, `/`, `./` or `--`, and after a closing
/// `/`. Those have no direction of their own, so they would jump to the
/// other side of the Latin word they belong to.
///
/// A right-to-left one goes before the dot between two items after a Latin
/// one, so "PID 2966 · 23 ديس" keeps its 23 with its month.
fn mark_points(text: &str) -> Vec<(usize, char)> {
    let mut points = Vec::new();
    let mut start = 0;
    let mut latin_before = false;
    for word in text.split_inclusive(char::is_whitespace) {
        let body = word.trim_end().trim_start_matches(OPENERS);
        let at = start + word.trim_end().len() - body.len();
        start += word.len();
        if body == "·" && latin_before {
            points.push((at, RLM));
        }
        latin_before = body.ends_with(|c: char| c.is_ascii_alphanumeric());
        if turns_around(body, text[start..].split_whitespace().next()) {
            points.push((at, LRM));
            continue;
        }
        let lead = body.find(|c: char| c.is_ascii_alphanumeric()).unwrap_or(0);
        if lead == 0 || !body[..lead].bytes().all(|b| b"~/.-$".contains(&b)) || !body[lead..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        points.push((at, LRM));
        // The last Latin character and the slash that closes it.
        let end = body.rfind(|c: char| c.is_ascii_alphanumeric()).map_or(body.len(), |i| i + 1);
        if body[end..].starts_with('/') {
            points.push((at + end + 1, LRM));
        }
    }
    points
}

/// The cells of a grid of `cols` equal columns in reading order. A grid fills
/// each row from the left, so in a right-to-left language every row's cells
/// are turned around, and the last row starts at the right too: `blank` fills
/// the cells left over.
pub fn grid_cells<T>(cells: Vec<T>, cols: usize, blank: impl Fn() -> T) -> Vec<T> {
    grid_cells_in(cells, cols, blank, rtl())
}

fn grid_cells_in<T>(mut cells: Vec<T>, cols: usize, blank: impl Fn() -> T, rtl: bool) -> Vec<T> {
    if !rtl || cols < 2 {
        return cells;
    }
    cells.resize_with(cells.len().next_multiple_of(cols), blank);
    cells.chunks_mut(cols).for_each(<[T]>::reverse);
    cells
}

/// Reading-direction aware layout for any GPUI element.
pub trait Bidi: Styled + Sized {
    /// A flex row in reading order (reversed in right-to-left languages).
    fn row(self) -> Self {
        let el = self.flex().flex_row();
        if rtl() { el.flex_row_reverse() } else { el }
    }

    /// A flex row that stays left to right in every language.
    fn ltr_row(self) -> Self {
        self.flex().flex_row()
    }

    /// A flex row for a field's text and the caret after it. It starts where
    /// the interface does, but a Latin word or a number `typed` there still
    /// has the caret on its right.
    fn typed_row(self, typed: &str) -> Self {
        if rtl() && (!text_is_rtl(typed) || only_numbers(typed)) { self.ltr_row().justify_end() } else { self.row() }
    }

    /// Aligns text to the reading start (left, or right in RTL).
    fn text_start(self) -> Self {
        if rtl() { self.text_right() } else { self.text_left() }
    }

    /// Aligns text to the reading end (right, or left in RTL).
    fn text_end(self) -> Self {
        if rtl() { self.text_left() } else { self.text_right() }
    }

    /// At most `lines` lines of text; one that has more ends with "…"
    /// instead of in the middle of a letter.
    fn clamp_text(self, lines: usize) -> Self {
        self.line_clamp(lines).text_ellipsis()
    }

    /// In a column: children hug the reading start.
    fn cross_start(self) -> Self {
        if rtl() { self.items_end() } else { self.items_start() }
    }

    /// In a column: children hug the reading end.
    fn cross_end(self) -> Self {
        if rtl() { self.items_start() } else { self.items_end() }
    }

    /// Pushes this child (and those after it) to the end of a [`Bidi::row`].
    fn push_end(self) -> Self {
        if rtl() { self.mr_auto() } else { self.ml_auto() }
    }

    /// Absolute offset from the reading-start edge.
    fn inset_start(self, length: impl Clone + Into<Length>) -> Self {
        if rtl() { self.right(length) } else { self.left(length) }
    }

    /// Absolute offset from the reading-end edge.
    fn inset_end(self, length: impl Clone + Into<Length>) -> Self {
        if rtl() { self.left(length) } else { self.right(length) }
    }

    /// Padding on the reading-start side.
    fn pad_start(self, length: impl Clone + Into<DefiniteLength>) -> Self {
        if rtl() { self.pr(length) } else { self.pl(length) }
    }

    /// Padding on the reading-end side.
    fn pad_end(self, length: impl Clone + Into<DefiniteLength>) -> Self {
        if rtl() { self.pl(length) } else { self.pr(length) }
    }
}

impl<T: Styled + Sized> Bidi for T {}

/// The signs in `text` that are not drawn right after their number, as
/// `glyphs` (byte index in `text`, x) place them: "٢٠° ١٦°" drawn as
/// "١٦ °٢٠°", or a minus on the far side of "-5°".
#[cfg(test)]
pub(crate) fn stray_signs(text: &str, glyphs: &[(usize, f32)]) -> Vec<usize> {
    let mut drawn: Vec<(usize, f32)> = glyphs.iter().copied().filter(|(i, _)| !matches!(text[*i..].chars().next(), Some('\u{200E}' | '\u{200F}' | LRI | PDI))).collect();
    drawn.sort_by(|a, b| a.1.total_cmp(&b.1));
    let order: Vec<usize> = drawn.into_iter().map(|(i, _)| i).collect();
    let follows = |first: usize, then: usize| order.windows(2).any(|w| w == [first, then]);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    chars
        .windows(2)
        .filter_map(|w| {
            let ((a, first), (b, then)) = (w[0], w[1]);
            let sign = if first.is_numeric() && matches!(then, '°' | '%' | '٪') { b } else if matches!(first, '-' | '−') && then.is_numeric() { a } else { return None };
            (!follows(a, b)).then_some(sign)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reversed row's `End` is its right edge, where it starts: only
    /// `FlexEnd` puts an "on" knob, or a dialog's buttons, at the reading end.
    #[test]
    fn the_end_of_a_row_is_its_reading_end() {
        use gpui::{FlexDirection, JustifyContent};
        for (lang, direction) in [(mandara_i18n::Lang::Ar, FlexDirection::RowReverse), (mandara_i18n::Lang::En, FlexDirection::Row)] {
            mandara_i18n::with_language(Some(lang), || {
                let mut end = gpui::div().row().justify_end();
                assert_eq!((end.style().flex_direction, end.style().justify_content), (Some(direction), Some(JustifyContent::FlexEnd)));
                let mut start = gpui::div().row().justify_start();
                assert_eq!(start.style().justify_content, Some(JustifyContent::FlexStart));
            });
        }
    }

    /// Dots, a hint and Arabic text run from the right in Arabic. A Latin
    /// password or digits stay there too, with the caret on their right.
    #[test]
    fn a_typed_line_starts_where_the_interface_does() {
        use gpui::{FlexDirection, JustifyContent};
        let row = |lang, typed: &str| {
            mandara_i18n::with_language(Some(lang), || {
                let mut line = gpui::div().typed_row(typed);
                (line.style().flex_direction, line.style().justify_content)
            })
        };
        for typed in ["", "•••", "سلام"] {
            assert_eq!(row(mandara_i18n::Lang::Ar, typed), (Some(FlexDirection::RowReverse), None), "{typed}");
        }
        for typed in ["corniche", "1234", "42nd سلام"] {
            assert_eq!(row(mandara_i18n::Lang::Ar, typed), (Some(FlexDirection::Row), Some(JustifyContent::FlexEnd)), "{typed}");
        }
        for typed in ["", "corniche", "سلام"] {
            assert_eq!(row(mandara_i18n::Lang::En, typed), (Some(FlexDirection::Row), None), "{typed}");
        }
    }

    #[test]
    fn a_number_keeps_its_signs() {
        let shown = |text: &str| keep_signs(text).replace(LRI, "[").replace(PDI, "]");
        for (text, kept) in [
            ("٢٠° ١٦°", "[٢٠°] [١٦°]"),
            ("٢٥° / -١٣°", "[٢٥°] / [-١٣°]"),
            ("غائم · -5°C", "غائم · [-5°C]"),
            ("الرطوبة 58%", "الرطوبة [58%]"),
            ("٥٨٫٥٪", "[٥٨٫٥٪]"),
            ("من ١٠-٢٠%", "من ١٠-[٢٠%]"),
            ("١٢:٣٠ · ٥ م", "١٢:٣٠ · ٥ م"),
            ("20° 16°", "20° 16°"),
            ("\u{200F}18° / -3°", "\u{200F}[18°] / [-3°]"),
            ("°", "°"),
        ] {
            assert_eq!(shown(text), kept);
            assert_eq!(shown(&keep_signs(text)), kept, "nothing is wrapped twice");
        }
    }

    /// Two columns in Arabic: the first cell is at the right, and so is the
    /// only one of an unfinished last row.
    #[test]
    fn a_grid_fills_its_rows_from_the_reading_start() {
        let cells = |rtl| grid_cells_in(vec!["a", "b", "c"], 2, || "", rtl);
        assert_eq!(cells(true), ["b", "a", "", "c"]);
        assert_eq!(cells(false), ["a", "b", "c"]);
        assert_eq!(grid_cells_in(vec![1, 2], 1, || 0, true), [1, 2], "one column has nothing to turn");
        assert!(grid_cells_in(Vec::<u8>::new(), 3, || 0, true).is_empty());
    }

    #[test]
    fn clamped_text_ends_with_an_ellipsis() {
        let mut el = gpui::div().clamp_text(2);
        let style = el.text_style();
        assert_eq!(style.line_clamp, Some(2));
        assert_eq!(style.text_overflow, Some(gpui::TextOverflow::Truncate("…".into())));
    }

    /// "4.36 kB/s" after an Arabic word reads "kB/s 4.36" without a mark.
    #[test]
    fn a_value_keeps_its_unit_sign_and_degrees_in_a_sentence() {
        let marked = |text: &str| {
            let mut out = text.to_string();
            for (at, mark) in mark_points(text).into_iter().rev() {
                out.insert(at, mark);
            }
            out
        };
        assert_eq!(marked("الذروة 4.36 kB/s"), "الذروة \u{200e}4.36 kB/s");
        assert_eq!(marked("‏11.4 GB من 32.0 GB."), "‏\u{200e}11.4 GB من \u{200e}32.0 GB.");
        assert_eq!(marked("الذاكرة 50° · اليوم +2 س"), "الذاكرة \u{200e}50° · اليوم \u{200e}+2 س");
        assert_eq!(marked("أُجهض · PID 2966 · 23 ديس"), "أُجهض · PID 2966 \u{200f}· 23 ديس");
        for plain in ["تحديث 3 تطبيقات", "3 GitHub", "الأسبوع 52", "المنفذ 8080"] {
            assert_eq!(marked(plain), plain);
        }
    }

    /// A text cut to its lines says so with "…": every clamp goes through
    /// [`Bidi::clamp_text`], but for these.
    #[test]
    fn text_cut_to_its_lines_always_ends_with_an_ellipsis() {
        const EXCEPT: [(&str, usize); 4] = [
            ("bidi.rs", 1),
            // The hub is made as large as its text, which it lays out itself.
            ("desktop_menu/ring.rs", 3),
            // Puts its own "…" where it folds.
            ("plugins/reading.rs", 1),
            // Rewritten elsewhere at the moment.
            ("plugins/radio/panel.rs", 1),
        ];
        fn walk(dir: &std::path::Path, root: &std::path::Path, found: &mut Vec<(String, usize)>) {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    walk(&path, root, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let count = std::fs::read_to_string(&path).unwrap().matches(concat!(".line_", "clamp(")).count();
                    found.push((path.strip_prefix(root).unwrap().to_string_lossy().into_owned(), count));
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &mut found);
        found.retain(|(file, count)| *count > EXCEPT.iter().find(|(except, _)| except == file).map_or(0, |(_, allowed)| *allowed));
        assert!(found.is_empty(), "clamped without an ellipsis: {found:?}");
    }

    #[test]
    fn icons_and_isolates_follow_the_direction() {
        assert_eq!(mirrored_icon("chevron-right", true), "chevron-left");
        assert_eq!(mirrored_icon("chevron-left", true), "chevron-right");
        assert_eq!(mirrored_icon("check", true), "check");
        assert_eq!(mirrored_icon("chevron-right", false), "chevron-right");
        assert_eq!(signed("−", "\u{200F}12 س", true), "\u{200F}\u{200E}−12 س");
        assert_eq!(signed("+", "2 h", false), "+2 h");
        assert_eq!(isolate("26 px", true), "\u{2066}26 px\u{2069}");
        assert_eq!(isolate("26 px", false), "26 px");
    }

    /// `justify_end` in a reversed row means the reading end: a switch that
    /// is on and a dialog's buttons sit at the left in Arabic.
    #[test]
    fn packing_follows_a_reversed_row() {
        use gpui::JustifyContent;
        assert_eq!(gpui::div().justify_end().style().justify_content, Some(JustifyContent::FlexEnd));
        assert_eq!(gpui::div().justify_start().style().justify_content, Some(JustifyContent::FlexStart));
    }

    #[test]
    fn paths_and_flags_in_a_right_to_left_sentence_are_marked() {
        let marked = |text: &str| {
            let mut out = text.to_string();
            for (at, _) in mark_points(text).into_iter().rev() {
                out.insert(at, '|');
            }
            out
        };
        assert_eq!(marked("في ~/.config/pinnacle. يقرأ"), "في |~/.config/pinnacle. يقرأ");
        assert_eq!(marked("إلى ~/.config/mandara/، ثم"), "إلى |~/.config/mandara/|، ثم");
        assert_eq!(marked("شغّل (--dry-run) أو «/etc/pam.d»"), "شغّل (|--dry-run) أو «|/etc/pam.d»");
        // A sign stays before its number.
        assert_eq!(marked("من -5 إلى 5"), "من |-5 إلى 5");
        // A slash between words, numbers and Latin names keep their place.
        for plain in ["تشغيل / إيقاف مؤقت", "فاتح/داكن", "ملف config.toml", "24/7", "…", ""] {
            assert_eq!(marked(plain), plain);
        }
    }

    #[test]
    fn text_direction_follows_the_first_letter() {
        assert!(text_is_rtl("\u{200f}MangoWM وNiri"));
        assert!(!text_is_rtl("MangoWM وNiri"));
        assert!(text_is_rtl("مرحبا world"));
        assert!(!text_is_rtl("~/Downloads/وثائق"));
        // An Arabic sentence that opens with a Latin name.
        for text in ["Niri وUmbriel", "MangoWM وNiri وHyprland وSway", "AccountsService لا يعمل"] {
            assert!(paragraph_is_rtl(text, true), "{text}");
            assert!(!paragraph_is_rtl(text, false), "{text}: as ever in a left-to-right UI");
        }
        // Someone's English sentence with an Arabic name in it, or a path.
        for text in ["Lunch with أحمد tomorrow at two", "~/Downloads/وثائق"] {
            assert!(!paragraph_is_rtl(text, true), "{text}");
        }
        assert!(text_is_rtl("«الاسم» (اختياري)"));
        assert!(text_is_rtl("\u{200F}Fira Code: وضع عدم الاتصال"));
        assert!(!text_is_rtl("\u{200E}خط.ttf") && !text_is_rtl("\u{200E}(3+4)/2"));
        assert!(text_is_rtl("\u{200E}-999 إلى 999"));
        // A sign such as ﷺ is a letter to Unicode, but no word of the text.
        for text in ["ﷺ said to them", "Muhammad ﷺ", "Allah ﷻ"] {
            assert!(!text_is_rtl(text) && !paragraph_is_rtl(text, true), "{text}");
        }
        assert!(text_is_rtl("ﷺ قال"));
        for (lang, right) in [(mandara_i18n::Lang::Ar, true), (mandara_i18n::Lang::En, false)] {
            mandara_i18n::with_language(Some(lang), || assert_eq!(text_is_rtl("ﷺ"), right, "alone it goes with the interface"));
        }
    }

    /// Lines beside an icon on the right start there, whatever they open
    /// with.
    #[test]
    fn a_line_that_opens_with_a_latin_name_still_reads_from_the_right() {
        for (line, marked) in [
            ("Mocha بعد حلول الظلام", "\u{200F}Mocha بعد حلول الظلام"),
            ("/yt — البحث في YouTube", "\u{200F}\u{2066}/yt\u{2069} — البحث في YouTube"),
            ("السمة: Nord", "السمة: Nord"),
            ("Browser", "Browser"),
            ("/ملاحظة note", "/ملاحظة note"),
        ] {
            let shown = rtl_line(line.into());
            assert_eq!(shown, marked);
            assert!(!has_rtl(line) || text_is_rtl(&shown));
        }
    }

    /// A track title can be this long. Without a sign right after them, its
    /// digits and separators stay as they are, and each is looked at once,
    /// not again from every place in the run (seconds, in a debug build).
    #[test]
    fn long_runs_of_digits_and_separators_are_looked_at_once() {
        const N: usize = 40_000;
        let started = std::time::Instant::now();
        for title in ["٫".repeat(N) + " %", "٫".repeat(N) + "%", "1٫".repeat(N) + " %", "-1٫".repeat(N) + " %", "\u{2066}".repeat(N) + "م %"] {
            assert!(keep_signs(&title) == title, "{}", &title[..8]);
        }
        let number = "1٫".repeat(N) + "%";
        assert!(keep_signs(&number) == format!("{LRI}{number}{PDI}"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
        // A number that starts after another still gets its own.
        assert_eq!(keep_signs("سمة 5-6%"), "سمة 5-\u{2066}6%\u{2069}");
    }

    #[test]
    fn a_calculation_is_told_from_words() {
        for sum in ["=12*7.5", "(3+4)/2", "10:30", "١٢٣٤", "۱۲۳۴", "١٢+٣"] {
            assert!(only_numbers(sum), "{sum}");
        }
        for words in ["", "=", "#", "سمة 3", "سمة ٣", ":heart 2", "/todo 5"] {
            assert!(!only_numbers(words), "{words}");
        }
    }
}
