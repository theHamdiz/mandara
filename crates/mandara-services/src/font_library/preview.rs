//! Pictures of a family's name in its own face.
//!
//! One thread draws what is on screen, one family after the other, at the
//! size it is shown. An installed family is read from its file. For any
//! other, Google Fonts' stylesheet service cuts the font down to the few
//! letters of the preview (a few kilobytes instead of the whole family).
//! The font is parsed for that one picture and dropped with it: it never
//! reaches the shell's own text system, which keeps every face it has seen.
//!
//! [`Previews::want`] replaces the list of families wanted, so one that
//! scrolled away before its turn is never fetched, and one being fetched is
//! abandoned.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use cosmic_text::fontdb;
use cosmic_text::{Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Wrap};
use parking_lot::{Condvar, Mutex};
use sha2::{Digest as _, Sha256};

use super::net::{Net, encode};
use super::source::STALE_AFTER;
use crate::models::hex;

/// Largest cut-down font fetched; a family whose letters need more (colour
/// emoji) has no preview.
const MAX_SUBSET: u64 = 1 << 20;
const MAX_CSS: u64 = 64 << 10;
/// The cut-down fonts kept on disk: at most this many bytes and files.
const MAX_CACHE: u64 = 24 << 20;
const MAX_CACHED: usize = 4000;
/// Their folder, below the catalogues'.
const FOLDER: &str = "previews";
/// Begins the names of files being written there.
const PART: &str = ".part-";
/// Kept for a family without a preview.
const NO_PREVIEW: &[u8] = b"none";
/// The first bytes of a font file say its kind.
const MAGIC_BYTES: usize = 4;
/// Bytes of the hash a cut-down font is named by.
const NAME_BYTES: usize = 16;
/// Where the baseline sits in a picture, from the top.
const BASELINE: f32 = 0.72;
/// Smallest scale a wide or tall face is shrunk to; past it, it is cut.
const MIN_SCALE: f32 = 0.35;
/// Largest picture, in pixels per side.
const MAX_SIDE: u32 = 4096;
const NORMAL_WEIGHT: u16 = 400;
const BGRA: usize = 4;
/// Pictures drawn ahead of whoever shows them.
const MAX_READY: usize = 16;

/// Where a preview's font comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Google Fonts, cut down to the letters drawn.
    Google,
    /// An installed font file.
    File(PathBuf),
}

/// A family to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    /// Handed back with the picture.
    pub id: u64,
    pub family: String,
    pub text: String,
    pub weight: u16,
    pub italic: bool,
    pub origin: Origin,
}

/// How the pictures look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Letter size in device pixels.
    pub size: f32,
    /// Height of the picture, and the most it may be wide.
    pub height: u32,
    pub max_width: u32,
    /// Red, green, blue.
    pub ink: [u8; 3],
}

/// A drawn preview: straight-alpha BGRA, as the renderer takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drawn {
    Ready(Picture),
    /// This family has no preview.
    Unavailable,
    /// It couldn't be fetched now.
    Failed(String),
}

#[derive(Default)]
struct Wanted {
    list: Vec<Want>,
    look: Option<Look>,
    /// The one being drawn, and how to abandon it.
    current: Option<(Want, Arc<AtomicBool>)>,
    closed: bool,
}

#[derive(Default)]
struct Desk {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

/// The preview thread. It sleeps while nothing is wanted and ends when
/// this is dropped.
pub struct Previews(Arc<Desk>);

impl Drop for Previews {
    fn drop(&mut self) {
        let mut wanted = self.0.wanted.lock();
        wanted.closed = true;
        wanted.list = Vec::new();
        if let Some((_, stop)) = &wanted.current {
            stop.store(true, Ordering::Release);
        }
        self.0.changed.notify_one();
    }
}

impl Previews {
    /// Starts the thread, keeping what it fetches below `cache`, the
    /// library's folder. Pictures arrive on the receiver, with what was
    /// wanted and the look they were drawn for.
    pub fn start(net: Net, cache: &Path) -> std::io::Result<(Self, async_channel::Receiver<(Want, Look, Drawn)>)> {
        let (tx, rx) = async_channel::bounded(MAX_READY);
        let desk = Arc::new(Desk::default());
        let (thread, cache) = (desk.clone(), cache.join(FOLDER));
        std::thread::Builder::new().name("mandara-font-previews".into()).spawn(move || {
            prune(&cache);
            thread.work(&net, &cache, &tx);
        })?;
        Ok((Self(desk), rx))
    }

