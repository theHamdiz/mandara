//! Where a hadith's chain of narrators (isnad) ends and the hadith itself
//! begins, so the reader can set the hadith first and the chain quietly.
//! Nothing is changed or removed: the text is only split into two verbatim
//! slices, and only what is certainly the chain is set apart.
//!
//! The chain is read word by word from the start: links (`حدثنا`, `عن`…), a
//! name where a name can stand (right after a link, `بن`, `أبي`, a relative…),
//! "he said", a mention of the Prophet ﷺ, blessings and asides between
//! dashes. The first word that has no such place begins the hadith, from the
//! start of its clause. When the chain leads straight to a quoted saying, the
//! hadith begins at the quotation mark. It always runs to the end of the
//! text: what the people of the story did and said before, between and after
//! the quoted words is part of it.
//!
//! What is guaranteed is the grammar, not an understanding of the text: the
//! scan gives up at the first word it can't place, so it ends too early
//! rather than too late. Narrators may stay in view; a word of the story
//! would have to stand where only a name can to be set apart with them.

/// The quotation mark the dataset puts around spoken words.
const QUOTE: char = '"';
/// The dash around a parenthetical in a chain (`- يعني ابن فلان -`).
const DASH: char = '-';
/// A parenthetical in a chain has at most this many words.
const MAX_ASIDE_WORDS: usize = 8;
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
const OPENERS: &[&str] = &[
    "اخبراني", "اخبراه", "اخبرتنا", "اخبرتني", "اخبرته", "اخبرنا", "اخبرناه", "اخبرني", "اخبرنيه", "اخبره", "اخبرها", "اخبرهم", "اخبروه", "انبانا",
    "انباني", "انباه", "جميعا", "ح", "حدث", "حدثاني", "حدثاه", "حدثتنا", "حدثتني", "حدثته", "حدثنا", "حدثناه", "حدثني", "حدثنيه", "حدثه", "حدثها",
    "حدثهم", "حدثهما", "حدثوه", "سمع", "سمعا", "سمعت", "سمعنا", "سمعه", "سمعهما", "عمن", "عن", "كلاهما", "كلهم", "وكلاهما",
];
/// The openers that carry a report from its teller, after which "he said"
/// and a narrator's name belong to the chain (`قال إسحاق أخبرنا`).
#[rustfmt::skip]
const TOLD: &[&str] = &[
    "اخبرنا", "اخبرناه", "اخبرني", "اخبرنيه", "انبانا", "انباني", "حدثنا", "حدثناه", "حدثني", "حدثنيه",
];
/// "He said" and its kin (a leading "and" is allowed; "then he said" is the
/// story's).
#[rustfmt::skip]
const SAID: &[&str] = &[
    "ان", "انه", "انها", "انهم", "انهما", "تقول", "قال", "قالا", "قالت", "قالوا", "يحدث", "يحدثون", "يخبر", "يذكر", "يذكرون", "يقول", "يقولون",
];
/// Words a name goes on after: whatever follows them is part of it.
#[rustfmt::skip]
const JOINTS: &[&str] = &[
    "ابا", "ابن", "ابنا", "ابنة", "ابني", "ابو", "ابي", "ام", "بن", "بنت", "بني", "عبد", "عبيد", "عم",
];
/// Words that go on about the narrator just named: a clause that starts with one is not a beginning by itself.
#[rustfmt::skip]
const FOLLOWS: &[&str] = &[
    "ابن", "ابنة", "اخت", "اخو", "اخي", "بن", "بنت", "تحدث", "تسال", "تقول", "زوج", "صاحب", "فيما", "كاتب", "كاتبه", "مولاة",
    "مولاه", "مولى", "وسالته", "وساله", "وكان", "وكانت", "وهو", "وهي", "يحدث", "يخبر", "يذكر", "يسال", "يقول",
];
/// Relatives and companions that stand for a name or come before one
/// (`عن أبيه`, `عن عمه واسع`).
#[rustfmt::skip]
const KIN: &[&str] = &[
    "ابيه", "ابيها", "ابيهما", "اخت", "اخته", "اخي", "اخيه", "امه", "امها", "جدته", "جده", "جدي", "خالته", "خاله", "زوج", "عمته", "عمه", "عمي",
    "مولاة", "مولاه", "مولى", "والدي",
];
/// Words a narrator's name never contains: with one of them the hadith
/// itself has begun (a leading "and" / "then" is allowed).
#[rustfmt::skip]
const NARRATIVE: &[&str] = &[
    "اتانا", "اتاه", "اتى", "اتي", "اتيت", "اثنى", "احد", "احدكم", "احدهما", "احدى", "اخذ", "اذ", "اذا", "اذناى", "اذناي", "ارادا", "اراه", "اربع",
    "ارسل", "ارسلني", "استيقظ", "اسري", "اشترى", "اصاب", "اصابتنا", "اصابنا", "اصابني", "اصحاب", "اصحابنا", "اطلب", "اعتمر", "اعطى", "اعلمهم", "افرغ",
    "الا", "الاسناد", "التي", "الحج", "الحديث", "الدابة", "الذي", "الرجل", "الزكاة", "السنة", "الصلاة", "الغد", "القوم", "الليل", "المتلاعنين",
    "المدينة", "المسجد", "الملاعنة", "الناس", "النساء", "الى", "اليه", "اليهم", "امر", "امراة", "امراته", "امرنا", "امرني", "انا", "انت", "انشدك",
    "انك", "اني", "اهدى", "اهل", "ايضا", "باسناد", "باسناده", "باسنادهم", "باع", "بالمدينة", "بايع", "بايعت", "بحديث", "بعث", "بعثني", "بعد", "بعض",
    "بعضه", "بعضهم", "بلغ", "بلغنا", "بلغني", "بمثل", "بمثله", "بمعنى", "بنحو", "بنحوه", "به", "بهؤلاء", "بهذا", "بين", "بينه", "ترفعه", "تزوج",
    "تزوجها", "تموت", "توضا", "توفى", "توفي", "تيمم", "ثلاث", "ثلاثا", "ثلاثة", "ثم", "جاء", "جاءت", "جاءه", "جاءها", "جالس", "جلس", "جلست", "حتى",
    "حج", "حديث", "حديثه", "خبر", "خرج", "خرجت", "خرجنا", "خشينا", "خصومة", "خطبة", "دان", "دخل", "دخلت", "ذاك", "ذكر", "ذكرت", "ذلك", "رؤيا", "رات",
    "راه", "راى", "رايت", "رجال", "رجل", "رجلا", "رسالة", "ركع", "رمضان", "رهط", "زاد", "زادا", "زادوا", "زعم", "سئل", "سئلت", "سائل", "ساق", "سال",
    "سالت", "ساله", "سترت", "سجد", "سرق", "سقط", "سمى", "سنة", "شهد", "شهدت", "صاحب", "صام", "صلاة", "صليت", "صنعت", "صوم", "صيام", "ضرب", "طلق",
    "عام", "عدة", "على", "علينا", "عند", "غدا", "غزا", "غزوت", "غزونا", "غير", "في", "فيما", "فيه", "فيها", "فيهم", "فيهما", "قائل", "قام", "قبل",
    "قبله", "قتل", "قد", "قدم", "قدمت", "قدمنا", "قلت", "قمت", "قول", "قوله", "قوم", "قيل", "كان", "كانت", "كانوا", "كتاب", "كتب", "كتبت", "كل",
    "كنا", "كنت", "كيف", "لا", "لحديث", "لعن", "لقي", "لقيت", "لقيته", "لك", "لم", "لما", "له", "لها", "لهم", "لهما", "لو", "ليس", "ليلة", "ما",
    "مات", "ماذا", "مثل", "مثله", "مشيت", "معناه", "مكة", "من", "منذ", "منه", "منها", "منهما", "ناس", "نام", "نبينا", "نحن", "نحو", "نحوه", "نزل",
    "نزلت", "نساء", "نصوم", "نهى", "هاجر", "هذا", "هذه", "هزم", "هل", "هو", "هي", "وضوء", "وضوءا", "يؤكل", "يا", "ياكل", "يامر", "يبدو", "يتم", "يحج",
    "يخطب", "يذكر", "يذكرا", "يذكرون", "يزعم", "يسال", "يسالون", "يستشهد", "يصام", "يصلح", "يصلي", "يصوم", "يغضب", "يقرا", "يكون", "يناجز", "ينهى",
    "يوم", "يومئذ", "يوما",
];

