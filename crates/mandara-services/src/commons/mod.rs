//! Photos of a subject from Wikimedia Commons, for the picture puzzle.
//!
//! A photo is fetched only when a puzzle needs one: one small question for
//! a handful of random *featured pictures* of the subject, then the picture
//! itself at about the size a puzzle keeps. The rest of the handful is used
//! up before Commons is asked again, and a server that asks for quiet gets
//! it. Nothing is sent but the categories of the subject and the name every
//! Wikimedia client has to give: titles come in every language there is, so
//! the question doesn't tell which one the shell speaks.
//!
//! A reply is a stranger's text: only secure addresses on Wikimedia's own
//! hosts are followed (redirects included), sizes are capped, markup becomes
//! plain text, and a photo without a free licence and an author is passed
//! over.

use std::io::Read as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandara_i18n::{Lang, tk};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::feeds::html::plain_text;

const API: &str = "https://commons.wikimedia.org/w/api.php";
const PAGE_HOST: &str = "commons.wikimedia.org";
const IMAGE_HOSTS: [&str; 2] = ["upload.wikimedia.org", "thumb.wikimedia.org"];
/// Wikimedia asks for a descriptive User-Agent.
const USER_AGENT: &str = concat!("mandara-shell/", env!("CARGO_PKG_VERSION"), " (https://github.com/theHamdiz/mandara)");

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// For one whole request, its body included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// Photos one question brings.
const HANDFUL: usize = 8;
/// Categories one question names: Commons takes no long ones.
const CATEGORIES: usize = 4;
const MAX_REPLY_BYTES: u64 = 512 << 10;
const MAX_IMAGE_BYTES: u64 = 8 << 20;
const MAX_REDIRECTS: usize = 3;
const CHUNK: usize = 32 << 10;
/// The quiet kept when a busy server doesn't say how long, and the longest.
const QUIET: Duration = Duration::from_secs(60);
const MAX_QUIET: Duration = Duration::from_secs(24 * 3600);
/// The shortest side worth a puzzle, and the longest shape.
const MIN_SIDE: u32 = 600;
const MAX_RATIO: f32 = 2.0;
/// Characters of a title, a name and a licence, and of the markup read.
const MAX_TITLE: usize = 90;
const MAX_AUTHOR: usize = 60;
const MAX_LICENCE: usize = 40;
const MAX_MARKUP: usize = 4 << 10;

/// What a photo shows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Subject {
    /// Another one of the others every time.
    #[default]
    Surprise,
    Animals,
    Birds,
    Flowers,
    Food,
    Buildings,
    Landscapes,
    Vehicles,
    Space,
}

impl Subject {
    pub const ALL: [Subject; 9] = [Self::Surprise, Self::Animals, Self::Birds, Self::Flowers, Self::Food, Self::Buildings, Self::Landscapes, Self::Vehicles, Self::Space];

    /// Its name in settings and commands.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Surprise => "surprise",
            Self::Animals => "animals",
            Self::Birds => "birds",
            Self::Flowers => "flowers",
            Self::Food => "food",
            Self::Buildings => "buildings",
            Self::Landscapes => "landscapes",
            Self::Vehicles => "vehicles",
            Self::Space => "space",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id().eq_ignore_ascii_case(id.trim()))
    }

    /// Its name to show (an i18n key).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Surprise => tk("Surprise me"),
            Self::Animals => tk("Animals"),
            Self::Birds => tk("Birds"),
            Self::Flowers => tk("Flowers"),
            Self::Food => tk("Food"),
            Self::Buildings => tk("Buildings"),
            Self::Landscapes => tk("Landscapes"),
            Self::Vehicles => tk("Vehicles"),
            // "Space" alone is the key.
            Self::Space => tk("Outer space"),
        }
    }

    /// The categories it draws from: "Featured pictures of …", each picked
    /// by Commons' volunteers and fit for everyone.
    pub const fn categories(self) -> &'static [&'static str] {
        match self {
            Self::Surprise => &[],
            Self::Animals => &["horses", "cats", "dogs", "Canidae", "Felidae", "Cervidae", "Camelidae", "Hippopotamidae"],
            Self::Birds => &["birds in flight", "Passeriformes", "Galliformes", "Meliphagidae", "Thraupidae", "Muscicapidae", "Tyrannidae", "Fringillidae", "Anseriformes", "Gruiformes", "Piciformes"],
            Self::Flowers => &["flowers"],
            Self::Food => &["food", "fruit"],
            Self::Buildings => &["buildings", "palaces", "towers", "castles", "lighthouses", "bridges"],
            Self::Landscapes => &["landscapes", "mountains", "lakes", "waterfalls", "sunsets", "forests", "coasts"],
            Self::Vehicles => &["rail vehicles", "automobiles", "ships", "boats", "motorcycles", "aircraft"],
            Self::Space => &["galaxies", "Mars", "the Moon", "Saturn", "Jupiter", "the Sun", "comets", "planets"],
        }
    }

    /// The subject to look for: a surprise picks one by `seed`.
    fn picked(self, seed: u64) -> Self {
        match self {
            Self::Surprise => Self::ALL[1 + (seed % (Self::ALL.len() as u64 - 1)) as usize],
            other => other,
        }
    }
}

