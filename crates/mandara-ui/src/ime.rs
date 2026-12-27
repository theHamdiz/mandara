//! Shared UTF-8 ↔ UTF-16 offset conversion and IME composition state helpers
//! for GPUI's [`gpui::EntityInputHandler`] implementations (`TextField` and
//! `LauncherView`).

use std::borrow::Cow;
use std::ops::Range;

use crate::text_field::floor_boundary;

/// Background tint opacity behind active IME preedit (composing) text.
pub(crate) const PREEDIT_BG_ALPHA: f32 = 0.12;
/// Underline thickness for active IME preedit text, in logical pixels.
pub(crate) const PREEDIT_UNDERLINE_PX: f32 = 1.5;
/// Underline opacity for active IME preedit text.
pub(crate) const PREEDIT_UNDERLINE_ALPHA: f32 = 0.8;

/// Replaces CR/LF characters with spaces for single-line text inputs without
/// allocating when no line break is present.
pub(crate) fn sanitize_single_line(text: &str) -> Cow<'_, str> {
    if text.contains(['\r', '\n']) {
        Cow::Owned(text.replace(['\r', '\n'], " "))
    } else {
        Cow::Borrowed(text)
    }
}

/// Converts a UTF-8 byte offset in `text` (clamped to a char boundary) into
/// a UTF-16 code-unit offset.
pub(crate) fn utf8_to_utf16(text: &str, byte_offset: usize) -> usize {
    let clamped = floor_boundary(text, byte_offset);
    text[..clamped].chars().map(char::len_utf16).sum()
}

/// Converts a UTF-16 code-unit offset into a valid UTF-8 byte offset in `text`.
/// An offset landing inside a UTF-16 surrogate pair floors to that character's
/// start; an offset past the end clamps to `text.len()`.
pub(crate) fn utf16_to_utf8(text: &str, utf16_offset: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let next = utf16 + ch.len_utf16();
        if utf16_offset < next {
            return byte_idx;
        }
        utf16 = next;
    }
    text.len()
}

/// Converts a UTF-8 byte range in `text` into a UTF-16 code-unit range.
pub(crate) fn range_utf8_to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf8_to_utf16(text, range.start);
    let end = utf8_to_utf16(text, range.end.max(range.start));
    start..end
}

/// Converts a UTF-16 code-unit range into a valid UTF-8 byte range in `text`.
pub(crate) fn range_utf16_to_utf8(text: &str, range: Range<usize>) -> Range<usize> {
    let start = utf16_to_utf8(text, range.start);
    let end = utf16_to_utf8(text, range.end.max(range.start));
    start..end
}

/// Clamps an optional IME marked (preedit) UTF-8 byte range to valid character
/// boundaries, returning `None` if the clamped range is empty.
pub(crate) fn clamp_marked_range(
    text: &str,
    marked: Option<Range<usize>>,
) -> Option<Range<usize>> {
    let range = marked?;
    let start = floor_boundary(text, range.start);
    let end = floor_boundary(text, range.end);
    (start < end).then_some(start..end)
}

/// Resolves the UTF-8 byte range that an IME commit or preedit should replace:
/// explicit `range_utf16` first, then active `marked` preedit, then current
/// `selection`, otherwise an empty insertion at `caret`.
pub(crate) fn target_range(
    text: &str,
    range_utf16: Option<Range<usize>>,
    marked: Option<Range<usize>>,
    selection: Option<Range<usize>>,
    caret: usize,
) -> Range<usize> {
    if let Some(range) = range_utf16 {
        return range_utf16_to_utf8(text, range);
    }
    if let Some(marked) = clamp_marked_range(text, marked) {
        return marked;
    }
    if let Some(sel) = selection {
        let start = floor_boundary(text, sel.start);
        let end = floor_boundary(text, sel.end.max(sel.start));
        return start..end;
    }
    let at = floor_boundary(text, caret);
    at..at
}

/// Applies an IME text commit (`replace_text_in_range`), clearing any active
/// preedit range and updating `caret` and `anchor`.
pub(crate) fn apply_commit(
    text: &mut String,
    caret: &mut usize,
    anchor: &mut Option<usize>,
    marked: &mut Option<Range<usize>>,
    range_utf16: Option<Range<usize>>,
    insert: &str,
    max_bytes: Option<usize>,
) {
    let selection = anchor
        .map(|a| floor_boundary(text, a))
        .filter(|a| *a != floor_boundary(text, *caret))
        .map(|a| {
            let c = floor_boundary(text, *caret);
            a.min(c)..a.max(c)
        });
    let replace = target_range(text, range_utf16, marked.clone(), selection, *caret);
    let room = max_bytes.map_or(insert.len(), |limit| {
        limit.saturating_sub(text.len() - replace.len())
    });
    let slice = &insert[..floor_boundary(insert, room)];
    text.replace_range(replace.clone(), slice);
    *caret = replace.start + slice.len();
    *anchor = None;
    *marked = None;
}