    /// Replaces the list of families to draw, first one first.
    pub fn want(&self, list: Vec<Want>, look: Look) {
        let mut wanted = self.0.wanted.lock();
        if let Some((current, stop)) = &wanted.current
            && (wanted.look != Some(look) || !list.contains(current))
        {
            stop.store(true, Ordering::Release);
        }
        wanted.list = list;
        wanted.look = Some(look);
        self.0.changed.notify_one();
    }
}

impl Desk {
    fn work(&self, net: &Net, cache: &Path, out: &async_channel::Sender<(Want, Look, Drawn)>) {
        loop {
            let (want, look, stop) = {
                let mut wanted = self.wanted.lock();
                loop {
                    if wanted.closed {
                        return;
                    }
                    let current = wanted.current.take().filter(|(_, stop)| !stop.load(Ordering::Acquire)).map(|(want, _)| want);
                    // Drawn while the list was replaced by one that still has it.
                    if let Some(done) = current {
                        wanted.list.retain(|w| *w != done);
                    }
                    if !wanted.list.is_empty()
                        && let Some(look) = wanted.look
                    {
                        let want = wanted.list.remove(0);
                        let stop = Arc::new(AtomicBool::new(false));
                        wanted.current = Some((want.clone(), stop.clone()));
                        break (want, look, stop);
                    }
                    self.changed.wait(&mut wanted);
                }
            };
            let drawn = match font(net, cache, &want, &stop) {
                Ok(Some(source)) => picture(source, &want, &look).map_or(Drawn::Unavailable, Drawn::Ready),
                Ok(None) => Drawn::Unavailable,
                Err(why) => Drawn::Failed(why),
            };
            if !stop.load(Ordering::Acquire) && out.send_blocking((want, look, drawn)).is_err() {
                return;
            }
        }
    }
}

/// The stylesheet address that names the font cut down to `want`'s letters.
fn css_address(host: &str, want: &Want) -> String {
    let style = match (want.italic, want.weight) {
        (false, NORMAL_WEIGHT) => String::new(),
        (false, weight) => format!(":wght@{weight}"),
        (true, NORMAL_WEIGHT) => ":ital@1".into(),
        (true, weight) => format!(":ital,wght@1,{weight}"),
    };
    format!("{host}?family={}{style}&text={}", encode(&want.family, None), encode(&want.text, None))
}

/// The font address in a stylesheet, when it is where it should be.
fn font_address<'a>(css: &'a str, host: &str) -> Option<&'a str> {
    let url = css.split_once("url(")?.1.split(')').next()?.trim_matches(['"', '\'', ' ']);
    url.starts_with(host).then_some(url)
}

/// The font to draw `want` with; `None` when there is none.
fn font(net: &Net, cache: &Path, want: &Want, stop: &AtomicBool) -> Result<Option<fontdb::Source>, String> {
    if let Origin::File(path) = &want.origin {
        return Ok(Some(fontdb::Source::File(path.clone())));
    }
    let mut key = Sha256::new();
    for part in [want.family.as_bytes(), &want.weight.to_le_bytes(), &[u8::from(want.italic)], want.text.as_bytes()] {
        key.update((part.len() as u64).to_le_bytes());
        key.update(part);
    }
    let file = cache.join(hex(&key.finalize()[..NAME_BYTES]));
    if let Ok(meta) = std::fs::metadata(&file) {
        let old = meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age > STALE_AFTER);
        let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
        match bytes.as_slice() {
            // Asked again now and then.
            NO_PREVIEW if !old => return Ok(None),
            NO_PREVIEW => {}
            // Empty or blank: the computer went off before it was written.
            bytes if bytes.iter().take(MAGIC_BYTES).all(|b| *b == 0) => {}
            _ => return Ok(Some(fontdb::Source::Binary(Arc::new(bytes)))),
        }
    }
    let bytes = match net.bytes_if_any(&css_address(&net.hosts.css, want), MAX_CSS, stop)? {
        Some(css) => match font_address(&String::from_utf8_lossy(&css), &net.hosts.subsets) {
            Some(url) => net.bytes_if_any(url, MAX_SUBSET, stop)?,
            None => None,
        },
        None => None,
    };
    let bytes = bytes.unwrap_or_default();
    if let Err(e) = keep(cache, &file, if bytes.is_empty() { NO_PREVIEW } else { &bytes }) {
        tracing::debug!("font preview cache: {e}");
    }
    Ok((!bytes.is_empty()).then(|| fontdb::Source::Binary(Arc::new(bytes))))
}

/// Writes `bytes` to `file`, whole or not at all. Nothing waits for the
/// disk: what a power cut spoils is fetched again.
fn keep(cache: &Path, file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(cache)?;
    let mut new = tempfile::Builder::new().prefix(PART).tempfile_in(cache)?;
    new.write_all(bytes)?;
    new.persist(file).map(|_| ()).map_err(|e| e.error)
}

/// Whether `name` is one [`font`] gives.
fn ours(name: &std::ffi::OsStr) -> bool {
    name.len() == 2 * NAME_BYTES && name.as_encoded_bytes().iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Keeps the cache of cut-down fonts within bounds, oldest out first.
/// Any other file in the folder is left alone.
fn prune(cache: &Path) {
    super::store::sweep(cache, PART);
    let Ok(entries) = std::fs::read_dir(cache) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries.flatten().filter(|e| ours(&e.file_name())).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.metadata().ok()?.len(), e.path()))).collect();
    let mut bytes: u64 = files.iter().map(|f| f.1).sum();
    if bytes <= MAX_CACHE && files.len() <= MAX_CACHED {
        return;
    }
    files.sort();
    let mut count = files.len();
    for (_, size, path) in files {
        // Well under the bounds, so this isn't needed again right away.
        if bytes <= MAX_CACHE / 2 && count <= MAX_CACHED / 2 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            bytes -= size;
            count -= 1;
        }
    }
}