/// Whose photo it is and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credit {
    /// The subject asked for.
    pub subject: Subject,
    pub title: String,
    pub author: String,
    pub licence: String,
    /// The photo's page on Commons.
    pub page: String,
}

impl Credit {
    /// The page to open, unless it isn't one of Commons' (a save file may
    /// say anything).
    pub fn link(&self) -> Option<String> {
        page(&self.page)
    }
}

/// A photo as it came: JPEG or PNG by its first bytes, not decoded yet.
#[derive(Debug)]
pub struct Photo {
    pub bytes: Vec<u8>,
    pub credit: Credit,
}

/// Why there is no photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Mandara's offline mode is on.
    Offline,
    /// No connection, or too slow a one.
    Unreachable(String),
    /// Commons asked for a pause.
    Busy,
    /// Nothing usable came back.
    Unusable(String),
    Cancelled,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline => f.write_str("offline mode is on"),
            Self::Unreachable(e) => write!(f, "Wikimedia Commons can't be reached: {e}"),
            Self::Busy => f.write_str("Wikimedia Commons asked for a pause"),
            Self::Unusable(e) => write!(f, "no usable photo: {e}"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

/// An answer, whatever its status.
#[derive(Debug, Default)]
struct Reply {
    status: u16,
    location: Option<String>,
    retry_after: Option<String>,
    body: Vec<u8>,
}

/// One request, without following a redirect.
trait Transport {
    fn get(&mut self, url: &str, limit: u64, cancel: &AtomicBool) -> Result<Reply, Failure>;

    /// Offline mode is on: nothing may be asked.
    fn offline(&self) -> bool;

    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Https(ureq::Agent);

impl Https {
    fn new(https_only: bool) -> Self {
        Self(
            mandara_install::http::config_builder()
                .https_only(https_only)
                .http_status_as_error(false)
                .max_redirects(0)
                .max_redirects_will_error(false)
                .user_agent(USER_AGENT)
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .timeout_global(Some(REQUEST_TIMEOUT))
                .build()
                .into(),
        )
    }
}

impl Transport for Https {
    fn get(&mut self, url: &str, limit: u64, cancel: &AtomicBool) -> Result<Reply, Failure> {
        let lost = |e: &dyn std::fmt::Display| Failure::Unreachable(e.to_string());
        let mut response = self.0.get(url).call().map_err(|e| lost(&e))?;
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let mut reply = Reply { status: response.status().as_u16(), location: header("location"), retry_after: header("retry-after"), body: Vec::new() };
        if reply.status == 200 {
            // One byte more than allowed tells a body that is too large.
            let mut reader = response.body_mut().with_config().limit(limit + 1).reader();
            let mut buf = vec![0u8; CHUNK];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Failure::Cancelled);
                }
                let n = reader.read(&mut buf).map_err(|e| lost(&e))?;
                if n == 0 {
                    break;
                }
                if (reply.body.len() + n) as u64 > limit {
                    return Err(Failure::Unusable("the answer is too large".into()));
                }
                reply.body.extend_from_slice(&buf[..n]);
            }
        }
        Ok(reply)
    }

    fn offline(&self) -> bool {
        crate::offline::is_offline()
    }
}

/// `url` if it is a secure address without a login or a port of its own.
fn secure(url: &str) -> Option<Url> {
    Url::parse(url).ok().filter(|u| u.scheme() == "https" && u.port().is_none() && u.username().is_empty() && u.password().is_none())
}

