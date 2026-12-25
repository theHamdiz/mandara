//! Where a word wider than its row may be broken. A letter always keeps its
//! marks, and a place that reads well is preferred to one that only fits:
//! Chinese and Japanese break between characters, but never before closing
//! punctuation or a small kana nor after an opening bracket (kinsoku);
//! Arabic breaks after a letter that doesn't join the next one; other
//! scripts after a hyphen or a slash. Nothing is ever left out.

use unicode_segmentation::UnicodeSegmentation as _;

/// Never first on a row.
const NOT_FIRST: &str = "、。，．・：；？！‼⁇⁈⁉)）」』】〕〉》〙〗〟’”｠»ー々ゝゞヽヾぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ〜～…‥％‐゠–,.!?:;]}%";
/// Never last on a row.
const NOT_LAST: &str = "（「『【〔〈《〘〖〝‘“｟«([{￥＄";
/// Arabic, Persian and Urdu letters that don't join the one after them.
const NOT_JOINED: &str = "اأإآٱدذرزژڑڈوؤةىءۃےۓ";
/// Holds what is on either side together until there is no room for both.
const WORD_JOINER: char = '\u{2060}';

/// Written without spaces between words: Chinese characters, kana, their
/// punctuation and full-width forms.
fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// Whether `word` can be broken nearly anywhere, so a row is filled with its
/// start rather than left short.
pub fn breaks_anywhere(word: &str) -> bool {
    word.chars().any(is_cjk)
}

/// A combining mark or an invisible sign: it says nothing about its letter.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED | 0x200B..=0x200F | 0xFE00..=0xFE0F)
}

/// Whether the spaces at byte `at` of `line` hold what is on either side of
/// them together: a pause sign of the Qur'an, or a full stop or closing
/// quotation mark set apart from its word (`قَدِيرٌ ۗ`, `سَلَمَةُ " .`), never
/// starts a row, and an opening one (`قَالَ " أَيُّكُمْ`) never ends it. The
/// dashes around a phrase in Arabic (`- قَالَ -`) are held alike. Only the
/// text decides, never the direction of the interface.
pub fn held(line: &str, at: usize) -> bool {
    ends_the_word(&line[at..]) || quote_holds(line, at) || dash_holds(line, at)
}

/// A sign of direction: invisible, and no letter.
fn is_direction(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}')
}

/// The dashes that set a phrase apart; al-Bukhari's text has the stretch of
/// the pen (`ـ`) for it.
fn is_dash(c: char) -> bool {
    matches!(c, '-' | '–' | '—' | 'ـ')
}

/// Whether the space at `at` stands inside a phrase between dashes, next to
/// one of them: the dash goes with the phrase.
fn dash_holds(line: &str, at: usize) -> bool {
    let between = |c: char| c.is_whitespace() || is_direction(c);
    let before = line[..at].trim_end_matches(between);
    let after = line.len() - line[at..].trim_start_matches(between).len();
    let opened = before.chars().next_back().filter(|c| is_dash(*c)).map(|c| before.len() - c.len_utf8());
    let closing = line[after..].chars().next().filter(|c| is_dash(*c)).map(|_| after);
    opened.is_some_and(|i| dash_opens(line, i) == Some(true)) || closing.is_some_and(|i| dash_opens(line, i) == Some(false))
}