/// Applies an IME preedit update (`replace_and_mark_text_in_range`), setting
/// `marked` to the newly inserted preedit slice (or `None` when empty) and
/// positioning `caret`/`anchor` according to `new_selected_utf16` (relative to
/// the inserted text) or at the end of the preedit.
pub(crate) fn apply_preedit(
    text: &mut String,
    caret: &mut usize,
    anchor: &mut Option<usize>,
    marked: &mut Option<Range<usize>>,
    range_utf16: Option<Range<usize>>,
    new_text: &str,
    new_selected_utf16: Option<Range<usize>>,
    max_bytes: Option<usize>,
) {
    let selection = anchor
        .map(|a| floor_boundary(text, a))
        .filter(|a| *a != floor_boundary(text, *caret))
        .map(|a| {
            let c = floor_boundary(text, *caret);
            a.min(c)..a.max(c)
        });
    let replace = target_range(text, range_utf16, marked.clone(), selection, *caret);
    let room = max_bytes.map_or(new_text.len(), |limit| {
        limit.saturating_sub(text.len() - replace.len())
    });
    let slice = &new_text[..floor_boundary(new_text, room)];
    text.replace_range(replace.clone(), slice);
    let end = replace.start + slice.len();
    *marked = (!slice.is_empty()).then_some(replace.start..end);
    if let Some(sel) = new_selected_utf16 {
        let sel_utf8 = range_utf16_to_utf8(slice, sel);
        let sel_start = replace.start + sel_utf8.start;
        let sel_end = replace.start + sel_utf8.end;
        *caret = sel_end;
        *anchor = (sel_start != sel_end).then_some(sel_start);
    } else {
        *caret = end;
        *anchor = None;
    }
}