fn is_api(u: &Url) -> bool {
    u.host_str() == Some(PAGE_HOST) && u.path() == "/w/api.php"
}

fn is_image(u: &Url) -> bool {
    u.host_str().is_some_and(|h| IMAGE_HOSTS.contains(&h)) && u.path().starts_with("/wikipedia/commons/")
}

/// The address of a file's page on Commons, if `url` is one.
fn page(url: &str) -> Option<String> {
    let mut u = secure(url).filter(|u| u.host_str() == Some(PAGE_HOST) && u.path().starts_with("/wiki/File:"))?;
    u.set_query(None);
    u.set_fragment(None);
    Some(u.into())
}

/// A photo on offer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    /// What it was found under.
    of: Subject,
    image: Url,
    title: String,
    author: String,
    licence: String,
    page: String,
}

#[derive(Deserialize)]
struct Answer {
    query: Option<Query>,
}

#[derive(Deserialize)]
struct Query {
    #[serde(default)]
    pages: Vec<Page>,
}

#[derive(Deserialize)]
struct Page {
    title: String,
    #[serde(default)]
    imageinfo: Vec<Info>,
}

#[derive(Deserialize)]
struct Info {
    width: u32,
    height: u32,
    #[serde(default)]
    thumburl: String,
    #[serde(default)]
    descriptionurl: String,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    extmetadata: Meta,
}

#[derive(Default, Deserialize)]
struct Meta {
    /// Its title, or its file's name if nobody gave it one.
    #[serde(rename = "ObjectName")]
    name: Option<Value>,
    #[serde(rename = "ImageDescription")]
    description: Option<Value>,
    #[serde(rename = "Artist")]
    artist: Option<Value>,
    #[serde(rename = "LicenseShortName")]
    licence: Option<Value>,
}

/// Commons gives text mostly, a number now and then, and what was written
/// in several languages as an object: `{"en": …, "fr": …, "_type": "lang"}`.
#[derive(Deserialize)]
struct Value {
    value: serde_json::Value,
}

impl Value {
    /// What it says in `lang`, if it says which languages it is in: the
    /// language itself first, then a kind of it (`pt-br`).
    fn in_language(&self, lang: Lang) -> Option<&str> {
        let texts = self.value.as_object()?;
        let kind = |key: &str| key.strip_prefix(lang.code()).is_some_and(|rest| rest.starts_with('-'));
        texts.get(lang.code()).or_else(|| texts.iter().find(|(key, _)| kind(key)).map(|(_, text)| text))?.as_str()
    }

    /// What it says without naming a language.
    fn plain(&self) -> &str {
        self.value.as_str().unwrap_or_default()
    }

    /// One line of it, in whichever language is there.
    fn line(&self, max: usize) -> String {
        let any = || self.value.as_object()?.iter().find(|(key, _)| *key != "_type")?.1.as_str();
        line(self.in_language(Lang::En).or_else(any).unwrap_or(self.plain()), max)
    }
}

/// A stranger's markup as one line of plain text, without control
/// characters or marks that change the direction of what follows.
fn line(html: &str, max: usize) -> String {
    let mut end = html.len().min(MAX_MARKUP);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let text = plain_text(&html[..end], max);
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    text.chars().filter(|c| !hidden(*c)).collect::<String>().trim().to_owned()
}

/// Whether a licence is one anybody may use a photo under, changed too.
fn is_free(licence: &str) -> bool {
    let l = licence.to_ascii_lowercase().replace('-', " ");
    let words: Vec<&str> = l.split_whitespace().collect();
    match words.as_slice() {
        ["cc0", ..] | ["public", "domain", ..] | ["fal", ..] | ["free", "art", ..] => true,
        ["cc", "by", rest @ ..] => !rest.iter().any(|w| matches!(*w, "nc" | "nd")),
        _ => false,
    }
}

fn is_unknown(author: &str) -> bool {
    let a = author.to_lowercase();
    a.is_empty() || a.starts_with("unknown") || a.starts_with("anonymous") || a == "n/a"
}