/// Whether the dash at byte `at` of `line` opens a phrase or closes one;
/// `None` when it isn't set apart between Arabic words (other scripts put
/// one dash between two phrases). They come in pairs, but a text may have
/// lost one: the prayer for a companion (`ـ رضى الله عنه ـ`) says which side
/// it is on.
fn dash_opens(line: &str, at: usize) -> Option<bool> {
    // The words on both sides of the dash at `i`.
    let around = |i: usize, dash: char| {
        let between = |c: char| c.is_whitespace() || is_direction(c);
        let last = line[..i].trim_end_matches(between).rsplit(char::is_whitespace).next().unwrap_or_default();
        let first = line[i + dash.len_utf8()..].trim_start_matches(between).split(char::is_whitespace).next().unwrap_or_default();
        (last, first)
    };
    let is = |word: &str, bare: &[&str]| bare.iter().any(|b| word.chars().filter(|c| !is_mark(*c)).eq(b.chars()));
    let (last, first) = around(at, line[at..].chars().next()?);
    if !super::has_rtl(last) && !super::has_rtl(first) {
        return None;
    }
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let apart = |i: usize, dash: char| {
        space(line[..i].chars().rev().find(|c| !is_direction(*c))) && space(line[i + dash.len_utf8()..].chars().find(|c| !is_direction(*c)))
    };
    let mut open = false;
    for (i, dash) in line.char_indices().take_while(|(i, _)| *i <= at).filter(|(i, c)| is_dash(*c) && apart(*i, *c)) {
        let (last, first) = around(i, dash);
        open = is(first, &["رضى", "رضي"]) || (!is(last, &["عنه", "عنها", "عنهما", "عنهم"]) && !open);
        if i == at {
            return Some(open);
        }
    }
    None
}

/// Whether a `"` is open at byte `at` of `line`. Each one opens or closes in
/// turn, but one before a full stop or a comma always closes: a text may
/// begin inside a quotation.
fn quoted(line: &str, at: usize) -> bool {
    line[..at].match_indices('"').fold(false, |open, (i, _)| {
        let next = line[i + 1..].chars().find(|c| !c.is_whitespace() && !is_direction(*c));
        !open && !matches!(next, Some('.' | ',' | ';' | '!' | '?' | '،' | '؛' | '؟' | '۔'))
    })
}

/// Whether the space at `at` stands inside a pair of `"`, next to one of them
/// that has spaces on both sides.
fn quote_holds(line: &str, at: usize) -> bool {
    let sign = |c: &char| !is_direction(*c);
    let space = |c: char| c.is_whitespace();
    let (before, after) = line.split_at(at);
    let mut back = before.chars().rev().filter(sign);
    let mut on = after.chars().filter(sign).skip_while(|c| c.is_whitespace());
    let opened = back.next() == Some('"') && back.next().is_none_or(space);
    let closes = on.next() == Some('"') && on.next().is_none_or(space);
    (opened || closes) && quoted(line, at)
}

/// Whether `after`, spaces and all, begins with a sign that ends a word.
fn ends_the_word(after: &str) -> bool {
    let mut rest = after.chars().skip_while(|c| c.is_whitespace() || matches!(c, '\u{200E}' | '\u{200F}' | '"' | '”' | '’' | '»' | '}' | ')' | ']'));
    match rest.next() {
        Some('\u{06D6}'..='\u{06DC}') => true,
        // `.5` and `:name` begin something of their own.
        Some('.' | ',' | ':' | ';' | '!' | '?' | '،' | '؛' | '؟' | '۔') => rest.next().is_none_or(|c| !c.is_alphanumeric()),
        _ => false,
    }
}

/// The words of `line`, each with what it holds ([`held`]).
pub fn words(line: &str) -> impl Iterator<Item = &str> {
    let line = line.trim();
    let mut start = 0;
    std::iter::from_fn(move || {
        let rest = &line[start..];
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .find(|(i, c)| c.is_whitespace() && !held(line, start + i))
            .map_or(rest.len(), |(i, _)| i);
        let (word, after) = rest.split_at(end);
        start = line.len() - after.trim_start().len();
        Some(word)
    })
}

/// `text` for a layout with its own line breaking: the spaces that hold are
/// no-break spaces.
pub fn with_held_spaces(text: &str) -> String {
    text.char_indices().map(|(i, c)| if c == ' ' && held(text, i) { '\u{A0}' } else { c }).collect()
}