/// `word` as the lists have it, added to `out`.
fn bare(word: &str, out: &mut String) {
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

/// The words in front of the first quotation mark, read as far as the scan
/// has come.
struct Lead<'a> {
    text: &'a str,
    rest: std::str::SplitWhitespace<'a>,
    raw: Vec<&'a str>,
    /// Every word of `raw` as the lists have it, and where each one ends.
    bare: String,
    ends: Vec<usize>,
}

/// How far the scan looks past the word it is at.
const AHEAD: usize = MAX_ASIDE_WORDS + 4;

/// What the chain's words so far allow next.
#[derive(Copy, Clone, PartialEq, Eq)]
enum After {
    /// Nothing read yet.
    Start,
    /// A link: a name comes next.
    Link,
    /// `بن`, `أبي`…: the name goes on.
    Joint,
    /// A relative: a name may come next.
    Kin,
    /// A name.
    Name,
    /// "He said" or a mention of the Prophet.
    Said,
}

impl<'a> Lead<'a> {
    fn new(text: &'a str) -> Self {
        Lead { text, rest: text.split_whitespace(), raw: Vec::new(), bare: String::new(), ends: Vec::new() }
    }

    /// Reads up to [`AHEAD`] words past word `i`; whether there is a word `i`.
    fn reach(&mut self, i: usize) -> bool {
        while self.raw.len() <= i + AHEAD {
            let Some(word) = self.rest.next() else { break };
            self.raw.push(word);
            bare(word, &mut self.bare);
            self.ends.push(self.bare.len());
        }
        i < self.raw.len()
    }