/// Clears an active IME marked range, keeping the composed text in place.
/// If the caret/anchor only selected inside that preedit (for example from a
/// Wayland `PreeditString` cursor span), collapses the selection to the end of
/// the unmarked range so subsequent typing does not overwrite the committed text.
pub(crate) fn finish_unmark(
    text: &str,
    caret: &mut usize,
    anchor: &mut Option<usize>,
    marked: &mut Option<Range<usize>>,
) -> bool {
    let Some(range) = marked.take() else {
        return false;
    };
    let start = floor_boundary(text, range.start);
    let end = floor_boundary(text, range.end.max(range.start));
    if let Some(a) = *anchor
        && a >= start
        && a <= end
        && *caret >= start
        && *caret <= end
    {
        *anchor = None;
        *caret = end;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_utf16_round_trip_ascii_hangul_and_emoji() {
        // 'a' (1B, 1u16), '한' (3B, 1u16), '😀' (4B, 2u16), '글' (3B, 1u16)
        let s = "a한😀글";
        assert_eq!(utf8_to_utf16(s, 0), 0);
        assert_eq!(utf8_to_utf16(s, 1), 1);
        assert_eq!(utf8_to_utf16(s, 4), 2);
        assert_eq!(utf8_to_utf16(s, 8), 4);
        assert_eq!(utf8_to_utf16(s, s.len()), 5);

        assert_eq!(utf16_to_utf8(s, 0), 0);
        assert_eq!(utf16_to_utf8(s, 1), 1);
        assert_eq!(utf16_to_utf8(s, 2), 4);
        // Inside the surrogate pair for '😀' floors cleanly to its UTF-8 start.
        assert_eq!(utf16_to_utf8(s, 3), 4);
        assert_eq!(utf16_to_utf8(s, 4), 8);
        assert_eq!(utf16_to_utf8(s, 5), s.len());
        assert_eq!(utf16_to_utf8(s, 99), s.len());
    }

    #[test]
    fn hangul_preedit_commit_and_cancel_sequence() {
        let mut text = String::new();
        let mut caret = 0;
        let mut anchor = None;
        let mut marked = None;

        // ㅎ → 하 → 한 (preedit updates replace previous marked range)
        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "ㅎ", None, None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("ㅎ", 3, Some(0..3)));

        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "하", None, None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("하", 3, Some(0..3)));

        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "한", None, None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("한", 3, Some(0..3)));

        // Commit "한" then start preedit "ㄱ" → "글"
        apply_commit(&mut text, &mut caret, &mut anchor, &mut marked, None, "한", None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("한", 3, None));

        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "ㄱ", None, None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("한ㄱ", 6, Some(3..6)));

        // Cancelling preedit (Wayland Done with None -> DeleteText on marked range)
        let m_utf16 = marked.clone().map(|r| range_utf8_to_utf16(&text, r));
        apply_commit(&mut text, &mut caret, &mut anchor, &mut marked, m_utf16, "", None);
        assert_eq!((text.as_str(), caret, marked.clone()), ("한", 3, None));
    }

    #[test]
    fn preedit_replaces_active_selection_and_respects_max_bytes() {
        let mut text = String::from("hello world");
        let mut caret = 11;
        let mut anchor = Some(6);
        let mut marked = None;

        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "세계", None, None);
        assert_eq!(text, "hello 세계");
        assert_eq!(marked, Some(6..12));
        assert_eq!(anchor, None);

        // Enforce max_bytes on commit without splitting UTF-8 code points.
        apply_commit(&mut text, &mut caret, &mut anchor, &mut marked, None, "세계평화", Some(12));
        assert_eq!(text, "hello 세계");
        assert_eq!(marked, None);
    }

    #[test]
    fn preedit_respects_custom_selected_range() {
        let mut text = String::from("ab");
        let mut caret = 1;
        let mut anchor = None;
        let mut marked = None;

        apply_preedit(
            &mut text,
            &mut caret,
            &mut anchor,
            &mut marked,
            None,
            "한글",
            Some(1..2),
            None,
        );
        assert_eq!(text, "a한글b");
        assert_eq!(marked, Some(1..7));
        assert_eq!(anchor, Some(4));
        assert_eq!(caret, 7);

        // Unmarking collapses preedit-internal selection so the composed text
        // stays committed rather than highlighted for overwrite.
        assert!(finish_unmark(&text, &mut caret, &mut anchor, &mut marked));
        assert_eq!((marked, anchor, caret), (None, None, 7));
        assert!(!finish_unmark(&text, &mut caret, &mut anchor, &mut None));
    }

    #[test]
    fn finish_unmark_preserves_selection_outside_marked_range() {
        let text = String::from("hello 한 world");
        let mut caret = text.len();
        let mut anchor = Some(0);
        let mut marked = Some(6..9);

        assert!(finish_unmark(&text, &mut caret, &mut anchor, &mut marked));
        assert_eq!((marked, anchor, caret), (None, Some(0), text.len()));
    }

    #[test]
    fn preedit_respects_max_bytes_and_empty_cancel() {
        let mut text = String::from("ab");
        let mut caret = 2;
        let mut anchor = None;
        let mut marked = None;

        // Room is 4 bytes -> only 1 Hangul syllable ("한", 3B) fits, and
        // `new_selected_utf16` past the truncated slice clamps cleanly.
        apply_preedit(
            &mut text,
            &mut caret,
            &mut anchor,
            &mut marked,
            None,
            "한글",
            Some(1..2),
            Some(6),
        );
        assert_eq!(text, "ab한");
        assert_eq!(marked, Some(2..5));
        assert_eq!((anchor, caret), (None, 5));

        // Empty preedit clears the active marked range (e.g. Backspace on last jamo).
        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, None, "", None, Some(6));
        assert_eq!(text, "ab");
        assert_eq!((marked.clone(), anchor, caret), (None, None, 2));

        // Zero remaining room inserts nothing and leaves marked as None.
        apply_preedit(
            &mut text,
            &mut caret,
            &mut anchor,
            &mut marked,
            None,
            "한",
            Some(0..1),
            Some(2),
        );
        assert_eq!(text, "ab");
        assert_eq!((marked, anchor, caret), (None, None, 2));
    }

    #[test]
    fn inverted_out_of_bounds_and_surrogate_ranges_never_panic() {
        let mut text = String::from("a😀b");
        let mut caret = text.len();
        let mut anchor = None;
        let mut marked = None;

        // Inverted UTF-16 range (`2..1`) clamps to empty range at start (`2 -> 1`, flooring inside '😀').
        #[expect(clippy::reversed_empty_ranges, reason = "explicitly tests inverted UTF-16 ranges")]
        let inverted = 2..1;
        apply_commit(&mut text, &mut caret, &mut anchor, &mut marked, Some(inverted), "X", None);
        assert_eq!(text, "aX😀b");

        // Surrogate-pair range (`2..4` on "aX😀b": '😀' is UTF-16 2..4) replaces '😀'.
        apply_preedit(&mut text, &mut caret, &mut anchor, &mut marked, Some(2..4), "한", None, None);
        assert_eq!(text, "aX한b");
        assert_eq!(marked, Some(2..5));

        // Out-of-bounds UTF-16 range appends cleanly at the end.
        apply_commit(&mut text, &mut caret, &mut anchor, &mut marked, Some(99..120), "!", None);
        assert_eq!(text, "aX한b!");
        assert_eq!((marked, caret), (None, text.len()));
    }

    #[test]
    fn sanitize_single_line_replaces_breaks_without_copying_clean_text() {
        assert!(matches!(sanitize_single_line("한글 text"), Cow::Borrowed("한글 text")));
        assert_eq!(sanitize_single_line("a\nb\rc").as_ref(), "a b c");
    }
}
