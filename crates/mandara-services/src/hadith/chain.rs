//! Where a hadith's chain of narrators (isnad) ends, so the reader can set
//! the hadith first and the chain quietly. Nothing is changed or removed: the
//! text is only split into two verbatim slices, and only what is certainly
//! the chain is set apart.
//!
//! Who is speaking always stays in view. The text shown never opens at a
//! quotation mark, nor at `قال رسول الله ﷺ`, but at the link of the last
//! narrator the scan is sure of (`عن عائشة …`): the one who reports from the
//! Prophet ﷺ, whose own words may follow his ("and I said"), or whose telling
//! it is. What is set apart never holds a mention of the Prophet ﷺ
//! ([`Lead::prophet`]), whatever the reason.
//!
//! The chain is read word by word from the start: links (`حدثنا`, `عن`…), a
//! name where a name can stand (right after a link, `بن`, `أبي`, a relative…),
//! "he said", a mention of the Prophet, blessings and asides between dashes.
//! The scan stops at the first word that has no such place, so it stops too
//! early rather than too late. In doubt the whole text is shown, and so it is
//! when an "I" further on may be a narrator who was set apart
//! ([`super::speaker`]). The hadith always runs to the end of the text: what
//! the people of the story did and said before, between and after the quoted
//! words is part of it.
//!
//! That grammar was read against the collections of [`AUDITED`]; the others
//! are shown whole ([`split_of`]).

use super::collections::Collection;

/// The collections whose every hadith went through the audit (the test
/// `every_local_edition_keeps_its_speakers`). Any other is shown whole.
pub const AUDITED: [Collection; 2] = [Collection::Bukhari, Collection::Muslim];

/// The quotation mark the dataset puts around spoken words.
pub(super) const QUOTE: char = '"';
/// The dash around a parenthetical in a chain (`- يعني ابن فلان -`).
const DASH: char = '-';
/// A parenthetical in a chain has at most this many words.
const MAX_ASIDE_WORDS: usize = 8;
/// Clause separators in the dataset's Arabic.
const SEPARATORS: [char; 2] = ['،', ','];
/// A telling of fewer letters (`بمثله`: "the like of it") is not set apart
/// from its chain.
const MIN_REST_LETTERS: usize = 8;
/// Spaces, direction marks and punctuation between a chain and its hadith.
const TRIM: [char; 7] = [' ', '\u{200F}', '\u{200E}', '.', '،', '\u{2009}', ':'];
/// "And" / "then", written onto the next word.
pub(super) const PREFIXES: [char; 2] = ['و', 'ف'];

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
/// Openers that tell of hearing ("he heard Anas"): the narrator named after
/// one speaks only once "he said" follows.
#[rustfmt::skip]
const HEARD: &[&str] = &["سمع", "سمعا", "سمعت", "سمعنا", "سمعه", "سمعهما"];
/// Of those, the ones whose own subject is a "he": `سمع النبي يقول` alone
/// could be read as the Prophet hearing.
const HE_HEARD: &[&str] = &["سمع", "سمعا", "سمعه", "سمعهما"];
/// "That he", which gives such a clause its subject.
const THAT_HE: &[&str] = &["انه", "انها", "انهم", "انهما"];
/// Openers that name nobody: another road of the chain, "all of them".
const NAMELESS: &[&str] = &["جميعا", "ح", "عمن", "كلاهما", "كلهم", "وكلاهما"];
/// "They said", "both of them", "all of them": more than one narrator.
const SEVERAL: &[&str] = &["جميعا", "قالا", "قالوا", "كلاهما", "كلهم"];
/// "And from": another road beside the one before it.
const AND_FROM: &str = "وعن";
/// The verbs of a speaker's words.
const SPEAKS: &[&str] = &["قال", "يقول"];
/// "The chain", wherever it is named before the first quotation.
const CHAIN: &[&str] = &["الاسناد", "الاسنادين", "باسناد", "باسناده", "باسنادهم", "بالاسناد", "بالاسنادين"];
/// Words that point back at the chain ("with this chain", "the like of it"):
/// it is not set apart from them.
#[rustfmt::skip]
const REFERS: &[&str] = &[
    "بالحديثين", "بمثل", "بمثله", "بمعناه", "بمعنى", "بنحو", "بنحوه", "بهذا", "مثله", "نحوه",
];
/// Relatives and companions that stand for a name or come before one
/// (`عن أبيه`, `عن عمه واسع`, `حدثني سيدي`).
#[rustfmt::skip]
const KIN: &[&str] = &[
    "اباه", "اباها", "ابيه", "ابيها", "ابيهما", "اخاه", "اخاها", "اخت", "اخته", "اختي", "اخي", "اخيه", "امه", "امها", "امي", "جدته", "جده", "جدي",
    "خالته", "خالتي", "خاله", "خالي", "زوج", "سيدي", "عماى", "عماي", "عمته", "عمتي", "عمه", "عمي", "مولاة", "مولاه", "مولى", "والدي",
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
pub(super) fn bare(word: &str, out: &mut String) {
    out.extend(word.chars().filter_map(|c| match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => Some('ا'),
        // Nearly every character there is: no table to look it up in.
        'ء'..='غ' | 'ف'..='ي' => Some(c),
        '\u{064B}'..='\u{0652}' => None,
        c if c.is_alphabetic() && !is_mark(c) => Some(c),
        _ => None,
    }));
}

pub(super) fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0610..=0x061A | 0x0640 | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED)
}

pub(super) fn listed(list: &[&str], word: &str) -> bool {
    list.binary_search(&word).is_ok()
}