    /// Word `i` as the lists have it (empty past the end).
    fn word(&self, i: usize) -> &str {
        let start = if i == 0 { 0 } else { self.ends.get(i - 1).copied().unwrap_or(self.bare.len()) };
        &self.bare[start..self.ends.get(i).copied().unwrap_or(self.bare.len())]
    }

    fn at(&self, i: usize) -> usize {
        self.raw.get(i).map_or(self.text.len(), |w| w.as_ptr() as usize - self.text.as_ptr() as usize)
    }

    fn separated(&self, i: usize) -> bool {
        self.raw[i].contains(SEPARATORS)
    }

    /// How many words the blessing at `i` has (0: there is none). `صلى`
    /// alone is "he prayed".
    fn blessing(&self, i: usize) -> usize {
        let is = |n: usize, want: &[&str]| want.contains(&self.word(i + n));
        if is(0, &["ﷺ"]) {
            1
        } else if is(0, &["صلى"]) && is(1, &["الله"]) && is(2, &["عليه"]) {
            if is(3, &["وسلم"]) { 4 } else if is(3, &["و"]) && is(4, &["سلم"]) { 5 } else { 3 }
        } else if is(0, &["رضى", "رضي"]) && is(1, &["الله"]) {
            let most = 2 + usize::from(is(2, &["تعالى"]));
            most + usize::from(is(most, &["عنه", "عنها", "عنهم", "عنهما", "عنهن"]))
        } else if is(0, &["رحمه"]) && is(1, &["الله"]) || is(0, &["عليه"]) && is(1, &["السلام"]) {
            2
        } else {
            0
        }
    }

    /// How many words the mention of the Prophet at `i` has (0: none).
    fn mention(&self, i: usize) -> usize {
        match self.word(i) {
            "النبي" => 1,
            "رسول" | "نبي" if self.word(i + 1) == "الله" => 2,
            _ => 0,
        }
    }

