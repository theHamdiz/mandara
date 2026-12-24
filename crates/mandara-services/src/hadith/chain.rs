//! Where a hadith's chain of narrators (isnad) ends and the hadith itself
//! begins, so the reader can set the hadith first and the chain quietly.
//! Nothing is changed or removed: the text is only split into two verbatim
//! slices, and only what is certainly the chain is set apart.
//!
//! The chain is read word by word from the start: links (`حدثنا`, `عن`…),
//! names, "he said", a mention of the Prophet ﷺ and blessings. The first
//! word that can't belong to it begins the hadith, from the start of its
//! clause. When the chain leads straight to a quoted saying, the hadith
//! begins at the quotation mark. It always runs to the end of the text:
//! what the people of the story did and said before, between and after the
//! quoted words is part of it.
//!
//! When in doubt the chain is taken to end too early, never too late: a
//! few narrators too many stay in view, but no part of a story is hidden.

/// The quotation mark the dataset puts around spoken words.
const QUOTE: char = '"';
/// The dash around a parenthetical in a chain (`- يعني ابن فلان -`).
const DASH: &str = "-";
/// A parenthetical in a chain has at most this many words.
const MAX_ASIDE_WORDS: usize = 6;
/// So many words without a link are more than names.
const MAX_NAME_WORDS: usize = 9;
/// Clause separators in the dataset's Arabic.
const SEPARATORS: [char; 2] = ['،', ','];
/// A rest of fewer letters (`بمثله`: "the like of it") is not set apart from
/// its chain.
const MIN_REST_LETTERS: usize = 8;
/// Spaces, direction marks and punctuation around a saying.
const TRIM: [char; 7] = [' ', '\u{200F}', '\u{200E}', '.', '،', '\u{2009}', ':'];
/// "And" / "then", written onto the next word.
const PREFIXES: [char; 2] = ['و', 'ف'];

// The lists below are sorted, without marks and with every hamza-bearing
// alif written plain ([`bare`]).

