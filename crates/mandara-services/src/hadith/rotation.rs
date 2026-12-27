//! The hadith of the day (or the hour): one hadith per period, the same on
//! every surface, from the collections chosen for it (Bukhari and Muslim
//! by default, so it is always sahih). The pool is every hadith whose
//! words are a quoted saying of a readable length; a shuffled order walks
//! the whole pool before anything repeats (Jannah's rotation:
//! [`crate::jannah::rotation`]). Pure: the date and the pool decide.

use super::collections::Collection;
use super::data::Library;

pub use crate::jannah::rotation::{Rotate, next_boundary, period};

/// The order's seed.
const SEED: u64 = 0x6861_6469_7468_0001;
/// The words of a daily hadith run between these many characters: long
/// enough to stand alone, short enough for a card.
pub const MIN_WORDS: usize = 40;
pub const MAX_WORDS: usize = 600;
/// The version of [`super::chain::split_of`]: a saved card holds the words as
/// an earlier rule cut them.
const WORDS_RULE: u8 = 6;
/// The dataset's quotation mark: a quoted saying.
const QUOTE: char = '"';

/// The hadith of `lib` that may be the hadith of the day.
pub fn eligible(lib: &Library) -> Vec<u32> {
    lib.hadith
        .iter()
        .enumerate()
        .filter(|(_, h)| fits(&h.arabic, h.words()))
        .map(|(i, _)| i as u32)
        .collect()
}

/// Whether a hadith may be the hadith of the day: its whole Arabic, and its
/// words without the chain.
fn fits(arabic: &str, words: &str) -> bool {
    arabic.contains(QUOTE) && (MIN_WORDS..=MAX_WORDS).contains(&words.chars().count())
}

/// [`fits`] for a hadith's text in `c`'s file.
pub fn eligible_text(c: Collection, arabic: &str) -> bool {
    arabic.contains(QUOTE) && {
        let (from, to) = super::chain::split_of(c, arabic);
        fits(arabic, &arabic[from..to])
    }
}

/// The pool over several collections, in the library's order.
pub fn pool(libs: &[(Collection, &Library)]) -> Vec<(Collection, u32)> {
    let mut libs: Vec<&(Collection, &Library)> = libs.iter().collect();
    libs.sort_by_key(|(c, _)| *c);
    libs.into_iter().flat_map(|(c, l)| eligible(l).into_iter().map(move |i| (*c, i))).collect()
}

/// The place in a pool of `n` for `slot` (a period). Consecutive slots
/// never show the same hadith, not even where one round of the order ends
/// and the next begins ([`crate::jannah::rotation::round_order`]).
pub fn pick(n: usize, slot: i64) -> Option<usize> {
    crate::jannah::rotation::nth_index(n, SEED, slot)
}

/// Where `slot`'s hadith stands in the pool's current round: `(place,
/// pool size)`.
pub fn place(n: usize, slot: i64) -> Option<(usize, usize)> {
    crate::jannah::rotation::round_place(n, slot)
}

/// What a cached "today" was picked from: the collections and the
/// meaning's language, and how the words are told from the chain (a change
/// picks again).
pub fn pool_key(collections: &[Collection], lang: Option<&str>) -> String {
    let mut ids: Vec<&str> = collections.iter().map(|c| c.id()).collect();
    ids.sort_unstable();
    format!("{}|{}|{WORDS_RULE}", ids.join(","), lang.unwrap_or("ara"))
}

#[cfg(test)]
mod tests {
    use super::super::data::tests::sample;
    use super::super::data::{Library, parse};
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_round_shows_every_hadith_once() {
        let n = 37;
        let start = 739_000 * n as i64;
        let seen: HashSet<usize> = (start..start + n as i64).filter_map(|s| pick(n, s)).collect();
        assert_eq!(seen.len(), n);
        assert_eq!(pick(n, 5), pick(n, 5));
        assert_eq!(pick(0, 5), None);
        assert!(pick(n, -3).is_some());
    }

    #[test]
    fn peeking_on_never_lands_on_the_hadith_just_shown() {
        // Across several round boundaries, and for the tiniest pools.
        for n in [1usize, 2, 3, 4, 37, 500] {
            let len = n as i64;
            let seq: Vec<usize> = (-2 * len - 3..3 * len + 3).filter_map(|s| pick(n, s)).collect();
            if n > 1 {
                assert!(seq.windows(2).all(|w| w[0] != w[1]), "n {n}");
            } else {
                assert!(seq.iter().all(|i| *i == 0));
            }
        }
        assert_eq!(place(37, 37 * 9 + 4), Some((5, 37)));
        assert_eq!(place(0, 1), None);
    }

    #[test]
    fn the_pool_keeps_quoted_sayings_of_a_readable_length() {
        let c = Collection::Nawawi;
        let mut short = parse(&sample(c, 42, "ara")).unwrap();
        short.hadiths.iter_mut().for_each(|h| h.text = "قَالَ \" كَلاَمٌ \"".into());
        let lib = Library::build(c, short, None).unwrap();
        // The samples' texts are short: none qualifies.
        assert!(eligible(&lib).is_empty());
        assert!(pool(&[(c, &lib)]).is_empty());
        // Two long enough quoted sayings, one unquoted, one far too long.
        let mut raw = parse(&sample(c, 42, "ara")).unwrap();
        raw.hadiths.iter_mut().for_each(|h| h.text = "قَالَ \" كَلاَمٌ \"".into());
        let words = "كَلِمَةٌ طَيِّبَةٌ ".repeat(4);
        raw.hadiths[3].text = format!("حَدَّثَنَا فُلاَنٌ، قَالَ \" {words} \"");
        raw.hadiths[9].text = format!("حَدَّثَنَا فُلاَنٌ، قَالَ \" {words} \"");
        raw.hadiths[10].text = format!("{words}{words}");
        raw.hadiths[11].text = format!("قَالَ \" {} \"", words.repeat(20));
        let lib = Library::build(c, raw, None).unwrap();
        assert_eq!(eligible(&lib), vec![3, 9]);
        assert_eq!(pool(&[(c, &lib)]), vec![(c, 3), (c, 9)]);
        assert_eq!(pool_key(&[Collection::Muslim, Collection::Bukhari], Some("eng")), "bukhari,muslim|eng|6");
        assert_eq!(pool_key(&[Collection::Bukhari], None), "bukhari|ara|6");
    }
}