    /// The word after the aside that opens at `i`, with a dash on both
    /// sides.
    fn aside(&self, i: usize) -> Option<usize> {
        let raw = self.raw[i];
        if raw.trim_end_matches(|c: char| !c.is_alphanumeric()).contains(DASH) && raw.matches(DASH).count() > 1 {
            return Some(i + 1);
        }
        let end = (i + 1..self.raw.len().min(i + MAX_ASIDE_WORDS + 2)).find(|j| self.raw[*j].contains(DASH))?;
        // What he was speaking of is the story's.
        (i..=end).all(|j| self.word(j) != "يذكر").then_some(end + 1)
    }

    /// Whether a name can begin with word `i` right after a link.
    fn name(&self, i: usize) -> bool {
        let word = self.word(i);
        !word.is_empty() && !listed_after(NARRATIVE, word, &PREFIXES) && !listed(SAID, word)
    }

    /// Whether word `i` goes on with another narrator ("and Zuhayr ibn …").
    fn and_name(&self, i: usize) -> bool {
        let word = self.word(i);
        let Some(name) = word.strip_prefix(PREFIXES[0]) else { return false };
        let next = self.word(i + 1);
        let more = matches!(next, "بن" | "ابن" | "قالا" | "قالوا" | "جميعا" | "كلاهما" | "كلهم") || listed(TOLD, next);
        listed(JOINTS, name) || more && !name.is_empty() && !listed_after(NARRATIVE, word, &PREFIXES)
    }

    /// Whether the narrator named from word `i` on ("Ishaq", "Ibn Rafi'")
    /// tells the next link: `قال إسحاق أخبرنا`.
    fn teller(&self, i: usize) -> bool {
        const MOST: usize = 6;
        if !self.name(i) {
            return false;
        }
        let mut joint = listed(JOINTS, self.word(i));
        for j in i + 1..i + MOST {
            let word = self.word(j);
            if listed(TOLD, word) {
                return !joint;
            }
            let goes_on = joint || listed(JOINTS, word) || self.nisba(word);
            if !goes_on {
                return false;
            }
            joint = listed(JOINTS, word);
        }
        false
    }

    /// A name's `الـ` part (`الأنصاري`).
    fn nisba(&self, word: &str) -> bool {
        word.starts_with("ال") && !listed(NARRATIVE, word)
    }

    /// Whether word `i` is the chain's next step: a link or "he said".
    fn goes_on(&self, i: usize) -> bool {
        let word = self.word(i);
        listed_after(OPENERS, word, &PREFIXES[..1]) || listed_after(SAID, word, &PREFIXES[..1])
    }

    /// Whether the hadith can begin with word `i`: never at a blessing (its
    /// name would be left behind) or at an aside.
    fn begins(&self, i: usize) -> bool {
        !self.word(i).is_empty() && self.blessing(i) == 0 && !self.raw[i].contains(DASH)
    }

