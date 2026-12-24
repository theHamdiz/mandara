//! Whether the "I" of a hadith is surely the narrator it is shown with.
//!
//! After the Prophet's words ﷺ, or a sentence about him, the telling may go
//! on outside the quotation marks with someone who was set apart with the
//! chain: "he said: so I went to Jabir and told him of it", "I asked Nafi'".
//! Under the last narrator's name that "I" would be read as the wrong person.
//! So the words outside the quotation marks are read once more, from the end
//! of the chain on, and a text with an "I" (or "we") that may be an earlier
//! narrator's is shown whole.
//!
//! Such an "I" is taken for the narrator's own only when the telling itself
//! began with it ("I was with the Prophet ﷺ …"), or it spoke with the
//! Prophet ﷺ. Even then these are not certain: a report told on ("he said:
//! so I went …", "I told Ibrahim …", "I heard Abu l-Zubayr …"), a question
//! out of nowhere ("… to Mecca. I said: did you stay?") and "I think he
//! said". More is shown whole than would have to be; that is the safe side.
//! A speaker named right there ("Sa'd said: I …") is no doubt.
//!
//! The dataset is fully marked, and the marks are what tells "I said" from
//! "she said" and "you said".

use super::chain::{PREFIXES, QUOTE, bare, is_mark, listed, listed_after};

// Sorted, without marks and with every hamza-bearing alif written plain.

/// Nouns that end like "I did" (`بيت`, `البيت`, `بيته`).
#[rustfmt::skip]
const NOUNS: &[&str] = &[
    "اخت", "بنت", "بيت", "تبيت", "تحت", "تشميت", "خريت", "زيت", "سبت", "صلت", "صوت", "طست", "مبيت", "موت", "نبيت", "وقت", "وكت", "يبيت",
];
/// Words that end like "we did" and are none: "to us", "tell us", "his eyes".
#[rustfmt::skip]
const NOT_WE: &[&str] = &[
    "ابناه", "ابناهما", "اثنا", "اخبرنا", "ادناك", "ادناه", "ادناها", "ادناهم", "ارحمنا", "اسقنا", "اغثنا", "الينا", "انصرنا", "بينا", "حدثنا",
    "حوالينا", "دعنا", "علينا", "عيناك", "عيناه", "لدينا", "معناه", "معناها", "يمناه",
];
/// "We did" where no mark tells it.
const WE: &[&str] = &["اعطينا", "اوتينا", "بقينا", "خشينا", "رضينا", "ظننا", "غشينا", "كنا", "لقينا", "نسينا", "نهينا"];
/// "He said" and its kin.
const SPEAKS: &[&str] = &["تقول", "قال", "قالا", "قالت", "قالوا", "يقول", "يقولون"];
/// "He said" before the words of the one who tells it on.
const SAID: &[&str] = &["قال", "قالت"];
const THEY_SAID: &[&str] = &["قالا", "قالوا"];
/// "I said", "we said".
const I_SAID: &[&str] = &["قلت", "قلنا"];
/// What one does with a report: "I met", "I heard", "I asked".
#[rustfmt::skip]
const MET: &[&str] = &[
    "اتيت", "اتينا", "سالت", "سالنا", "سمعت", "سمعنا", "لقيت", "لقينا", "نميت",
];
/// "I told", "I mentioned it": the one it was told to comes after "to".
#[rustfmt::skip]
const TOLD_ON: &[&str] = &[
    "اخبرت", "اخبرته", "حدثت", "حدثته", "حدثنا", "ذكرت", "ذكرته", "ذكرتها", "ذكرنا", "ذكرناه",
];
/// "Told me", "told us".
const TOLD_ME: &[&str] = &["اخبرنا", "اخبرني", "انباني", "حدثنا", "حدثناه", "حدثني", "حدثنيه"];
/// "I (don't) know", "I think he said": one who passes it on.
const UNSURE: &[&str] = &["احسب", "احسبه", "ادري", "اظن", "اظنه"];
/// Small words between "he said" and his verb ("he said: and I had seen").
const SMALL: &[&str] = &["انا", "ثم", "حتى", "قد", "لقد", "لما"];
/// "Not".
const NOT: &[&str] = &["لا", "ما"];
/// Names without the ending `ـًا` after "I heard", "I asked".
const NAMES: &[&str] = &["ابا", "ابن", "ابنة", "ابي", "اسماء", "الزهري", "ام", "جابرا", "عائشة", "عبد", "عطاء", "عمر"];
/// Words that begin like "to so-and-so" and name nobody.
#[rustfmt::skip]
const NOBODY: &[&str] = &[
    "لئن", "لاصحابي", "لامراتي", "لامي", "لاهلي", "لبيك", "لرسول", "لست", "لعل", "لعله", "لقد", "لكم", "لكن", "للنبي", "لما", "لنا", "لنفسي", "لها",
    "لهم", "لهما", "ليت", "ليتنى", "ليتني", "ليس",
];
/// Particles between a verb and the Prophet ("I went to the Prophet").
const TOWARDS: &[&str] = &["الى", "خلف", "على", "عن", "عند", "مع", "من"];