/// Words that open a link of the chain (a leading "and" is allowed).
#[rustfmt::skip]
const OPENERS: [&str; 31] = [
    "اخبرته", "اخبرنا", "اخبرناه", "اخبرني", "اخبرنيه", "اخبره", "اخبرهم", "انبانا", "انباني", "انباه", "جميعا", "ح", "حدث", "حدثته", "حدثنا",
    "حدثناه", "حدثني", "حدثنيه", "حدثه", "حدثهم", "حدثهما", "سمع", "سمعا", "سمعت", "سمعنا", "سمعه", "عمن", "عن", "كلاهما", "كلهم", "وكلاهما",
];
/// "He said" and its kin: only a mention of the Prophet, blessings or another
/// link may follow inside the chain.
#[rustfmt::skip]
const SAID: [&str; 13] = [
    "ان", "انه", "انها", "انهم", "انهما", "تقول", "قال", "قالا", "قالت", "قالوا", "يحدث", "يخبر", "يقول",
];
/// Blessings after a name.
#[rustfmt::skip]
const BLESSINGS: [&str; 11] = [
    "الله", "تعالى", "رضى", "رضي", "صلى", "عليه", "عنه", "عنها", "عنهم", "عنهما", "وسلم",
];
/// A mention of the Prophet, or "to me".
#[rustfmt::skip]
const MENTIONS: [&str; 5] = [
    "النبي", "رسول", "لنا", "لي", "نبي",
];
/// Words a narrator's name never contains: with one of them the hadith
/// itself has begun (a leading "and" / "then" is allowed).
#[rustfmt::skip]
const NARRATIVE: [&str; 272] = [
    "اتانا", "اتاه", "اتى", "اتي", "اتيت", "اثنى", "احد", "احدكم", "احدهما", "اخذ", "اذ", "اذا", "ارادا", "اراه", "اربع", "ارسل", "ارسلني", "استيقظ",
    "اسري", "اشترى", "اصاب", "اصابتنا", "اصابنا", "اصابني", "اصحاب", "اصحابنا", "اطلب", "اعتمر", "اعطى", "افرغ", "الا", "الاسناد", "التي", "الحج",
    "الحديث", "الذي", "الرجل", "الزكاة", "الصلاة", "القوم", "الليل", "المدينة", "المسجد", "الناس", "النساء", "الى", "اليه", "اليهم", "امر", "امراة",
    "امراته", "امرنا", "امرني", "انا", "انت", "انشدك", "انك", "اني", "اهدى", "اهل", "ايضا", "باسناد", "باسناده", "باسنادهم", "باع", "بالمدينة",
    "بايع", "بايعت", "بحديث", "بعث", "بعثني", "بعد", "بعض", "بعضه", "بعضهم", "بلغ", "بلغنا", "بلغني", "بمثل", "بمثله", "بمعنى", "بنحو", "بنحوه", "به",
    "بهؤلاء", "بهذا", "بين", "بينه", "ترفعه", "تزوج", "تزوجها", "تموت", "توضا", "توفى", "توفي", "تيمم", "ثلاث", "ثلاثا", "ثلاثة", "ثم", "جاء", "جاءت",
    "جاءه", "جاءها", "جالس", "جلس", "جلست", "حتى", "حج", "حديث", "حديثه", "خبر", "خرج", "خرجت", "خرجنا", "خشينا", "خصومة", "دان", "دخل", "دخلت",
    "ذاك", "ذكر", "ذكرت", "ذلك", "رات", "راه", "راى", "رايت", "رجال", "رجل", "رجلا", "ركع", "رمضان", "زاد", "زادا", "زادوا", "زعم", "سئل", "سئلت",
    "سائل", "ساق", "سال", "سالت", "ساله", "سترت", "سجد", "سرق", "سقط", "سمى", "سنة", "شهد", "شهدت", "صام", "صلاة", "صليت", "صنعت", "صوم", "صيام",
    "ضرب", "طلق", "عام", "على", "علينا", "عند", "غدا", "غزا", "غزوت", "غزونا", "غير", "في", "فيما", "فيه", "فيها", "فيهم", "فيهما", "قائل", "قام",
    "قبل", "قبله", "قتل", "قد", "قدم", "قدمت", "قدمنا", "قلت", "قمت", "قول", "قوله", "قوم", "قيل", "كان", "كانت", "كانوا", "كتب", "كتبت", "كل", "كنا",
    "كنت", "كيف", "لا", "لحديث", "لعن", "لقي", "لقيت", "لقيته", "لك", "لم", "لما", "له", "لها", "لهم", "لهما", "لو", "ليس", "ليلة", "ما", "مات",
    "ماذا", "مثل", "مثله", "مشيت", "معناه", "مكة", "من", "منذ", "منه", "منها", "منهما", "نام", "نحن", "نحو", "نحوه", "نزل", "نزلت", "نساء", "نصوم",
    "نهى", "هاجر", "هذا", "هذه", "هزم", "هل", "هو", "هي", "وضوء", "وضوءا", "يؤكل", "يا", "ياكل", "يامر", "يبدو", "يتم", "يحج", "يخطب", "يذكر",
    "يذكرا", "يذكرون", "يزعم", "يسال", "يستشهد", "يصام", "يصلح", "يصلي", "يصوم", "يغضب", "يقرا", "يكون", "يناجز", "ينهى", "يوم", "يومئذ", "يوما",
];

/// `word` as the lists have it, written into `out`.
fn bare(word: &str, out: &mut String) {
    out.clear();
    out.extend(word.chars().filter_map(|c| match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => Some('ا'),
        c if c.is_alphabetic() && !is_mark(c) => Some(c),
        _ => None,
    }));
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0610..=0x061A | 0x0640 | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED)
}

fn listed(list: &[&str], word: &str) -> bool {
    list.binary_search(&word).is_ok()
}

/// `word` is in `list`, on its own or after one of `prefixes`.
fn listed_after(list: &[&str], word: &str, prefixes: &[char]) -> bool {
    listed(list, word) || word.strip_prefix(prefixes).is_some_and(|w| listed(list, w))
}

/// What the chain's words so far allow next.
#[derive(Copy, Clone, PartialEq, Eq)]
enum After {
    /// Nothing read yet.
    Start,
    /// A link, or this many words of names after it.
    Link(usize),
    /// "He said" or a mention of the Prophet.
    Said,
}

/// Byte range of the hadith without its chain in `arabic`: the whole text
/// when no chain can be told apart. Only a closing quotation mark, spaces
/// and a full stop may be left out after it.
pub fn split(arabic: &str) -> (usize, usize) {
    let text = arabic.trim();
    let from = arabic.len() - arabic.trim_start().len();
    let whole = (from, from + text.len());
    let start = hadith_start(text);
    if start == 0 || text[start..].chars().filter(|c| c.is_alphabetic() && !is_mark(*c)).count() < MIN_REST_LETTERS {
        return whole;
    }
    let rest = saying(&text[start..]).unwrap_or_else(|| text[start..].trim_start());
    let at = from + (rest.as_ptr() as usize - text.as_ptr() as usize);
    (at, at + rest.len())
}