    /// Where the hadith begins: 0 without a chain. `quoted`: a quotation
    /// mark follows the last word.
    fn end(&mut self, quoted: bool) -> usize {
        let mut after = After::Start;
        // The start of the clause being read, once there was a link.
        let mut clause = 0;
        // Where the last link was.
        let mut link = 0;
        // A clause ended just before word `i`.
        let mut ended = false;
        let mut i = 0;
        while self.reach(i) {
            if ended && self.begins(i) {
                // `عن أخت، لعمرة`: what follows a relative may be the name.
                let apart = !listed(FOLLOWS, self.word(i)) && (after != After::Kin || self.goes_on(i));
                clause = if apart { self.at(i) } else { link };
                ended = false;
            }
            if self.raw[i].contains(DASH) {
                if after == After::Start {
                    return 0;
                }
                let Some(next) = self.aside(i) else { return clause };
                ended |= self.separated(next - 1);
                i = next;
                continue;
            }
            let word = self.word(i);
            if word.is_empty() {
                i += 1;
                continue;
            }
            let (blessing, mention) = (self.blessing(i), self.mention(i));
            // `أبي` may be "my father", with his story right after it.
            let parent = i > 0 && !matches!(self.word(i - 1), "بن" | "ابن" | "بنت" | "ابنة");
            let mut words = 1;
            after = if blessing > 0 && matches!(after, After::Kin | After::Name | After::Said) {
                words = blessing;
                after
            } else if listed_after(OPENERS, word, &PREFIXES[..1]) {
                link = self.at(i);
                After::Link
            } else if after == After::Start {
                return 0;
            } else if after == After::Joint && !(parent && listed_after(SAID, word, &PREFIXES[..1])) {
                if parent && listed_after(NARRATIVE, word, &PREFIXES) {
                    return clause;
                }
                if listed_after(JOINTS, word, &PREFIXES[..1]) { After::Joint } else { After::Name }
            } else if listed_after(SAID, word, &PREFIXES[..1]) {
                After::Said
            } else if mention > 0 && matches!(after, After::Link | After::Kin | After::Said) {
                words = mention;
                After::Said
            } else if after == After::Said {
                if matches!(word, "لنا" | "لي") && self.mention(i + 1) == 0 {
                    After::Said
                } else if self.teller(i) {
                    if listed(JOINTS, word) { After::Joint } else { After::Name }
                } else {
                    return clause;
                }
            } else if listed(JOINTS, word) || self.and_name(i) || after == After::Name && self.teller(i) {
                if listed_after(JOINTS, word, &PREFIXES[..1]) { After::Joint } else { After::Name }
            } else if listed_after(KIN, word, &PREFIXES[..1]) {
                After::Kin
            } else if matches!(after, After::Link | After::Kin) && self.name(i) || after == After::Name && !ended && self.nisba(word) {
                After::Name
            } else {
                return clause;
            };
            // A comma inside a name (`ابن، بشار`) ends nothing.
            ended = (i..i + words).any(|j| self.separated(j)) && after != After::Joint;
            i += words;
        }
        if quoted && !matches!(after, After::Link | After::Joint) { self.text.len() } else { clause }
    }
}