/// A stranger's markup as a title: short enough to be one, and without the
/// full stop of a single sentence.
fn short(html: &str) -> Option<String> {
    // Longer markup is cut, and what is left of it may look short.
    let text = (html.len() <= MAX_MARKUP).then(|| line(html, 2 * MAX_TITLE)).filter(|t| !t.is_empty() && t.chars().count() <= MAX_TITLE)?;
    let one = |stop: char| text.strip_suffix(stop).filter(|t| !t.contains(stop));
    Some(one('.').or_else(|| one('。')).map_or_else(|| text.clone(), |t| t.trim_end().to_owned()))
}

/// A file's name without its namespace and its extension.
fn stem(file: &str) -> &str {
    let file = file.strip_prefix("File:").unwrap_or(file);
    file.rsplit_once('.').map_or(file, |(name, _)| name)
}

/// A file's name as a title: no extension, spaces between its words, and
/// not the number it has in its series. A number that may be part of the
/// name stays where `numbered` things are shown: "NGC 4414", "Boeing 747".
fn file_title(file: &str, numbered: bool) -> String {
    /// Letters a name must keep to be one: "DSC 0123" is better whole.
    const LETTERS: usize = 4;
    /// Digits only a camera or a catalogue counts with.
    const COUNTER: usize = 5;
    let name = stem(file);
    // With spaces in it, its hyphens are its own: "Pont Saint-Bénézet".
    let spaced = name.contains(' ');
    let words = |s: &str| s.split(|c: char| c.is_whitespace() || c == '_' || c == '-' && !spaced).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let mut title = name.trim();
    loop {
        let bracket = title.strip_suffix(')');
        let inner = bracket.unwrap_or(title);
        let rest = inner.trim_end_matches(|c: char| c.is_ascii_digit());
        let digits = &inner[rest.len()..];
        let before = if bracket.is_some() { rest.strip_suffix('(') } else { Some(rest) };
        let Some(before) = before.filter(|_| !digits.is_empty()) else { break };
        // A digit that ends a word belongs to it ("CO2").
        let apart = bracket.is_some() || before.ends_with([' ', '-', '_']);
        let counter = bracket.is_some() || digits.starts_with('0') || digits.len() >= COUNTER || !before.ends_with(' ');
        if !apart || numbered && !counter {
            break;
        }
        title = before.trim_end_matches([' ', '-', '_', ',']);
    }
    let kept = if title.chars().filter(|c| c.is_alphabetic()).count() < LETTERS { name } else { title };
    line(&words(kept), MAX_TITLE)
}

/// What to call a photo: its title or a short description in `lang`, else
/// in English, else a title in whatever language, else its file's name.
fn title(of: Subject, file: &str, meta: &Meta, lang: Lang) -> String {
    let told = |lang| [&meta.name, &meta.description].into_iter().flatten().find_map(|v| short(v.in_language(lang)?));
    let own = || {
        let bare = |name: &str| name.replace('_', " ");
        meta.name.as_ref().and_then(|v| short(v.plain())).filter(|t| bare(stem(t)) != bare(stem(file)) && bare(t) != bare(stem(file)))
    };
    told(lang).or_else(|| told(Lang::En)).or_else(own).unwrap_or_else(|| file_title(file, matches!(of, Subject::Space | Subject::Vehicles)))
}

impl Candidate {
    fn of(of: Subject, p: Page, lang: Lang) -> Option<Self> {
        let info = p.imageinfo.into_iter().next()?;
        let (long, short) = (info.width.max(info.height), info.width.min(info.height));
        if !matches!(info.mime.as_str(), "image/jpeg" | "image/png") || short < MIN_SIDE || long as f32 > short as f32 * MAX_RATIO {
            return None;
        }
        let mut image = secure(&info.thumburl).filter(is_image)?;
        // It carries a note of where it was found.
        image.set_query(None);
        image.set_fragment(None);
        let author = info.extmetadata.artist.as_ref().map(|v| v.line(MAX_AUTHOR)).unwrap_or_default();
        let licence = info.extmetadata.licence.as_ref().map(|v| v.line(MAX_LICENCE)).unwrap_or_default();
        if is_unknown(&author) || !is_free(&licence) {
            return None;
        }
        let title = title(of, &p.title, &info.extmetadata, lang);
        Some(Self { of, image, title, author, licence, page: page(&info.descriptionurl)? })
    }
}