/// `word` is in `list`, on its own or after one of `prefixes`.
pub(super) fn listed_after(list: &[&str], word: &str, prefixes: &[char]) -> bool {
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

/// The blessing on the Prophet as one sign.
const HONORIFIC: char = 'ﷺ';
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

    /// Whether word `i` speaks of the Prophet: by title, in any of its forms,
    /// or by his blessing. Wider than [`Self::mention`]: it guards what is
    /// set apart, so a name that only looks like it stays in view.
    fn prophet(&self, i: usize) -> bool {
        const TITLES: [&str; 5] = ["نبي", "نبينا", "نبيه", "نبيكم", "نبيهم"];
        let (word, next) = (self.word(i), self.word(i + 1));
        word.contains("رسول")
            || word.contains(HONORIFIC)
            || TITLES.iter().any(|t| word.ends_with(t))
            || word == "صلى" && next == "الله"
            || word == "عليه" && matches!(next, "السلام" | "الصلاة")
    }

    /// Where a clause that opens with the link at `i` begins; `None` when its
    /// verb would be left without its subject.
    fn opening(&self, i: usize) -> Option<usize> {
        if !listed_after(HE_HEARD, self.word(i), &PREFIXES[..1]) {
            return Some(self.at(i));
        }
        i.checked_sub(1).filter(|p| listed(THAT_HE, self.word(*p))).map(|p| self.at(p))
    }

    /// Where the text to show begins: `None` without a chain that can be set
    /// apart. `quoted`: a quotation mark follows the last word.
    fn begin(&mut self, quoted: bool) -> Option<Begin> {
        let (stop, told) = self.scan();
        // Nothing is told after the chain, or only "the like of it".
        let letters = |text: &str| text.chars().filter(|c| c.is_alphabetic() && !is_mark(*c)).take(MIN_REST_LETTERS).count();
        if !quoted && letters(&self.text[self.at(stop)..]) < MIN_REST_LETTERS || (stop..stop + 2).any(|i| listed(REFERS, self.word(i))) || self.cites_a_chain(stop) {
            return None;
        }
        let first = (0..stop).find(|i| self.prophet(*i)).map_or(usize::MAX, |i| self.at(i));
        let ends_at_quote = quoted && stop == self.raw.len();
        // The Prophet speaks, and whoever comes right before him reports it.
        let reported = told.prophet.is_some_and(|says| says || ends_at_quote);
        // "From Ayyub, and he said", "he said, he said": it isn't said who did.
        let mut said = (0..stop).rev().map(|i| self.word(i)).filter(|w| !w.is_empty());
        let (last, one) = (said.next().unwrap_or_default(), said.next().unwrap_or_default());
        let and_said = last.strip_prefix(PREFIXES[0]).is_some_and(|w| listed(SPEAKS, w));
        if ends_at_quote && !reported && (and_said || listed(SPEAKS, last) && listed(SPEAKS, one)) {
            return None;
        }
        let last = told.narrators.into_iter().rev().find(|n| n.speaks(ends_at_quote || reported) && n.from <= first);
        // "They both said" after one name: the other one came before it.
        let from = last.filter(|n| !n.several || n.joined)?.from;
        (from > 0).then(|| Begin { from, telling: self.at(stop), reported, prophet: first < usize::MAX })
    }

    /// Whether the words from `i` on, up to the first quotation mark, speak
    /// of "this chain".
    fn cites_a_chain(&mut self, mut i: usize) -> bool {
        while self.reach(i) {
            if listed(CHAIN, self.word(i)) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Reads the chain: the word it stops at (the first of the telling, or
    /// the end) and who spoke on the way.
    fn scan(&mut self) -> (usize, Told) {
        let mut told = Told::default();
        let mut after = After::Start;
        // A clause ended just before word `i`.
        let mut ended = false;
        let mut i = 0;
        while self.reach(i) {
            if self.raw[i].contains(DASH) {
                if after == After::Start {
                    return (0, told);
                }
                let Some(next) = self.aside(i) else { return (i, told) };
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
            let before = after;
            after = if blessing > 0 && matches!(after, After::Kin | After::Name | After::Said) {
                words = blessing;
                after
            } else if listed_after(OPENERS, word, &PREFIXES[..1]) {
                if listed(SEVERAL, word) {
                    told.several();
                }
                if word == AND_FROM {
                    told.joined();
                } else {
                    told.link(self.opening(i), listed_after(HEARD, word, &PREFIXES[..1]), listed_after(NAMELESS, word, &PREFIXES[..1]));
                }
                After::Link
            } else if after == After::Start {
                return (0, told);
            } else if after == After::Joint && !(parent && listed_after(SAID, word, &PREFIXES[..1])) {
                if parent && listed_after(NARRATIVE, word, &PREFIXES) {
                    return (i, told);
                }
                if listed_after(JOINTS, word, &PREFIXES[..1]) { After::Joint } else { After::Name }
            } else if listed_after(SAID, word, &PREFIXES[..1]) {
                if before == After::Name && listed(SEVERAL, word) {
                    told.several();
                }
                After::Said
            } else if mention > 0 && matches!(after, After::Link | After::Kin | After::Said) {
                words = mention;
                After::Said
            } else if after == After::Said {
                if matches!(word, "لنا" | "لي") && self.mention(i + 1) == 0 {
                    After::Said
                } else if self.teller(i) {
                    // "Told us — and Abu Bakr said: told us —": not that link's.
                    told.apart = true;
                    if listed(JOINTS, word) { After::Joint } else { After::Name }
                } else {
                    return (i, told);
                }
            } else if listed(JOINTS, word) || self.and_name(i) || after == After::Name && self.teller(i) {
                // Not `عن وائل بن حجر`: that is his name.
                if before == After::Name && self.and_name(i) {
                    told.joined();
                }
                if listed_after(JOINTS, word, &PREFIXES[..1]) { After::Joint } else { After::Name }
            } else if listed_after(KIN, word, &PREFIXES[..1]) {
                After::Kin
            } else if matches!(after, After::Link | After::Kin) && self.name(i) || after == After::Name && !ended && self.nisba(word) {
                After::Name
            } else {
                return (i, told);
            };
            if mention > 0 && after == After::Said {
                // `زوج النبي`, `مولى رسول الله`: he is no speaker there.
                let verb = |p: &usize| listed_after(OPENERS, self.word(*p), &PREFIXES[..1]) || listed_after(SAID, self.word(*p), &PREFIXES[..1]);
                let speaks = i.checked_sub(1).filter(verb).and_then(|p| self.opening(p)).is_some();
                told.prophet = speaks.then(|| listed_after(SPEAKS, self.word(i - 1), &PREFIXES[..1]));
            } else {
                told.word(after, before, word);
            }
            // A comma inside a name (`ابن، بشار`) ends nothing.
            ended = (i..i + words).any(|j| self.separated(j)) && after != After::Joint;
            i += words;
        }
        (self.raw.len(), told)
    }
}

/// Where a text is split.
struct Begin {
    /// The link of the narrator who is shown.
    from: usize,
    /// What comes after the chain.
    telling: usize,
    /// That begins with the Prophet's words.
    reported: bool,
    /// The Prophet is named before it.
    prophet: bool,
}

/// A narrator the scan came by.
struct Narrator {
    /// Where the link that names the narrator begins.
    from: usize,
    /// A name follows the link, not only "his father".
    named: bool,
    /// `سمعت فلانا`: what follows is the narrator's own only after "he said".
    heard: bool,
    said: bool,
    /// Another one is named beside this one ("Anas and Abu Hurayra").
    joined: bool,
    /// What follows is told by more than one ("they both said").
    several: bool,
}

impl Narrator {
    /// `followed`: right after the narrator comes a quotation or the
    /// Prophet's clause.
    fn speaks(&self, followed: bool) -> bool {
        self.named && (!self.heard || self.said || followed)
    }
}

/// Who spoke on the way through a chain.
#[derive(Default)]
struct Told {
    narrators: Vec<Narrator>,
    /// The last link is none of `narrators`: the name after it isn't theirs.
    apart: bool,
    /// The Prophet is the last one named, and whether "he said" stands
    /// before or after his name.
    prophet: Option<bool>,
}

impl Told {
    fn link(&mut self, from: Option<usize>, heard: bool, nameless: bool) {
        self.prophet = None;
        // A link that can't open the text gives way to the one before it.
        self.apart = nameless || from.is_none();
        if let Some(from) = from.filter(|_| !nameless) {
            self.narrators.push(Narrator { from, named: false, heard, said: false, joined: false, several: false });
        }
    }

    /// Another narrator is named beside the last one: the name to come isn't
    /// that one's.
    fn joined(&mut self) {
        (self.prophet, self.apart) = (None, true);
        if let Some(n) = self.narrators.last_mut() {
            n.joined = true;
        }
    }

    /// More than one narrator tells what follows.
    fn several(&mut self) {
        if let Some(n) = self.narrators.last_mut() {
            n.several = true;
        }
    }

    /// The scan went from `before` to `after` with `word`.
    fn word(&mut self, after: After, before: After, word: &str) {
        match after {
            After::Name => {
                self.prophet = None;
                if matches!(before, After::Link | After::Joint)
                    && !self.apart
                    && let Some(n) = self.narrators.last_mut()
                {
                    n.named = true;
                }
            }
            After::Said => {
                if listed_after(SPEAKS, word, &PREFIXES[..1]) {
                    self.prophet = self.prophet.map(|_| true);
                } else if listed_after(SAID, word, &PREFIXES[..1]) && !listed(THAT_HE, word) {
                    self.prophet = None;
                }
                if let Some(n) = self.narrators.last_mut() {
                    n.said = true;
                }
            }
            After::Kin | After::Joint => self.prophet = None,
            After::Start | After::Link => {}
        }
    }
}

/// Byte range of the text to show in `arabic`: all of it when no chain can
/// be told apart, or when an "I" in it may be another narrator's than the one
/// it would open with; else from the last narrator's link to the very end.
pub fn split(arabic: &str) -> (usize, usize) {
    let text = arabic.trim();
    let from = arabic.len() - arabic.trim_start().len();
    let start = begin(text).filter(|b| !super::speaker::in_doubt(&text[b.telling..], b.reported, b.prophet)).map_or(0, |b| b.from);
    // A direction mark before the first word stays with the chain.
    let shown = text[start..].trim_start_matches(&TRIM[..]).len();
    (from + if start == 0 { 0 } else { text.len() - shown }, from + text.len())
}

/// Where the chain of `text` could be set apart, whoever speaks after it.
fn begin(text: &str) -> Option<Begin> {
    let quote = text.find(QUOTE);
    Lead::new(&text[..quote.unwrap_or(text.len())]).begin(quote.is_some())
}

/// [`split`] for a hadith of `c`: the whole text unless `c` was audited.
pub fn split_of(c: Collection, arabic: &str) -> (usize, usize) {
    if AUDITED.contains(&c) {
        return split(arabic);
    }
    let from = arabic.len() - arabic.trim_start().len();
    (from, from + arabic.trim().len())
}

/// The hadith without its chain, verbatim.
pub fn words(arabic: &str) -> &str {
    let (start, end) = split(arabic);
    &arabic[start..end]
}

/// The chain in front of a hadith that starts at byte `start`.
pub fn before(arabic: &str, start: usize) -> &str {
    arabic[..start].trim().trim_end_matches(&TRIM[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_lists_are_sorted_and_bare() {
        for list in [OPENERS, TOLD, SAID, JOINTS, KIN, HEARD, HE_HEARD, THAT_HE, NAMELESS, SEVERAL, SPEAKS, CHAIN, REFERS, NARRATIVE] {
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

    /// A saying of the Prophet opens with the one who reports it, in each way
    /// it is written: an "I" after his words is that narrator's.
    #[test]
    fn a_saying_of_the_prophet_opens_with_its_narrator() {
        let chain = "حَدَّثَنَا فُلاَنٌ، - يَعْنِي ابْنَ فُلاَنٍ - عَنْ فُلاَنٍ،";
        for clause in [
            "أَنَّ النَّبِيَّ صلى الله عليه وسلم قَالَ",
            "عَنِ النَّبِيِّ صلى الله عليه وسلم",
            "عَنِ النَّبِيِّ صلى الله عليه وسلم أَنَّهُ قَالَ",
            "قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم",
            "سَمِعْتُ النَّبِيَّ صلى الله عليه وسلم يَقُولُ",
            "أَنَّهُ سَمِعَ رَسُولَ اللَّهِ صلى الله عليه وسلم يَقُولُ",
        ] {
            for narrator in ["عَنْ عُمَرَ، رضى الله عنه", "عَنْ عَبْدِ اللَّهِ ـ رضى الله عنه ـ قَالَ", "عَنْ أَبِي، عُمَرَ", "قَالَ سَمِعْتُ عُمَرَ،", "عَنْ سَالِمٍ، عَنْ أَبِيهِ،"] {
                let shown = format!("{narrator} {clause} \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" .");
                let text = format!("{chain} {shown}");
                // "He said" before "I heard" is the one before's.
                let shown = shown.strip_prefix("قَالَ ").unwrap_or(&shown);
                assert_eq!(words(&text), shown);
                assert_eq!(before(&text, split(&text).0), text[..text.len() - shown.len()].trim_end().trim_end_matches('،'));
            }
            // Nobody named between the first narrator and him: all of it.
            let short = format!("حَدَّثَنَا فُلاَنٌ، {clause} \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" .");
            assert_eq!(words(&short), short);
        }
        // Without quotation marks, "he said" is what tells.
        let plain = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، قَالَ قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم كَلاَمٌ طَيِّبٌ جَمِيلٌ";
        assert_eq!(words(plain), "عَنْ فُلاَنٍ، قَالَ قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم كَلاَمٌ طَيِّبٌ جَمِيلٌ");
    }

    /// The same in the texts themselves, where their edition is on this
    /// machine: the narrator's link each one opens with.
    #[test]
    fn the_last_narrator_stays_with_the_prophets_words() {
        let read = [
            (Collection::Bukhari, [(6683, "عن عبد الله"), (3205, "عن ابن عباس"), (6999, "عن عبد الله بن عمر"), (1385, "عن ابي هريرة")].as_slice()),
            (Collection::Muslim, [(5863, "عن ابي هريرة")].as_slice()),
        ];
        for (c, texts) in read {
            let Ok(json) = std::fs::read_to_string(super::super::store::file(c, "ara")) else { continue };
            let edition = super::super::data::parse(&json).unwrap();
            for (number, narrator) in texts {
                let h = edition.hadiths.iter().find(|h| h.hadithnumber.to_string() == number.to_string()).unwrap();
                let shown = words(&h.text).split_whitespace().map(plain).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
                assert!(shown.starts_with(narrator), "{c:?} {number}: {shown}");
            }
        }
    }

    /// A Companion's own words never appear without a speaker: they could be
    /// taken for the Prophet's.
    #[test]
    fn a_narrators_own_words_open_with_the_narrator() {
        let quoted = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، عَنْ عُمَرَ، قَالَ \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" .";
        assert_eq!(words(quoted), "عَنْ عُمَرَ، قَالَ \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" .");
        let told = "حَدَّثَنَا فُلاَنٌ، عَنْ عُمَرَ، قَالَ كُنَّا فِي السُّوقِ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(told), "عَنْ عُمَرَ، قَالَ كُنَّا فِي السُّوقِ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \"");
        // "He said", after a mention of the Prophet, is someone else's.
        let she = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، أَنَّ النَّبِيَّ صلى الله عليه وسلم قَالَتْ لَهُ امْرَأَةٌ \" كَلاَمٌ طَيِّبٌ \"";
        assert!(words(she).starts_with("عَنْ فُلاَنٍ، أَنَّ النَّبِيَّ"), "{}", words(she));
        // "His father", "my father": the one they belong to stays too.
        let father = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، عَنْ سَالِمٍ، عَنْ أَبِيهِ، قَالَ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(father), "عَنْ سَالِمٍ، عَنْ أَبِيهِ، قَالَ \" كَلاَمٌ طَيِّبٌ \"");
        // Whom his father heard is not his father's name.
        let heard = "حَدَّثَنَا فُلاَنٌ، عَنْ سَالِمٍ، عَنْ أَبِيهِ، سَمِعَ عُمَرَ، عَنِ النَّبِيِّ صلى الله عليه وسلم قَالَ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(heard), "عَنْ سَالِمٍ، عَنْ أَبِيهِ، سَمِعَ عُمَرَ، عَنِ النَّبِيِّ صلى الله عليه وسلم قَالَ \" كَلاَمٌ طَيِّبٌ \"");
        for unnamed in ["حَدَّثَنِي سَيِّدِي،", "أَنَّهُ سَمِعَ أَبَاهُ، يَقُولُ", "حَدَّثَنِي عَمَّاىَ،"] {
            let kept = format!("عَنْ سَالِمٍ، قَالَ {unnamed} قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ \"");
            assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، {kept}")), kept);
        }
        let mine = "حَدَّثَنَا فُلاَنٌ، حَدَّثَنِي أَبِي قَالَ قَدِمْنَا السُّوقَ وَنَحْنُ جَمَاعَةٌ فَقَالَ فُلاَنٌ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(mine), mine);
        // "And he said", with nobody named: all of it stays.
        for said in ["وَقَالَ، ‏ ", "قَالَ قَالَ ‏"] {
            let who = format!("حَدَّثَنَا فُلاَنٌ، حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، {said} \"‏ كَلاَمٌ طَيِّبٌ جَمِيلٌ \"");
            assert_eq!(words(&who), who);
        }
    }

    /// What two narrators report shows both of them, or all of it.
    #[test]
    fn none_of_several_narrators_is_left_out() {
        let saying = "قَالَ رَسُولُ اللَّهِ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ \"";
        for two in ["عَنْ جَابِرٍ، وَعُمَرَ بْنِ فُلاَنٍ، قَالاَ", "عَنْ جَابِرٍ، وَعَنْ عُمَرَ، قَالاَ", "عَنْ جَابِرٍ، وَعَنْ عُمَرَ،"] {
            let kept = format!("{two} {saying}");
            assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، {kept}")), kept);
        }
        let named = format!("عَنْ وَائِلِ بْنِ فُلاَنٍ، قَالَ {saying}");
        assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، {named}")), named);
        for roads in ["عَنْ جَابِرٍ، وَعَنْ فُلاَنٍ، عَنْ عُمَرَ، قَالاَ", "عَنْ جَابِرٍ، ح وَحَدَّثَنَا فُلاَنٌ، عَنْ عُمَرَ، كُلُّهُمْ عَنِ النَّبِيِّ صلى الله عليه وسلم قَالَ"] {
            let text = format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، {roads} {saying}");
            assert_eq!(words(&text), text);
        }
        // A link whose name comes only after another one's "told us".
        let text = format!("حَدَّثَنَا عُثْمَانُ، قَالَ عُثْمَانُ أَخْبَرَنَا وَقَالَ أَبُو بَكْرٍ، حَدَّثَنَا - سُفْيَانُ - فَقَالَ {saying}");
        assert!(!words(&text).starts_with("أَخْبَرَنَا وَقَالَ"), "{}", words(&text));
    }

    /// `عن عائشة، أن رسول الله ﷺ، كان …`: the comma after the blessing begins
    /// no sentence, so the telling keeps its subject and its teller.
    #[test]
    fn a_telling_about_the_prophet_keeps_its_subject() {
        for comma in ["", "،"] {
            let text = format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، عَنْ عَائِشَةَ، أَنَّ رَسُولَ اللَّهِ صلى الله عليه وسلم{comma} كَانَ إِذَا خَرَجَ إِلَى السُّوقِ أَبْعَدَ");
            assert_eq!(words(&text), format!("عَنْ عَائِشَةَ، أَنَّ رَسُولَ اللَّهِ صلى الله عليه وسلم{comma} كَانَ إِذَا خَرَجَ إِلَى السُّوقِ أَبْعَدَ"));
        }
    }

    /// What is set apart never mentions the Prophet, not even as the husband
    /// or the master of a narrator.
    #[test]
    fn no_mention_of_the_prophet_is_set_apart() {
        for epithet in ["زَوْجِ النَّبِيِّ صلى الله عليه وسلم", "مَوْلَى رَسُولِ اللَّهِ ﷺ", "- وَكَانَ صَاحِبًا لِرَسُولِ اللَّهِ -", "- خَالِ نَبِيِّكُمْ -"] {
            let kept = format!("عَنْ عُمَرَ، {epithet} قَالَ سَمِعْتُ رَسُولَ اللَّهِ صلى الله عليه وسلم يَقُولُ \" كَلاَمٌ طَيِّبٌ \"");
            assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، {kept}")), kept);
        }
        let again = "عَنْ أَنَسٍ، عَنِ النَّبِيِّ صلى الله عليه وسلم‏.‏ وَعَنْ فُلاَنٍ، قَالَ حَدَّثَنَا عُمَرُ، عَنْ أَنَسٍ، عَنِ النَّبِيِّ صلى الله عليه وسلم قَالَ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، {again}")), again);
        let roads = "حَدَّثَنَا فُلاَنٌ، عَنْ أَنَسٍ، عَنِ النَّبِيِّ صلى الله عليه وسلم ح وَحَدَّثَنَا فُلاَنٌ، عَنْ أَنَسٍ، قَالَ قَالَ النَّبِيُّ صلى الله عليه وسلم \" كَلاَمٌ طَيِّبٌ \"";
        assert!(words(roads).starts_with("عَنْ أَنَسٍ، عَنِ النَّبِيِّ"), "{}", words(roads));
    }

    #[test]
    fn a_heard_narrator_speaks_only_after_he_said() {
        let heard = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، قَالَ سَمِعْتُ أَنَسًا، يَقُولُ كَانَ الْكَلاَمُ طَيِّبًا";
        assert_eq!(words(heard), "سَمِعْتُ أَنَسًا، يَقُولُ كَانَ الْكَلاَمُ طَيِّبًا");
        // The one who asks is not the one who tells.
        let asked = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، قَالَ سَمِعْتُ أَنَسًا يَسْأَلُ فُلاَنًا، عَنِ الْكَلاَمِ الطَّيِّبِ";
        assert_eq!(words(asked), "عَنْ فُلاَنٍ، قَالَ سَمِعْتُ أَنَسًا يَسْأَلُ فُلاَنًا، عَنِ الْكَلاَمِ الطَّيِّبِ");
        // "Heard the Prophet say", with no "that he", could be misread.
        let bare = "حَدَّثَنَا فُلاَنٌ، عَنْ جَابِرٍ، سَمِعَ النَّبِيَّ صلى الله عليه وسلم يَقُولُ \" كَلاَمٌ طَيِّبٌ \"";
        assert_eq!(words(bare), "عَنْ جَابِرٍ، سَمِعَ النَّبِيَّ صلى الله عليه وسلم يَقُولُ \" كَلاَمٌ طَيِّبٌ \"");
    }

    #[test]
    fn everything_after_the_chain_is_kept() {
        let after = "حَدَّثَنَا فُلاَنٌ، عَنْ عُمَرَ، قَالَ \" كَلاَمٌ طَيِّبٌ جَمِيلٌ \" . وَحَدَّثَنِي فُلاَنٌ بِكَلاَمٍ وَزَادَ \" كَلاَمٌ آخَرُ \" .";
        assert_eq!(words(after), after.split_once(' ').and_then(|(_, r)| r.split_once(' ')).unwrap().1);
        // A comma inside a name, a parenthetical and "he said" stay in the chain.
        let aside = "حَدَّثَنَا فُلاَنُ بْنُ، فُلاَنٍ أَخْبَرَنَا فُلاَنٌ، - يَعْنِي ابْنَ فُلاَنٍ - عَنْ فُلاَنٍ، قَالَ حَدَّثَنَا فُلاَنٌ، أَنَّ رَجُلاً كَانَ إِذَا ذَهَبَ إِلَى السُّوقِ أَبْعَدَ";
        assert_eq!(words(aside), "حَدَّثَنَا فُلاَنٌ، أَنَّ رَجُلاً كَانَ إِذَا ذَهَبَ إِلَى السُّوقِ أَبْعَدَ");
        // A telling right after a narrator's name, a deed, a prayer that is no
        // blessing, a dash that opens no parenthetical.
        for telling in ["، كَانَ الْكَلاَمُ طَيِّبًا، وَكَانَ جَمِيلاً", "، خَطَبَنَا عُمَرُ فَقَالَ \" كَلاَمٌ \"", "، صَلَّى بِنَا فُلاَنٌ فَقَالَ \" كَلاَمٌ \"", " - ثُمَّ كَلاَمٌ طَيِّبٌ جَمِيلٌ حَسَنٌ وَكَلاَمٌ آخَرُ"] {
            assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ{telling}")), format!("عَنْ فُلاَنٍ{telling}"));
        }
        // What the report is about, not whom it is from.
        let topic = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، عَنْ رُؤْيَا، رَسُولِ اللَّهِ صلى الله عليه وسلم فِي الْمَدِينَةِ";
        assert_eq!(words(topic), "عَنْ فُلاَنٍ، عَنْ رُؤْيَا، رَسُولِ اللَّهِ صلى الله عليه وسلم فِي الْمَدِينَةِ");
    }

    #[test]
    fn a_text_in_doubt_is_whole() {
        for text in [
            " الْكَلاَمُ الطَّيِّبُ صَدَقَةٌ وَالْبِرُّ ",
            "",
            // One narrator only.
            "حَدَّثَنَا فُلاَنٌ، قَالَ : \" كَلاَمٌ طَيِّبٌ جَمِيلٌ وَحَسَنٌ",
            // Nothing but a chain, or one that is spoken of.
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ،",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، بِمِثْلِهِ",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، بِهَذَا الإِسْنَادِ وَقَالَ \" كَلاَمٌ طَيِّبٌ \"",
            "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، ذَكَرَ فُلاَنًا بِهَذَا الإِسْنَادِ وَزَادَ كَلاَمًا",
        ] {
            assert_eq!(words(text), text.trim());
        }
    }

    #[test]
    fn a_misplaced_comma_never_cuts_a_name_or_its_blessing() {
        for name in ["ابْنِ، فُلاَنٍ", "فُلاَنٍ، بْنِ فُلاَنٍ", "فُلاَنٍ، مَوْلَى فُلاَنٍ", "فُلاَنٍ، رضى الله عنه"] {
            let kept = format!("عَنْ {name} خَرَجْنَا إِلَى السُّوقِ");
            assert_eq!(words(&format!("حَدَّثَنَا فُلاَنٌ، {kept}")), kept);
        }
        let stop = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، ‏.‏ أَنَّ رَجُلاً خَرَجَ إِلَى السُّوقِ";
        assert_eq!(words(stop), "عَنْ فُلاَنٍ، ‏.‏ أَنَّ رَجُلاً خَرَجَ إِلَى السُّوقِ");
        let mark = "حَدَّثَنَا فُلاَنٌ، ‏{‏عَنْ فُلاَنٍ،‏}‏ قَالَ خَرَجْنَا إِلَى السُّوقِ";
        assert_eq!(words(mark), "{‏عَنْ فُلاَنٍ،‏}‏ قَالَ خَرَجْنَا إِلَى السُّوقِ");
    }

    fn plain(raw: &str) -> String {
        let mut out = String::new();
        bare(raw, &mut out);
        out
    }

    /// Whether `text` mentions the Prophet, read apart from the scan: a title
    /// after any prefix, or his blessing.
    fn mentions_the_prophet(text: &str) -> bool {
        const TITLES: [&str; 6] = ["نبي", "نبينا", "نبيه", "نبيها", "نبيكم", "نبيهم"];
        const BEFORE: [&str; 14] = ["", "و", "ف", "ب", "ك", "ل", "ال", "وال", "فال", "بال", "كال", "لل", "ول", "وب"];
        let words: Vec<String> = text.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
        text.contains('ﷺ')
            || words.iter().any(|w| w.contains("رسول") || BEFORE.iter().any(|b| w.strip_prefix(b).is_some_and(|rest| TITLES.contains(&rest))))
            || words.windows(2).any(|w| w[0] == "صلى" && w[1] == "الله" || w[0] == "عليه" && matches!(w[1].as_str(), "الصلاة" | "السلام"))
    }

    /// Whether `shown` opens with a narrator's link: "from", "told us",
    /// "I heard" or "that he heard", and then a name, not the Prophet's and
    /// not only "his father".
    fn opens_with_a_narrator(shown: &str) -> bool {
        let head = shown.split(QUOTE).next().unwrap_or_default();
        let words: Vec<String> = head.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
        let that_he = words.first().is_some_and(|w| listed(THAT_HE, w));
        let link = usize::from(that_he);
        let list = if that_he { HE_HEARD } else { OPENERS };
        let is_link = |w: &String| listed_after(list, w, &PREFIXES[..1]) && !listed_after(NAMELESS, w, &PREFIXES[..1]);
        let Some(kin) = words.get(link + 1).map(|w| listed(KIN, w)) else { return false };
        let name = words.get(link + 1 + usize::from(kin));
        // "From my father, he said".
        let mine = words.get(link + 1).is_some_and(|w| w == "ابي") && words.get(link + 2).is_none_or(|w| listed_after(SAID, w, &PREFIXES[..1]));
        !mine
            && words.get(link).is_some_and(is_link)
            && name.is_some_and(|n| ![OPENERS, SAID].iter().any(|l| listed_after(l, n, &PREFIXES[..1])) && !matches!(n.as_str(), "النبي" | "نبي" | "رسول"))
    }

    /// Whether `shown` says "they both said" after a single name, with no
    /// further link ("they both said: so-and-so told us") to the one who
    /// reports.
    fn leaves_one_out(shown: &str) -> bool {
        let words: Vec<String> = shown.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
        let they = words.iter().position(|w| matches!(w.as_str(), "قالا" | "كلاهما" | "كلهم"));
        let told = words.iter().position(|w| matches!(w.as_str(), "قال" | "قالت" | "ان" | "انه" | "انهم" | "كان"));
        let goes_on = |at: usize| {
            let next = at + 1 + usize::from(words.get(at + 1).is_some_and(|w| w == "جميعا"));
            words.get(next).is_some_and(|w| listed(OPENERS, w)) && !words.get(next + 1).is_some_and(|w| matches!(w.as_str(), "النبي" | "رسول"))
        };
        they.is_some_and(|at| told.is_none_or(|t| at < t) && !goes_on(at) && !words[1..at].iter().any(|w| w.starts_with('و') && w != "وائل"))
    }

    /// Whether someone in `shown` hands a report on after the Prophet's words
    /// ("he said: so I went", "I asked Nafi'"), read apart from the rule.
    fn hands_a_report_on(shown: &str) -> bool {
        const WENT: [&str; 7] = ["فاتيت", "فحدثت", "فذكرت", "فذكرته", "فسالت", "فقلت", "فلقيت"];
        const ASKED: [&str; 7] = ["ابراهيم", "جابر", "سعيد", "سفيان", "عطاء", "قتادة", "نافع"];
        let mut after = false;
        shown.split(QUOTE).enumerate().any(|(n, part)| {
            let words: Vec<String> = part.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
            let with_the_prophet = |i: usize| {
                let near = &words[i..words.len().min(i + 10)];
                near.iter().any(|w| matches!(w.as_str(), "النبي" | "رسول" | "نبي"))
            };
            let told = n > 0
                && n % 2 == 0
                && (0..words.len()).any(|i| {
                    let he_said = i == 1 && matches!(words[0].as_str(), "قال" | "قالت");
                    he_said && WENT.contains(&words[1].as_str()) && !with_the_prophet(1)
                        || i > 0 && matches!(words[i - 1].as_str(), "قلت" | "فقلت") && words[i].strip_prefix('ل').is_some_and(|w| ASKED.contains(&w))
                });
            after |= told;
            after
        })
    }

    /// What must hold for every hadith; whether a chain was set apart.
    fn audit(text: &str) -> Result<bool, &'static str> {
        let (start, end) = split(text);
        let (chain, shown) = (&text[..start], &text[start..end]);
        if !text[end..].trim().is_empty() || !text.starts_with(chain) || !text[start..].starts_with(shown) {
            return Err("something is missing");
        }
        if chain.trim().is_empty() {
            return Ok(false);
        }
        if mentions_the_prophet(chain) {
            return Err("the Prophet is set apart");
        }
        if shown.starts_with(TRIM) || !opens_with_a_narrator(shown) {
            return Err("it doesn't open with a narrator");
        }
        if leaves_one_out(shown) {
            return Err("one of the narrators is missing");
        }
        if hands_a_report_on(shown) {
            return Err("the \"I\" may be a narrator who was set apart");
        }
        Ok(true)
    }

    /// Every word set apart from a bundled hadith is a link of the chain or
    /// stands in `chain_names.txt`: names and editors' asides that were read
    /// one by one. A new entry there means a text to read, not a list to
    /// regenerate.
    #[test]
    fn no_bundled_hadith_loses_a_part_of_its_story() {
        let read: std::collections::HashSet<&str> = include_str!("chain_names.txt").lines().collect();
        let mut unread = std::collections::BTreeSet::new();
        let (mut hadith, mut apart) = (0, 0);
        for h in crate::jannah::data::all_hadith() {
            hadith += 1;
            apart += usize::from(audit(&h.arabic).unwrap_or_else(|e| panic!("{}: {e}", h.id)));
            let chain = &h.arabic[..split(&h.arabic).0];
            for (n, part) in chain.split(DASH).enumerate() {
                let mut lead = Lead::new(part);
                while lead.reach(lead.raw.len()) {}
                if n % 2 == 1 {
                    let aside: Vec<&str> = (0..lead.raw.len()).map(|i| lead.word(i)).filter(|w| !w.is_empty()).collect();
                    let aside = format!("- {}", aside.join(" "));
                    if !read.contains(aside.as_str()) {
                        unread.insert(aside);
                    }
                    continue;
                }
                let mut i = 0;
                while i < lead.raw.len() {
                    // "May Allah be pleased with him" as a whole, never its words.
                    let blessing = lead.blessing(i);
                    let word = lead.word(i);
                    let of_allah = word == "الله" && i > 0 && matches!(lead.word(i - 1).trim_start_matches('و'), "عبد" | "عبيد");
                    let link = [OPENERS, SAID, JOINTS, KIN].iter().any(|l| listed_after(l, word, &PREFIXES[..1])) || matches!(word, "لنا" | "لي");
                    if blessing == 0 && !word.is_empty() && !of_allah && !link && !read.contains(word) {
                        unread.insert(word.to_string());
                    }
                    i += blessing.max(1);
                }
            }
            let last = chain.split_whitespace().map(plain).rfind(|w| !w.is_empty()).unwrap_or_default();
            assert!(!matches!(last.as_str(), "بن" | "ابن" | "ابو" | "ابا" | "عبد"), "{}: {last}", h.id);
        }
        println!("bundled: {hadith} hadith, {apart} with the chain set apart, {} whole", hadith - apart);
        assert!(unread.is_empty(), "read these first: {unread:#?}");
    }

    /// The audit of [`AUDITED`]: every hadith of every Arabic edition on this
    /// machine, when there is one. An edition of another collection is only
    /// reported on; it stays whole until its texts were read.
    #[test]
    fn every_local_edition_keeps_its_speakers() {
        for c in Collection::ALL {
            let Ok(json) = std::fs::read_to_string(super::super::store::file(c, "ara")) else { continue };
            let edition = super::super::data::parse(&json).unwrap_or_else(|e| panic!("{c:?}: {e}"));
            let (mut hadith, mut apart, mut wrong) = (0, 0, Vec::new());
            for h in edition.hadiths.iter().filter(|h| !h.text.trim().is_empty()) {
                hadith += 1;
                match audit(&h.text) {
                    Ok(set) => apart += usize::from(set),
                    Err(e) => wrong.push(format!("{} {e}", h.hadithnumber)),
                }
                if !AUDITED.contains(&c) {
                    assert_eq!(&h.text[split_of(c, &h.text).0..], h.text.trim_start(), "{c:?} {}", h.hadithnumber);
                }
            }
            println!("{c:?}: {hadith} hadith, {apart} with the chain set apart, {} whole, {} wrong", hadith - apart, wrong.len());
            assert!(!AUDITED.contains(&c) || wrong.is_empty(), "{c:?}: {wrong:#?}");
        }
    }

    /// Whoever says "I" after the Prophet's words is the narrator shown, or
    /// the text is whole; how many there are of each.
    #[test]
    fn an_i_after_the_prophets_words_is_the_narrators() {
        fn count<'a>(name: &str, texts: impl Iterator<Item = &'a str>) {
            let (mut own, mut doubt) = (0, 0);
            for text in texts.map(str::trim) {
                let Some(b) = begin(text) else { continue };
                let whole = split(text).0 == 0;
                doubt += usize::from(whole);
                own += usize::from(!whole && super::super::speaker::speaks_after(&text[b.telling..], b.reported));
            }
            println!("{name}: {} with an \"I\" after the words: {own} surely the narrator shown, {doubt} in doubt and whole", own + doubt);
        }
        for c in AUDITED {
            let Ok(json) = std::fs::read_to_string(super::super::store::file(c, "ara")) else { continue };
            let edition = super::super::data::parse(&json).unwrap();
            count(&format!("{c:?}"), edition.hadiths.iter().map(|h| h.text.as_str()));
        }
        count("bundled", crate::jannah::data::all_hadith().iter().map(|h| h.arabic.as_ref()));
    }

    #[test]
    fn a_collection_nobody_audited_is_whole() {
        let text = "حَدَّثَنَا فُلاَنٌ، عَنْ فُلاَنٍ، عَنِ النَّبِيِّ صلى الله عليه وسلم قَالَ \" كَلاَمٌ طَيِّبٌ \"";
        for c in Collection::ALL {
            assert_eq!(split_of(c, text) == split(text), AUDITED.contains(&c), "{c:?}");
        }
        assert_ne!(split(text).0, 0);
    }
}