/// The hadith without its chain, verbatim.
pub fn words(arabic: &str) -> &str {
    let (start, end) = split(arabic);
    &arabic[start..end]
}

/// The chain in front of a hadith that starts at byte `start`, without the
/// quotation mark that opens the saying after it.
pub fn before(arabic: &str, start: usize) -> &str {
    arabic[..start].trim().trim_end_matches(|c: char| c == QUOTE || TRIM.contains(&c))
}

/// The inside of `rest` when it is one quoted saying and nothing else.
fn saying(rest: &str) -> Option<&str> {
    let (_, inside) = rest.split_once(QUOTE).filter(|(before, _)| before.chars().all(|c| TRIM.contains(&c)))?;
    let (said, after) = inside.split_once(QUOTE).unwrap_or((inside, ""));
    after.chars().all(|c| TRIM.contains(&c)).then(|| said.trim_matches(&TRIM[..]))
}

/// Where the hadith begins in `text`: 0 without a chain.
fn hadith_start(text: &str) -> usize {
    let quote = text.find(QUOTE);
    let lead = &text[..quote.unwrap_or(text.len())];
    let mut words = lead.split_whitespace();
    let mut word = String::new();
    let mut after = After::Start;
    // The start of the clause being read, once there was a link.
    let mut clause = 0;
    while let Some(raw) = words.next() {
        bare(raw, &mut word);
        if word.is_empty() {
            if raw.contains(DASH) {
                // A parenthetical, skipped whole.
                match words.clone().take(MAX_ASIDE_WORDS + 1).position(|w| w.contains(DASH)) {
                    Some(close) => _ = words.nth(close),
                    None => return clause,
                }
            }
        } else if listed_after(&OPENERS, &word, &PREFIXES[..1]) {
            after = After::Link(0);
        } else if listed_after(&SAID, &word, &PREFIXES[..1]) || listed(&MENTIONS, &word) {
            after = After::Said;
        } else if !listed(&BLESSINGS, &word) {
            match after {
                After::Link(names) if names < MAX_NAME_WORDS && !listed_after(&NARRATIVE, &word, &PREFIXES) => after = After::Link(names + 1),
                _ => return clause,
            }
        }
        if raw.contains(SEPARATORS) && after != After::Start {
            clause = raw.as_ptr() as usize - text.as_ptr() as usize + raw.len();
            if let After::Link(names) = &mut after {
                *names = 0;
            }
        }
    }
    quote.unwrap_or(clause)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_lists_are_sorted_and_bare() {
        for list in [&OPENERS[..], &SAID, &BLESSINGS, &MENTIONS, &NARRATIVE] {
            assert!(list.is_sorted(), "{list:?}");
            let mut out = String::new();
            for word in list {
                bare(word, &mut out);
                assert_eq!(out, *word);
            }
        }
    }

    // Made-up words in the dataset's layouts (no hadith text typed here).
    #[test]
    fn a_chain_that_leads_to_a_saying_ends_at_its_quotation_mark() {
        let text = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ قَالَ ‏ \"‏ كَلاَمٌ طَيِّبٌ جَمِيلٌ ‏\"‏‏.‏";
        assert_eq!(words(text), "كَلاَمٌ طَيِّبٌ جَمِيلٌ");
        assert_eq!(before(text, split(text).0), "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ قَالَ");
        let prophet = "حَدَّثَنَا فُلاَنٌ، - يَعْنِي ابْنَ فُلاَنٍ - عَنْ فُلاَنٍ، رضى الله عنه أَنَّ النَّبِيَّ صلى الله عليه وسلم قَالَ \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" .";
        assert_eq!(words(prophet), "كَلاَمٌ طَيِّبٌ جَمِيلٌ");
        // An opening mark without its closing one runs to the end.
        let open = "حَدَّثَنَا فُلاَنٌ، قَالَ : \" كَلاَمٌ طَيِّبٌ جَمِيلٌ وَحَسَنٌ";
        assert_eq!(words(open), "كَلاَمٌ طَيِّبٌ جَمِيلٌ وَحَسَنٌ");
    }

    #[test]
    fn the_story_around_the_quoted_words_is_never_set_apart() {
        // Before the first quotation mark …
        let story = "حَدَّثَنَا فُلاَنٌ، حَدَّثَنِي أَبِي قَالَ قَدِمْنَا السُّوقَ وَنَحْنُ جَمَاعَةٌ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \" . قَالَ فَرَجَعْنَا إِلَى الْبَيْتِ .";
        assert_eq!(words(story), "حَدَّثَنِي أَبِي قَالَ قَدِمْنَا السُّوقَ وَنَحْنُ جَمَاعَةٌ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \" . قَالَ فَرَجَعْنَا إِلَى الْبَيْتِ .");
        // … and after the last one, with both marks kept.
        let after = "حَدَّثَنَا فُلاَنٌ، قَالَ \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" . وَحَدَّثَنِي فُلاَنٌ بِمِثْلِهِ وَزَادَ \" كَلاَمٌ آخَرُ \" .";
        assert_eq!(words(after), "\" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" . وَحَدَّثَنِي فُلاَنٌ بِمِثْلِهِ وَزَادَ \" كَلاَمٌ آخَرُ \" .");
    }

    #[test]
    fn unquoted_chains_end_where_the_telling_begins() {
        let text = "حَدَّثَنَا فُلاَنٌ، حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنِ بْنِ فُلاَنٍ، أَنَّهُ قَالَ جَاءَ رَجُلٌ إِلَى الْمَسْجِدِ فَسَأَلَ عَنْ أَمْرٍ";
        assert_eq!(words(text), "أَنَّهُ قَالَ جَاءَ رَجُلٌ إِلَى الْمَسْجِدِ فَسَأَلَ عَنْ أَمْرٍ");
        // A comma inside a name, a parenthetical and "he said" stay in the chain.
        let aside = "حَدَّثَنَا فُلاَنُ بْنُ، فُلاَنٍ أَخْبَرَنَا فُلاَنٌ، - يَعْنِي ابْنَ فُلاَنٍ - عَنْ فُلاَنٍ، قَالَ حَدَّثَنَا فُلاَنٌ، أَنَّ رَجُلاً كَانَ إِذَا ذَهَبَ إِلَى السُّوقِ أَبْعَدَ";
        assert_eq!(words(aside), "أَنَّ رَجُلاً كَانَ إِذَا ذَهَبَ إِلَى السُّوقِ أَبْعَدَ");
        // A telling right after a narrator's name, with no "he said".
        let bare = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، كَانَ الْكَلاَمُ طَيِّبًا، وَكَانَ جَمِيلاً";
        assert_eq!(words(bare), "كَانَ الْكَلاَمُ طَيِّبًا، وَكَانَ جَمِيلاً");
        // A dash that opens no parenthetical ends the chain.
        let dash = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ - ثُمَّ كَلاَمٌ طَيِّبٌ جَمِيلٌ حَسَنٌ وَكَلاَمٌ آخَرُ";
        assert_eq!(words(dash), "عَنْ فُلاَنٍ - ثُمَّ كَلاَمٌ طَيِّبٌ جَمِيلٌ حَسَنٌ وَكَلاَمٌ آخَرُ");
    }

    #[test]
    fn a_text_without_a_chain_is_whole() {
        for text in [" الْكَلاَمُ الطَّيِّبُ صَدَقَةٌ وَالْبِرُّ ", "حَدَّثَنَا فُلاَنٌ، بِمِثْلِهِ", "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ،", ""] {
            assert_eq!(words(text), text.trim());
        }
    }

    /// The whole of the bundled hadith: what is left out in front of each is
    /// only links, names, blessings and "he said".
    #[test]
    fn no_bundled_hadith_loses_a_part_of_its_story() {
        for h in crate::jannah::data::all_hadith() {
            let (start, end) = split(&h.arabic);
            let (chain, after) = (&h.arabic[..start], &h.arabic[end..]);
            assert!(after.chars().all(|c| TRIM.contains(&c) || c == QUOTE), "{}: {after}", h.id);
            let mut out = String::new();
            for word in chain.split_whitespace() {
                bare(word, &mut out);
                let link = listed(&OPENERS, &out) || listed(&SAID, &out) || listed(&BLESSINGS, &out);
                assert!(link || chain.contains(DASH) || !listed_after(&NARRATIVE, &out, &PREFIXES), "{}: {word}", h.id);
            }
        }
    }
}