/// The usable photos of a reply, their titles in `lang` where they can be.
fn candidates(of: Subject, body: &[u8], lang: Lang) -> Result<Vec<Candidate>, Failure> {
    let answer: Answer = serde_json::from_slice(body).map_err(|e| Failure::Unusable(e.to_string()))?;
    Ok(answer.query.map(|q| q.pages).unwrap_or_default().into_iter().take(HANDFUL).filter_map(|p| Candidate::of(of, p, lang)).collect())
}

/// The question for a handful of random photos of `subject` that fit in
/// `px` × `px`; `seed` picks the categories if there are many.
fn question(subject: Subject, px: u32, seed: u64) -> Url {
    let all = subject.categories();
    let first = (seed >> 8) as usize % all.len().max(1);
    let categories: Vec<String> = all.iter().cycle().skip(first).take(all.len().min(CATEGORIES)).map(|c| format!("Featured pictures of {c}")).collect();
    let search = format!("incategory:\"{}\" filetype:bitmap", categories.join("|"));
    let (count, px) = (HANDFUL.to_string(), px.to_string());
    let mut u = Url::parse(API).expect("a constant address");
    u.query_pairs_mut().extend_pairs([
        ("action", "query"),
        ("format", "json"),
        ("formatversion", "2"),
        ("generator", "search"),
        ("gsrnamespace", "6"),
        ("gsrsort", "random"),
        ("gsrlimit", count.as_str()),
        ("gsrsearch", search.as_str()),
        ("prop", "imageinfo"),
        ("iiprop", "url|size|mime|extmetadata"),
        ("iiurlwidth", px.as_str()),
        ("iiurlheight", px.as_str()),
        ("iiextmetadatamultilang", "1"),
        ("iiextmetadatafilter", "LicenseShortName|Artist|ObjectName|ImageDescription"),
    ]);
    u
}

fn looks_like_photo(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// What is known between two photos. Locked for a moment only, never while
/// a request is under way: a photo called off while it still connects holds
/// up nobody.
struct Known {
    /// Photos found and not used yet.
    left: Vec<Candidate>,
    quiet_until: Option<Instant>,
    /// Counts how often they were let go of: what was asked for before is
    /// not kept after.
    forgotten: u64,
}

impl Known {
    const fn new() -> Self {
        Self { left: Vec::new(), quiet_until: None, forgotten: 0 }
    }

    fn forget(&mut self) {
        self.left = Vec::new();
        self.forgotten += 1;
    }

    /// The next photo of `of`, if one is left. An error while Commons is
    /// left alone.
    fn next(&mut self, of: Subject, now: Instant) -> Result<Option<Candidate>, Failure> {
        if self.quiet_until.is_some_and(|t| now < t) {
            return Err(Failure::Busy);
        }
        self.quiet_until = None;
        Ok(self.left.iter().position(|c| c.of == of).map(|at| self.left.remove(at)))
    }
}

/// One request at a time, and one that waits for it: a key held down asks
/// for a photo many times a second, and a request that is still connecting
/// can't be ended.
struct Line {
    state: Mutex<Waiting>,
    moved: Condvar,
}

struct Waiting {
    running: bool,
    /// The newest one to come: only that one still waits.
    newest: u64,
}

/// The request whose turn it is; dropped, the next one goes.
struct Turn<'a>(&'a Line);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.state.lock().running = false;
        self.0.moved.notify_all();
    }
}

impl Line {
    const fn new() -> Self {
        Self { state: Mutex::new(Waiting { running: false, newest: 0 }), moved: Condvar::new() }
    }

    /// Waits for the request before this one to end. Called off, or
    /// overtaken by a newer one, it doesn't get a turn.
    fn turn(&self, cancel: &AtomicBool) -> Result<Turn<'_>, Failure> {
        let mut state = self.state.lock();
        // Called off before it came: it takes nobody's place.
        if cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled);
        }
        state.newest += 1;
        let me = state.newest;
        // The one that waited so far makes way.
        self.moved.notify_all();
        while state.running && state.newest == me && !cancel.load(Ordering::Relaxed) {
            self.moved.wait(&mut state);
        }
        if state.newest != me || cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled);
        }
        state.running = true;
        Ok(Turn(self))
    }

    /// Sets `cancel`, and sends home whoever waits with it.
    fn call_off(&self, cancel: &AtomicBool) {
        // Under the lock: one about to wait sees it.
        let _state = self.state.lock();
        cancel.store(true, Ordering::Relaxed);
        self.moved.notify_all();
    }
}