/// Ink bounds of a layout, in pixels from its start and baseline.
struct Ink {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

struct Pen {
    fonts: FontSystem,
    glyphs: SwashCache,
    family: String,
    weight: fontdb::Weight,
    style: fontdb::Style,
}

impl Pen {
    /// Lays `text` out in one line; `None` when the face lacks a letter.
    fn layout(&mut self, text: &str, size: f32) -> Option<Buffer> {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, size));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        let attrs = Attrs::new().family(fontdb::Family::Name(&self.family)).weight(self.weight).style(self.style);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer.layout_runs().next().is_some_and(|run| !run.glyphs.is_empty() && run.glyphs.iter().all(|g| g.glyph_id != 0)).then_some(buffer)
    }

    /// Calls `f` for every inked pixel, relative to the baseline.
    fn draw(&mut self, buffer: &mut Buffer, ink: Color, mut f: impl FnMut(i32, i32, Color)) {
        let baseline = buffer.layout_runs().next().map_or(0.0, |run| run.line_y) as i32;
        buffer.draw(&mut self.fonts, &mut self.glyphs, ink, |x, y, w, h, color| {
            if color.a() > 0 {
                for (dx, dy) in (0..h as i32).flat_map(|dy| (0..w as i32).map(move |dx| (dx, dy))) {
                    f(x + dx, y + dy - baseline, color);
                }
            }
        });
    }

    fn ink(&mut self, buffer: &mut Buffer) -> Option<Ink> {
        let mut ink: Option<Ink> = None;
        self.draw(buffer, Color::rgb(0, 0, 0), |x, y, _| {
            let i = ink.get_or_insert(Ink { left: x, right: x, top: y, bottom: y });
            (i.left, i.right, i.top, i.bottom) = (i.left.min(x), i.right.max(x), i.top.min(y), i.bottom.max(y));
        });
        ink
    }
}

/// Draws `want` with the font in `source`; `None` when it can't.
pub fn picture(source: fontdb::Source, want: &Want, look: &Look) -> Option<Picture> {
    // The font comes from outside; a panic in the shaper or the rasteriser
    // costs one picture, not the thread.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(source, want, look))).ok().flatten()
}

fn draw(source: fontdb::Source, want: &Want, look: &Look) -> Option<Picture> {
    let (height, max_width) = (look.height.clamp(1, MAX_SIDE), look.max_width.clamp(1, MAX_SIDE));
    let mut db = fontdb::Database::new();
    db.load_font_source(source);
    let (family, style) = {
        let face = db.faces().min_by_key(|f| (((f.style != fontdb::Style::Normal) != want.italic), f.weight.0.abs_diff(want.weight)))?;
        (face.families.first()?.0.clone(), face.style)
    };
    let mut pen = Pen { fonts: FontSystem::new_with_locale_and_db("en-US".into(), db), glyphs: SwashCache::new(), family, weight: fontdb::Weight(want.weight), style };
    let baseline = (height as f32 * BASELINE).round();
    let mut buffer = pen.layout(&want.text, look.size)?;
    let mut ink = pen.ink(&mut buffer)?;
    // Faces differ wildly in height and width at the same size: one that
    // doesn't fit is drawn again, smaller.
    let fits = |room: f32, needed: i32| if needed as f32 > room { room / needed as f32 } else { 1.0 };
    let scale = fits(baseline, -ink.top).min(fits(height as f32 - baseline, ink.bottom + 1)).min(fits(max_width as f32, ink.right - ink.left + 1));
    if scale < 1.0 {
        buffer = pen.layout(&want.text, look.size * scale.max(MIN_SCALE))?;
        ink = pen.ink(&mut buffer)?;
    }
    let width = ((ink.right - ink.left + 1) as u32).min(max_width);
    let mut pixels = vec![0u8; width as usize * height as usize * BGRA];
    let [r, g, b] = look.ink;
    pen.draw(&mut buffer, Color::rgb(r, g, b), |x, y, color| {
        let (x, y) = (x - ink.left, y + baseline as i32);
        if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
            let at = (y as usize * width as usize + x as usize) * BGRA;
            blend(&mut pixels[at..at + BGRA], color);
        }
    });
    Some(Picture { width, height, pixels })
}

/// Paints `color` over a straight-alpha BGRA pixel.
fn blend(pixel: &mut [u8], color: Color) {
    let (over, under) = (u32::from(color.a()), u32::from(pixel[3]));
    let full = u32::from(u8::MAX);
    let kept = under * (full - over) / full;
    let alpha = over + kept;
    if alpha == 0 {
        return;
    }
    for (channel, new) in pixel.iter_mut().zip([color.b(), color.g(), color.r()]) {
        *channel = ((u32::from(new) * over + u32::from(*channel) * kept) / alpha) as u8;
    }
    pixel[3] = alpha as u8;
}