/// How far "I said" is looked through for "O Messenger of Allah".
const MAX_ADDRESS_WORDS: usize = 8;
/// How far "I mentioned" is looked through for "to so-and-so".
const MAX_HEARER_WORDS: usize = 5;
/// How far before a verb "O Messenger of Allah, I …" is looked for.
const MAX_PLEA_WORDS: usize = 7;

/// How many of [`SMALL`] may stand in a row.
const MAX_SMALL_WORDS: usize = 2;

/// A letter's marks, as bits.
const DAMMA: u8 = 1;
const SUKUN: u8 = 2;
const SHADDA: u8 = 4;
const KASRA: u8 = 8;

/// The last letters of a word with their marks, the last one first.
struct Ending {
    letters: [(char, u8); Self::MOST],
    len: usize,
}

impl Ending {
    /// "Him", three letters of the verb and room to spare.
    const MOST: usize = 7;

    fn of(word: &str) -> Self {
        let mut e = Ending { letters: [('\0', 0); Self::MOST], len: 0 };
        let mut marks = 0;
        for c in word.chars().rev() {
            match c {
                '\u{064F}' => marks |= DAMMA,
                '\u{0652}' => marks |= SUKUN,
                '\u{0651}' => marks |= SHADDA,
                '\u{0650}' => marks |= KASRA,
                c if c.is_alphabetic() && !is_mark(c) => {
                    if e.len == Self::MOST {
                        break;
                    }
                    e.letters[e.len] = (c, marks);
                    (e.len, marks) = (e.len + 1, 0);
                }
                _ => {}
            }
        }
        e
    }

    fn letter(&self, i: usize) -> (char, u8) {
        self.letters.get(i).copied().unwrap_or(('\0', 0))
    }

    /// How many letters at the end are "him", "her", "them"…, for each way
    /// to read it.
    fn objects(&self) -> impl Iterator<Item = usize> {
        let (last, next) = (self.letter(0).0, self.letter(1).0);
        let one = matches!(last, 'ه' | 'ك').then_some(1);
        let two = matches!((next, last), ('ه', 'ا' | 'م' | 'ن') | ('ك', 'م' | 'ه')).then_some(2);
        let three = (self.letter(2).0 == 'ه' && next == 'م' && last == 'ا').then_some(3);
        [Some(0), one, two, three].into_iter().flatten()
    }

    /// The letters of the object after "I did"; `None`: it is no such verb.
    fn i_did(&self) -> Option<usize> {
        self.objects().find(|n| {
            let ((letter, marks), (before, its)) = (self.letter(*n), self.letter(n + 1));
            // `رَضِيتُ`: the long vowel has no mark of its own.
            let long = before == 'ي' && its == 0 && self.letter(n + 2).1 & KASRA != 0;
            letter == 'ت' && marks & DAMMA != 0 && (marks & SHADDA != 0 || its & SUKUN != 0 || long)
        })
    }

    /// Whether it ends as "we did (it)".
    fn we_did(&self) -> bool {
        self.objects().any(|n| self.letter(n).0 == 'ا' && self.letter(n + 1).0 == 'ن' && self.letter(n + 1).1 & SHADDA == 0 && self.letter(n + 2).1 & SUKUN != 0)
    }
}

/// Whether `raw` (`word` as the lists have it) is a verb of an "I" or a "we".
fn first_person(raw: &str, word: &str) -> bool {
    let plain = word.strip_prefix(PREFIXES).unwrap_or(word);
    let ending = Ending::of(raw);
    if let Some(object) = ending.i_did() {
        // `وقت`: the "and" may be the noun's own letter.
        return ![word, plain].iter().any(|w| {
            let stem = object.checked_sub(1).and_then(|n| w.char_indices().rev().nth(n)).map_or(*w, |(at, _)| &w[..at]);
            listed(NOUNS, stem.strip_prefix("ال").unwrap_or(stem))
        });
    }
    listed_after(WE, word, &PREFIXES) || ending.we_did() && !listed_after(NOT_WE, word, &PREFIXES)
}