/// Whether `text` reads well broken at byte `at`.
fn reads_well(text: &str, at: usize) -> bool {
    let (Some(before), Some(after)) = (text[..at].chars().rev().find(|c| !is_mark(*c)), text[at..].chars().next()) else { return true };
    if before == WORD_JOINER || before == ' ' {
        return true;
    }
    if after == WORD_JOINER || after == ' ' || NOT_FIRST.contains(after) || NOT_LAST.contains(before) {
        return false;
    }
    is_cjk(before) || is_cjk(after) || NOT_JOINED.contains(before) || matches!(before, '-' | '/' | '‐' | '–' | '—')
}

/// The byte ends of the graphemes of `text` that `fits` takes, in order.
fn fitting(text: &str, mut fits: impl FnMut(usize) -> bool) -> Vec<usize> {
    let mut ends: Vec<usize> = text.grapheme_indices(true).map(|(i, g)| i + g.len()).collect();
    // Doubling first: a row holds a few dozen of what may be thousands.
    let mut reach = 1;
    while reach < ends.len() && fits(ends[reach - 1]) {
        reach *= 2;
    }
    let (from, to) = (reach / 2, reach.min(ends.len()));
    let n = from + ends[from..to].partition_point(|end| fits(*end));
    ends.truncate(n);
    ends
}

/// The furthest byte `text` can be broken at for its start to fit and the
/// break to read well; `None` when there is no such place.
pub fn good_end(text: &str, fits: impl FnMut(usize) -> bool) -> Option<usize> {
    fitting(text, fits).into_iter().rev().find(|end| *end == text.len() || reads_well(text, *end))
}