/// Byte range of the hadith without its chain in `arabic`: the whole text
/// when no chain can be told apart. Only punctuation around it (a closing
/// quotation mark, spaces, a full stop) may be left out.
pub fn split(arabic: &str) -> (usize, usize) {
    let text = arabic.trim();
    let from = arabic.len() - arabic.trim_start().len();
    let whole = (from, from + text.len());
    let start = hadith_start(text);
    if start == 0 || text[start..].chars().filter(|c| c.is_alphabetic() && !is_mark(*c)).count() < MIN_REST_LETTERS {
        return whole;
    }
    let rest = saying(&text[start..]).unwrap_or_else(|| text[start..].trim_start_matches(&TRIM[..]));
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
    Lead::new(&text[..quote.unwrap_or(text.len())]).end(quote.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_lists_are_sorted_and_bare() {
        for list in [OPENERS, TOLD, SAID, JOINTS, KIN, FOLLOWS, NARRATIVE] {
            assert!(list.is_sorted(), "{list:?}");
            let mut out = String::new();
            for word in list {
                out.clear();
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

    // The six kinds of cut a review found, in made-up words.
    #[test]
    fn a_story_right_after_a_name_is_never_set_apart() {
        let deed = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، خَطَبَنَا عُمَرُ فَقَالَ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(deed), "خَطَبَنَا عُمَرُ فَقَالَ \" كَلاَمٌ طَيِّبٌ \"");
        // "He prayed" is no blessing.
        let prayed = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، صَلَّى بِنَا فُلاَنٌ فَقَالَ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(prayed), "صَلَّى بِنَا فُلاَنٌ فَقَالَ \" كَلاَمٌ طَيِّبٌ \"");
        // What the report is about, not whom it is from.
        let topic = "حَدَّثَنَا فُلاَنٌ، عَنْ رُؤْيَا، رَسُولِ اللَّهِ صلى الله عليه وسلم فِي الْمَدِينَةِ";
        assert_eq!(words(topic), "عَنْ رُؤْيَا، رَسُولِ اللَّهِ صلى الله عليه وسلم فِي الْمَدِينَةِ");
        // "My father", and what he did.
        let father = "حَدَّثَنَا فُلاَنٌ، قَالَ سَمِعْتُ أَبِي يَسْأَلُ فُلاَنًا، عَنِ الْكَلاَمِ الطَّيِّبِ";
        assert_eq!(words(father), "قَالَ سَمِعْتُ أَبِي يَسْأَلُ فُلاَنًا، عَنِ الْكَلاَمِ الطَّيِّبِ");
    }

    #[test]
    fn a_misplaced_comma_never_cuts_a_name_or_its_blessing() {
        for text in [
            "حَدَّثَنَا فُلاَنٌ، عَنِ ابْنِ، فُلاَنٍ خَرَجْنَا إِلَى السُّوقِ",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، بْنِ فُلاَنٍ خَرَجْنَا إِلَى السُّوقِ",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، مَوْلَى فُلاَنٍ خَرَجْنَا إِلَى السُّوقِ",
            "حَدَّثَنَا فُلاَنٌ، عَنْ أُخْتٍ، لِفُلاَنٍ خَرَجْنَا إِلَى السُّوقِ",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، رضى الله عنه خَرَجْنَا إِلَى السُّوقِ",
            "حَدَّثَنَا فُلاَنٌ، عَنِ النَّبِيِّ، صلى الله عليه وسلم أَحْسَنَ الْكَلاَمَ",
        ] {
            assert!(words(text).starts_with("عَنْ") || words(text).starts_with("عَنِ"), "{}", words(text));
        }
        let stop = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، ‏.‏ أَنَّ رَجُلاً خَرَجَ إِلَى السُّوقِ";
        assert_eq!(words(stop), "أَنَّ رَجُلاً خَرَجَ إِلَى السُّوقِ");
    }

    /// Every word set apart from a bundled hadith is a link of the chain or
    /// stands in `chain_names.txt`: names and editors' asides that were read
    /// one by one. A new entry there means a text to read, not a list to
    /// regenerate.
    #[test]
    fn no_bundled_hadith_loses_a_part_of_its_story() {
        let read: std::collections::HashSet<&str> = include_str!("chain_names.txt").lines().collect();
        let link = |w: &str| {
            [OPENERS, SAID, JOINTS, KIN].iter().any(|l| listed_after(l, w, &PREFIXES[..1]))
                || matches!(w, "النبي" | "رسول" | "نبي" | "الله" | "صلى" | "عليه" | "وسلم" | "رضى" | "رضي" | "عنه" | "عنها" | "عنهما" | "عنهم" | "تعالى" | "لنا" | "لي")
        };
        let plain = |raw: &str| {
            let mut out = String::new();
            bare(raw, &mut out);
            out
        };
        let mut unread = std::collections::BTreeSet::new();
        for h in crate::jannah::data::all_hadith() {
            let (start, end) = split(&h.arabic);
            let (chain, after) = (&h.arabic[..start], &h.arabic[end..]);
            assert!(after.chars().all(|c| TRIM.contains(&c) || c == QUOTE), "{}: {after}", h.id);
            if chain.trim().is_empty() {
                continue;
            }
            for (i, part) in chain.split(DASH).enumerate() {
                let words: Vec<String> = part.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
                if i % 2 == 1 {
                    let aside = format!("- {}", words.join(" "));
                    if !read.contains(aside.as_str()) {
                        unread.insert(aside);
                    }
                } else {
                    unread.extend(words.into_iter().filter(|w| !link(w) && !read.contains(w.as_str())));
                }
            }
            // It never opens inside a name, at a blessing or at a full stop.
            let first = plain(h.arabic[start..].split_whitespace().next().unwrap_or_default());
            assert!(!matches!(first.as_str(), "بن" | "رضى" | "رضي" | "ﷺ") && !h.arabic[start..].starts_with(TRIM), "{}: {first}", h.id);
            let last = chain.split_whitespace().map(plain).rfind(|w| !w.is_empty()).unwrap_or_default();
            assert!(!matches!(last.as_str(), "بن" | "ابن" | "ابو" | "ابا" | "عبد"), "{}: {last}", h.id);
        }
        assert!(unread.is_empty(), "read these first: {unread:#?}");
    }
}