/// The words of a telling outside quotation marks and verses.
struct Telling<'a> {
    words: Vec<Word<'a>>,
    bare: String,
}

struct Word<'a> {
    raw: &'a str,
    bare: (usize, usize),
    /// It opens a sentence.
    opens: bool,
}

impl<'a> Telling<'a> {
    /// A quotation or a verse is one word without letters.
    fn of(text: &'a str) -> Self {
        let mut t = Telling { words: Vec::new(), bare: String::new() };
        // A mark that is never closed: read what may be a quotation too.
        let closed = text.matches(QUOTE).count().is_multiple_of(2);
        let (mut opens, mut verse) = (true, false);
        for (n, part) in text.split(QUOTE).enumerate() {
            if n > 0 {
                t.push("", false);
                (opens, verse) = (true, false);
            }
            if closed && n % 2 == 1 {
                continue;
            }
            for raw in part.split_whitespace() {
                if raw.contains('{') {
                    t.push("", false);
                    verse = true;
                }
                if !verse && t.push(raw, opens) {
                    opens = false;
                }
                verse &= !raw.contains('}');
                opens |= raw.contains('.');
            }
        }
        t
    }

    /// Whether `raw` has letters, so that it was added (the sign of a
    /// quotation always is).
    fn push(&mut self, raw: &'a str, opens: bool) -> bool {
        let from = self.bare.len();
        bare(raw, &mut self.bare);
        let word = self.bare.len() > from;
        if word || raw.is_empty() {
            self.words.push(Word { raw, bare: (from, self.bare.len()), opens });
        }
        word
    }

    /// Word `i` as the lists have it (empty for a quotation and past the
    /// ends).
    fn word(&self, i: usize) -> &str {
        self.words.get(i).map_or("", |w| &self.bare[w.bare.0..w.bare.1])
    }

    fn opens(&self, i: usize) -> bool {
        self.words.get(i).is_some_and(|w| w.opens)
    }

    /// Whether word `i` is in `list`, with or without "and".
    fn is(&self, i: usize, list: &[&str]) -> bool {
        listed_after(list, self.word(i), &PREFIXES)
    }

    fn first_person(&self, i: usize) -> bool {
        self.words.get(i).is_some_and(|w| first_person(w.raw, self.word(i)))
    }

    /// Whether the Prophet is named at `i`.
    fn prophet(&self, i: usize) -> bool {
        match self.word(i) {
            "النبي" | "للنبي" | "بالنبي" => true,
            "رسول" | "لرسول" | "برسول" | "نبي" | "لنبي" => self.word(i + 1) == "الله",
            _ => false,
        }
    }

    /// Whether the "I" of the verb at `i` was with the Prophet: "I asked the
    /// Prophet", "I said, O Messenger of Allah".
    fn with_the_prophet(&self, i: usize) -> bool {
        let to = i + 1 + usize::from(listed(TOWARDS, self.word(i + 1)));
        if self.prophet(to) {
            return true;
        }
        self.is(i, I_SAID)
            && (i + 1..=i + MAX_ADDRESS_WORDS)
                .take_while(|j| !self.word(*j).is_empty() && !self.is(*j, SPEAKS) && !self.first_person(*j))
                .any(|j| self.calls_the_prophet(j))
    }

    fn calls_the_prophet(&self, i: usize) -> bool {
        self.word(i) == "يا" && self.prophet(i + 1)
    }

    /// Whether the "I" of the verb at `i` hands a report on or asks about
    /// it: it names whom it met, heard, asked or told.
    fn names_a_hearer(&self, i: usize) -> bool {
        let next = self.word(i + 1);
        let to = |word: &str| word.starts_with('ل') && word.chars().nth(2).is_some() && !listed(NOBODY, word);
        if self.is(i, I_SAID) {
            return to(next);
        }
        if self.is(i, &["قرات"]) {
            return next == "على" && !self.prophet(i + 2);
        }
        if self.is(i, TOLD_ON) && (i + 1..=i + MAX_HEARER_WORDS).map(|j| self.word(j)).take_while(|w| !w.is_empty()).any(to) {
            return true;
        }
        // `وسألت سعيد بن جبير` as a sentence of its own.
        let named = || listed(NAMES, next) || self.opens(i) || self.words.get(i + 1).is_some_and(|w| w.raw.trim_end_matches(|c: char| !c.is_alphabetic() && !is_mark(c)).ends_with("ًا"));
        (self.is(i, MET) || self.is(i, TOLD_ON)) && !self.with_the_prophet(i) && named()
    }