struct Commons<'a, T> {
    net: T,
    known: &'a Mutex<Known>,
    line: &'a Line,
}

impl<T: Transport> Commons<'_, T> {
    /// Gets `url`, following redirects to places `trusted` too. Offline mode
    /// may be switched on at any moment: each request looks.
    fn get(&mut self, mut url: Url, limit: u64, trusted: fn(&Url) -> bool, cancel: &AtomicBool) -> Result<Vec<u8>, Failure> {
        for _ in 0..=MAX_REDIRECTS {
            if cancel.load(Ordering::Relaxed) {
                return Err(Failure::Cancelled);
            }
            if self.net.offline() {
                return Err(Failure::Offline);
            }
            let reply = self.net.get(url.as_str(), limit, cancel)?;
            match reply.status {
                200 => return Ok(reply.body),
                301 | 302 | 303 | 307 | 308 => {
                    let next = reply.location.and_then(|l| url.join(&l).ok()).and_then(|u| secure(u.as_str())).filter(trusted);
                    url = next.ok_or_else(|| Failure::Unusable("sent somewhere else".into()))?;
                }
                429 | 503 => {
                    let wait = reply.retry_after.and_then(|s| s.trim().parse().ok()).map_or(QUIET, Duration::from_secs);
                    // From when it was asked for, not from before the wait.
                    self.known.lock().quiet_until = Some(self.net.now() + wait.min(MAX_QUIET));
                    return Err(Failure::Busy);
                }
                status => return Err(Failure::Unusable(format!("status {status}"))),
            }
        }
        Err(Failure::Unusable("sent round in circles".into()))
    }

    /// A photo of `subject`, about `px` long: at most one question and one
    /// picture.
    fn photo(&mut self, subject: Subject, px: u32, seed: u64, cancel: &AtomicBool) -> Result<Photo, Failure> {
        let _turn = self.line.turn(cancel)?;
        let of = subject.picked(seed);
        let (found, forgotten) = {
            let mut known = self.known.lock();
            (known.next(of, self.net.now())?, known.forgotten)
        };
        let c = match found {
            Some(c) => c,
            None => {
                let reply = self.get(question(of, px, seed), MAX_REPLY_BYTES, is_api, cancel)?;
                let mut found = candidates(of, &reply, mandara_i18n::language())?.into_iter();
                let first = found.next().ok_or_else(|| Failure::Unusable("none with a free licence and an author".into()))?;
                let mut known = self.known.lock();
                if known.forgotten == forgotten {
                    known.left.extend(found);
                }
                first
            }
        };
        let bytes = self.get(c.image, MAX_IMAGE_BYTES, is_image, cancel)?;
        if !looks_like_photo(&bytes) {
            return Err(Failure::Unusable("not a JPEG or PNG picture".into()));
        }
        Ok(Photo { bytes, credit: Credit { subject, title: c.title, author: c.author, licence: c.licence, page: c.page } })
    }
}

static KNOWN: Mutex<Known> = Mutex::new(Known::new());
static LINE: Line = Line::new();
/// Connections kept between two requests.
static HTTPS: Mutex<Option<ureq::Agent>> = Mutex::new(None);

/// Fetches a photo of `subject` that fits in about `px` × `px` (blocking,
/// refused in offline mode). `seed` decides a surprise; [`call_off`] ends it
/// at the next chunk, or at once while it waits for the one before it.
pub fn photo(subject: Subject, px: u32, seed: u64, cancel: &AtomicBool) -> Result<Photo, Failure> {
    crate::offline::check().map_err(|_| Failure::Offline)?;
    let agent = HTTPS.lock().get_or_insert_with(|| Https::new(true).0).clone();
    Commons { net: Https(agent), known: &KNOWN, line: &LINE }.photo(subject, px, seed, cancel)
}

/// Calls off the photo asked for with `cancel`.
pub fn call_off(cancel: &AtomicBool) {
    LINE.call_off(cancel);
}

/// Lets go of the photos found and the connection: nobody plays any more. A
/// pause Commons asked for still holds.
pub fn forget() {
    KNOWN.lock().forget();
    *HTTPS.lock() = None;
}

#[cfg(test)]
mod tests;