/// Where a row that starts with `text`, too wide for it, ends: the furthest
/// good place that leaves the row at least half full, else the furthest
/// between two letters. At least one letter, so wrapping always gets on.
pub fn row_end(text: &str, fits: impl FnMut(usize) -> bool) -> usize {
    let ends = fitting(text, fits);
    let good = ends[ends.len() / 2..].iter().rev().find(|end| **end == text.len() || reads_well(text, **end));
    good.or(ends.last()).copied().unwrap_or_else(|| text.graphemes(true).next().map_or(text.len(), str::len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, width: usize) -> Vec<&str> {
        let (mut rest, mut rows) = (text, Vec::new());
        while !rest.is_empty() {
            let (row, after) = rest.split_at(row_end(rest, |end| rest[..end].graphemes(true).count() <= width));
            rows.push(row);
            rest = after;
        }
        rows
    }

    #[test]
    fn chinese_and_japanese_keep_their_punctuation() {
        assert_eq!(rows("神様は、慈悲深い。", 3), ["神様", "は、慈", "悲深", "い。"]);
        assert_eq!(rows("彼は「神」と言った", 3), ["彼は", "「神」", "と言っ", "た"]);
        assert_eq!(rows("真主说：你们应当", 3), ["真主", "说：你", "们应当"]);
        assert!(breaks_anywhere("神様") && !breaks_anywhere("mercy") && !breaks_anywhere("رَحْمَة"));
    }

    #[test]
    fn arabic_breaks_where_letters_do_not_join() {
        // The marks stay with their letter.
        assert_eq!(rows("فَأَسْقَيْنَاكُمُوهُ", 7), ["فَأَسْقَيْنَا", "كُمُوهُ"]);
        // No such place: between two letters, still with their marks.
        assert_eq!(rows("بَيْتَهُمْ", 3), ["بَيْتَ", "هُمْ"]);
        // The verse's number leaves its word before the word is broken.
        assert_eq!(rows("كَلِمٌ\u{2060}﴿٢٨﴾", 6), ["كَلِمٌ\u{2060}", "﴿٢٨﴾"]);
    }

    #[test]
    fn a_sign_or_a_full_stop_stays_with_its_word() {
        let list = |line| words(line).collect::<Vec<_>>();
        assert_eq!(list("ٱلْأَرْضِ ۗ وَوَيْلٌ"), ["ٱلْأَرْضِ ۗ", "وَوَيْلٌ"]);
        assert_eq!(list("يَا سَلَمَةُ \" . قَالَ \" وَأَيْضًا \" ."), ["يَا", "سَلَمَةُ \" .", "قَالَ", "\" وَأَيْضًا \" ."]);
        // The first of a pair goes with what it opens, the second with what
        // it closes.
        assert_eq!(list("قَالَ \" لَوْ تَأَخَّرَ \" كَذَا"), ["قَالَ", "\" لَوْ", "تَأَخَّرَ \"", "كَذَا"]);
        assert_eq!(list("5\" and \"so\" on"), ["5\"", "and", "\"so\"", "on"]);
        assert_eq!(list("  a  b\tc "), ["a", "b", "c"]);
        // The datasets put direction marks around their punctuation.
        assert_eq!(list("سَلَمَةُ \u{200F}\"\u{200F} \u{200F}.\u{200F} قَالَ").len(), 2);
        assert_eq!(list("open .config at .5 :name"), ["open", ".config", "at", ".5", ":name"]);
        assert!(list(" ").is_empty());
        assert_eq!(with_held_spaces("ضِ ۗ وَ"), "ضِ\u{A0}ۗ وَ");
    }

    #[test]
    fn a_dash_stays_with_the_phrase_it_opens_or_closes() {
        let list = |line| words(line).collect::<Vec<_>>();
        // Muslim 1807a, as the dataset has it.
        assert_eq!(list("لاَ تُرْوِيهَا - قَالَ - فَقَعَدَ"), ["لاَ", "تُرْوِيهَا", "- قَالَ -", "فَقَعَدَ"]);
        assert_eq!(list("عَزِلاً - يَعْنِي لَيْسَ مَعَهُ سِلاَحٌ - قَالَ"), ["عَزِلاً", "- يَعْنِي", "لَيْسَ", "مَعَهُ", "سِلاَحٌ -", "قَالَ"]);
        // al-Bukhari's dash is a stretch of the pen.
        assert_eq!(list("عَائِشَةَ ـ رضى الله عنها ـ وَالنَّاسُ"), ["عَائِشَةَ", "ـ رضى", "الله", "عنها ـ", "وَالنَّاسُ"]);
        // A text that begins inside the phrase, or leaves one open.
        assert_eq!(list("رضى الله عنه ـ أَنَّ رَجُلاً ـ رضى الله عنه"), ["رضى", "الله", "عنه ـ", "أَنَّ", "رَجُلاً", "ـ رضى", "الله", "عنه"]);
        // A comma before it says nothing: pairs do.
        assert_eq!(list("مُعَاوِيَةَ، - قَالَ أَبُو مُعَاوِيَةَ، - عَنِ"), ["مُعَاوِيَةَ،", "- قَالَ", "أَبُو", "مُعَاوِيَةَ، -", "عَنِ"]);
        assert_eq!(list("- قَالَ - ثُمَّ"), ["- قَالَ -", "ثُمَّ"], "a text that opens with one");
        // The signs of direction the datasets put around it.
        assert_eq!(list("كَذَا \u{200F}-\u{200F} قَالَ \u{200F}-\u{200F} ثُمَّ").len(), 3);
        // Other scripts use a single dash, and keep theirs.
        assert_eq!(list("The word - then this - and that"), ["The", "word", "-", "then", "this", "-", "and", "that"]);
        assert_eq!(list("مَرَّةً-أُخْرَى ثُمَّ"), ["مَرَّةً-أُخْرَى", "ثُمَّ"], "a hyphen is no dash");
    }

    #[test]
    fn nothing_is_lost_however_narrow() {
        for text in ["神様は、慈悲深い。「はい」", "فَسَيَكْفِيكَهُمُ", "Unbelievable-things/and", "👩‍👩‍👧‍👦a", "ضِ ۗ", "x"] {
            for width in 0..12 {
                assert_eq!(rows(text, width).concat(), text, "{width}");
            }
        }
    }

    #[test]
    fn a_long_text_is_measured_a_few_times_a_row() {
        let text = "神".repeat(4000);
        let mut looks = 0;
        assert_eq!(row_end(&text, |end| { looks += 1; end <= 40 * "神".len() }), 40 * "神".len());
        assert!(looks < 16, "{looks}");
    }
}