    /// Whether the verb at `i` belongs to what someone says to the Prophet
    /// ("O Messenger of Allah, I …"), of himself ("I am one who …") or
    /// together with others ("they said: we heard and we obeyed").
    fn pleads(&self, i: usize) -> bool {
        for j in (i.saturating_sub(MAX_PLEA_WORDS)..i).rev() {
            if self.is(j, THEY_SAID) {
                return true;
            }
            if self.word(j).is_empty() || self.opens(j + 1) || self.is(j, SPEAKS) {
                return false;
            }
            if self.calls_the_prophet(j) || matches!(self.word(j), "اني" | "انني") {
                return true;
            }
        }
        false
    }

    /// The first "I" that may be another one's than the narrator's.
    /// `reported`: the telling begins with the Prophet's words; `prophet`: he
    /// was named before it.
    fn doubt(&self, reported: bool, mut prophet: bool) -> Option<usize> {
        // The "I" is the narrator shown.
        let mut own = !reported && self.first_person(0);
        // The Prophet's words (or anyone's, or a telling about him) came
        // before; anyone spoke.
        let quotes = self.words.iter().any(|w| w.raw.is_empty());
        let (mut after_words, mut spoke) = (reported && !quotes, false);
        for i in 0..self.words.len() {
            if self.word(i).is_empty() {
                (after_words, spoke) = (true, true);
                continue;
            }
            // A telling about the Prophet ends with its sentence.
            after_words |= prophet && i > 0 && self.opens(i);
            prophet |= self.prophet(i);
            // "He said" at the head of a sentence: whose words these are is
            // not told.
            let said = (i.saturating_sub(MAX_SMALL_WORDS + 1)..i).rev().find(|j| !self.is(*j, SMALL)).filter(|j| listed(SAID, self.word(*j)));
            let (he_said, anew) = (said.is_some(), said.is_some_and(|j| self.opens(j)));
            // "He said: so I went", also within a sentence.
            let so = said.is_some_and(|j| self.word(j + 1).starts_with('ف'));
            if after_words && anew && self.is(i, TOLD_ME) && !Ending::of(self.words[i].raw).we_did() {
                return Some(i);
            }
            if (after_words || prophet) && self.is(i, UNSURE) {
                // "I think he said"; "I don't know" only as a clause of its own.
                let head = if i > 0 && self.is(i - 1, NOT) { i - 1 } else { i };
                if self.word(i).ends_with('ه') || self.opens(head) || head > 0 && listed(SAID, self.word(head - 1)) {
                    return Some(i);
                }
            }
            if !after_words && matches!(self.word(i), "لي" | "لى" | "لنا") && i > 0 && self.is(i - 1, SPEAKS) {
                own = true;
            }
            if !self.first_person(i) {
                spoke |= self.is(i, SPEAKS);
                continue;
            }
            if i > 0 && (after_words || prophet) && self.names_a_hearer(i) {
                return Some(i);
            }
            // "We went out with the Prophet to Mecca. I said: did you stay?"
            // An answer to quoted words is a talk with the one who said them.
            let asks = prophet && self.is(i, I_SAID) && (self.opens(i) && i > 0 && !self.word(i - 1).is_empty() || !spoke && listed(I_SAID, self.word(i)));
            if self.with_the_prophet(i) {
                own = true;
            } else if asks && i > 0 {
                return Some(i);
            } else if !after_words {
                own |= !spoke && !self.names_a_hearer(i);
            } else if (he_said || !self.pleads(i)) && (anew || so || !own) {
                return Some(i);
            }
        }
        None
    }
}

/// Whether `telling`, all that comes after the chain, has an "I" that may be
/// an earlier narrator's. `reported`: it begins with the Prophet's words;
/// `prophet`: he was named before it.
pub(super) fn in_doubt(telling: &str, reported: bool, prophet: bool) -> bool {
    Telling::of(telling).doubt(reported, prophet).is_some()
}

#[cfg(test)]
/// Whether anyone says "I" or "we" once the Prophet's words were told.
pub(super) fn speaks_after(telling: &str, reported: bool) -> bool {
    let t = Telling::of(telling);
    let quote = t.words.iter().position(|w| w.raw.is_empty());
    quote.or(reported.then_some(0)).is_some_and(|from| (from..t.words.len()).any(|i| t.first_person(i)))
}

#[cfg(test)]
mod tests {
    use super::super::chain::{split, words};
    use super::super::collections::Collection;
    use super::*;

    #[test]
    fn the_word_lists_are_sorted_and_bare() {
        for list in [NOUNS, NOT_WE, WE, SPEAKS, SAID, THEY_SAID, I_SAID, MET, TOLD_ON, TOLD_ME, UNSURE, SMALL, NOT, NAMES, NOBODY, TOWARDS] {
            assert!(list.is_sorted(), "{list:?}");
            let mut out = String::new();
            for word in list {
                out.clear();
                bare(word, &mut out);
                assert_eq!(out, *word);
            }
        }
    }

    /// The marks tell "I did" and "we did" from "she did", "you did", "he did
    /// to us" and from nouns.
    #[test]
    fn a_verb_of_an_i_is_known_by_its_marks() {
        let is = |raw: &str| {
            let mut word = String::new();
            bare(raw, &mut word);
            first_person(raw, &word)
        };
        for raw in ["قُلْتُ", "فَقُلْتُ", "سَأَلْتُهُ", "فَحَدَّثْتُهُمَا،", "رَضِيتُ", "أَتَيْتُكَ", "مِتُّ", "خَرَجْنَا", "فَأَتَيْنَاهُ", "كُنَّا", "وَلَقِينَا", "وَقَفْتُ", "أَلَسْتُ"] {
            assert!(is(raw), "{raw}");
        }
        for raw in ["قَالَتْ", "قُلْتَ", "قُلْتِ", "أَخْبَرَنَا", "حَدَّثَنَا", "الْبَيْتُ", "بَيْتُهُ", "وَقْتُ", "وَالْمَوْتُ", "يَبِيتُ", "عَلَيْنَا", "إِلَيْنَا", "مِنَّا", "إِنَّا", "فِينَا", "عَيْنَاهُ", "تَحْتَهُ", "", "ت"] {
            assert!(!is(raw), "{raw}");
        }
    }

    // Made-up words in the dataset's layouts (no hadith text typed here).

    const CHAIN: &str = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ،";
    const SAYING: &str = "عَنْ عُمَرَ، قَالَ قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \"";

    #[test]
    fn a_text_with_an_i_in_doubt_is_whole() {
        for after in [
            "قَالَ فَأَتَيْتُ جَابِرًا فَسَأَلْتُهُ",
            "قَالَ فَحَدَّثْتُ بِذَلِكَ",
            "قَالَ وَقَدْ رَأَيْتُ الْكَلاَمَ",
            "فَقُلْتُ لَهُ مَا هَذَا",
            "وَسَمِعْتُ أَبَا فُلاَنٍ يَقُولُهُ",
            "فَخَرَجْنَا إِلَى السُّوقِ",
            "قُلْتُ لِنَافِعٍ مَا هَذَا",
            "قَالَ فُلاَنٌ فَذَكَرْتُ ذَلِكَ لِفُلاَنٍ",
            "قَالَ وَحَدَّثَنِي فُلاَنٌ",
            "لاَ أَدْرِي أَقَالَ كَلاَمًا",
            "قَالَ أَحْسِبُهُ قَالَ كَلاَمًا",
            "وَسَأَلْتُ سَعِيدَ بْنَ فُلاَنٍ فَقَالَ كَلاَمًا",
        ] {
            let text = format!("{CHAIN} {SAYING} {after} .");
            assert_eq!(words(&text), text);
        }
        // Also when the telling began with the narrator's own "I".
        for after in ["قَالَ فَأَتَيْتُ جَابِرًا", "فَقُلْتُ لِإِبْرَاهِيمَ مَا هَذَا", "وَسَمِعْتُ أَبَا فُلاَنٍ يَقُولُهُ", "فَذَكَرْتُهُ لِفُلاَنٍ"] {
            let text = format!("{CHAIN} عَنْ عُمَرَ، قَالَ كُنْتُ فِي السُّوقِ فَقَالَ النَّبِيُّ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ \" {after} .");
            assert_eq!(words(&text), text);
        }
        // Without quotation marks, and behind one that is never closed.
        for after in ["قُلْتُ لِعَطَاءٍ مَا هَذَا", "قُلْتُ وَمَا هَذَا قَالَ كَلاَمٌ", "قَالَ فَقُلْتُ لَهُ كَمْ هَذَا"] {
            for (lead, telling) in [("أَنَّ النَّبِيَّ صلى الله عليه وسلم", "نَهَى عَنِ الْكَلاَمِ"), ("قَالَ", "خَرَجْنَا مَعَ النَّبِيِّ صلى الله عليه وسلم إِلَى السُّوقِ")] {
                let plain = format!("{CHAIN} عَنْ عُمَرَ، {lead} {telling}. {after}");
                assert_eq!(words(&plain), plain);
            }
        }
        let open = format!("{CHAIN} عَنْ عُمَرَ، قَالَ قَالَ النَّبِيُّ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ قَالَ فَأَتَيْتُ جَابِرًا");
        assert_eq!(words(&open), open);
    }

    #[test]
    fn an_i_that_is_surely_the_narrator_keeps_the_text_short() {
        for shown in [
            format!("{SAYING} ."),
            format!("{SAYING} قُلْنَا يَا رَسُولَ اللَّهِ مَا هَذَا قَالَ \" كَلاَمٌ \" ."),
            format!("{SAYING} فَأَتَيْتُ النَّبِيَّ صلى الله عليه وسلم فَقُلْتُ مَا هَذَا"),
            // "He said a word, and I said another."
            "عَنْ عُمَرَ، قَالَ قَالَ النَّبِيُّ صلى الله عليه وسلم كَلِمَةً وَقُلْتُ أُخْرَى \" كَلاَمٌ طَيِّبٌ \" . وَقُلْتُ أُخْرَى كَلاَمٌ".to_string(),
            "عَنْ عُمَرَ، قَالَ كُنْتُ فِي السُّوقِ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \" فَخَرَجْتُ مِنْهَا".to_string(),
            format!("{SAYING} فَقَالُوا سَمِعْنَا ذَلِكَ"),
            // An "I" of the Prophet's own words, or of a verse.
            "عَنْ عُمَرَ، قَالَ قَالَ النَّبِيُّ صلى الله عليه وسلم \" كُنْتُ وَقُلْتُ لِفُلاَنٍ \" .".to_string(),
            format!("{SAYING} ثُمَّ قَرَأَ {{جَعَلْنَا كَلاَمًا}} الآيَةَ"),
        ] {
            assert_eq!(words(&format!("{CHAIN} {shown}")), shown);
        }
    }

    /// The rule in the texts it was made for, where their edition is on this
    /// machine.
    #[test]
    fn the_texts_with_an_earlier_narrators_i_are_whole() {
        let whole = [
            // The Prophet's words, then someone from the chain.
            (Collection::Bukhari, [854, 6481, 6558, 7352, 7508].as_slice()),
            (Collection::Muslim, [394, 1509, 2198, 3798, 3923, 5519, 5520, 5797, 6826, 7141, 7142].as_slice()),
            // The same after a telling: "I asked Amra", "he said: and I heard
            // Ibn al-Musayyib", "I told Mujahid".
            (Collection::Bukhari, [214, 377, 525, 677, 744, 869, 1081, 1709, 3155, 3492, 3642, 3949, 4275, 5245].as_slice()),
            (Collection::Muslim, [1058, 2714, 3305, 5103, 5539].as_slice()),
        ];
        let short = [(Collection::Bukhari, [247, 3456, 5976, 6683].as_slice()), (Collection::Muslim, [6959].as_slice())];
        for (texts, is_whole) in [(whole.as_slice(), true), (short.as_slice(), false)] {
            for (c, numbers) in texts {
                let Ok(json) = std::fs::read_to_string(super::super::store::file(*c, "ara")) else { continue };
                let edition = super::super::data::parse(&json).unwrap();
                for number in *numbers {
                    let h = edition.hadiths.iter().find(|h| h.hadithnumber.to_string() == number.to_string()).unwrap();
                    assert_eq!(split(h.text.trim()).0 == 0, is_whole, "{c:?} {number}");
                }
            }
        }
    }
}
