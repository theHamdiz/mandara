//! One line of text blended into a canvas.
//!
//! Joined letters overlap where they meet (Arabic above all). Blended one by
//! one, a translucent line would be stronger at every join, so its coverage is
//! collected first ([`join`]) and blended once. Letters that keep clear of each other need no collecting.

use cosmic_text::{FontSystem, PhysicalGlyph, SwashCache, SwashContent, SwashImage};

/// Full coverage, or an opaque ink.
const FULL: f32 = 255.0;
/// Pixels looked at together for anything to blend.
const STRETCH: usize = 8;

/// Premultiplied RGBA pixels, `width × height`.
pub(super) struct Canvas<'a> {
    data: &'a mut [u8],
    width: i32,
    height: i32,
}

/// Pixels `x0..x1` × `y0..y1` of a canvas.
#[derive(Clone, Copy)]
struct Area {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Area {
    /// What of `image` lands on `canvas`, if anything.
    fn of(image: &SwashImage, glyph: &PhysicalGlyph, canvas: &Canvas<'_>) -> Option<Self> {
        let (x, y) = corner(image, glyph);
        let (w, h) = (image.placement.width as i32, image.placement.height as i32);
        let area = Self { x0: x.max(0), y0: y.max(0), x1: (x + w).min(canvas.width), y1: (y + h).min(canvas.height) };
        (area.x0 < area.x1 && area.y0 < area.y1).then_some(area)
    }

    fn union(self, other: Self) -> Self {
        Self { x0: self.x0.min(other.x0), y0: self.y0.min(other.y0), x1: self.x1.max(other.x1), y1: self.y1.max(other.y1) }
    }

    fn width(self) -> usize {
        (self.x1 - self.x0) as usize
    }
}

/// Where `image`'s top left pixel goes.
fn corner(image: &SwashImage, glyph: &PhysicalGlyph) -> (i32, i32) {
    (glyph.x + image.placement.left, glyph.y - image.placement.top)
}

/// The part of `image`'s row for canvas row `y` inside `area`, `depth` bytes
/// a pixel.
fn row<'a>(image: &'a SwashImage, glyph: &PhysicalGlyph, area: Area, y: i32, depth: usize) -> &'a [u8] {
    let (left, top) = corner(image, glyph);
    let from = (y - top) as usize * image.placement.width as usize + (area.x0 - left) as usize;
    &image.data[from * depth..(from + area.width()) * depth]
}

/// Adds a letter's row of coverage to what the line has there. Where two
/// letters meet, each covers a part of the pixel: together they are as strong
/// as the stroke right beside it and never stronger. (The larger of the two
/// would leave a pale notch in small text, their sum a dark one.)
fn join(line: &mut [u8], letter: &[u8]) {
    // What the line had one pixel back, before this letter.
    let mut back = 0;
    for x in 0..line.len().min(letter.len()) {
        let (had, more) = (line[x], letter[x]);
        if had == 0 {
            line[x] = more;
        } else if more > 0 {
            let beside = |row: &[u8]| row.get(x + 1).copied().unwrap_or(0);
            let before = if x > 0 { letter[x - 1] } else { 0 };
            let stroke = had.max(more).max(back).max(before).max(beside(line)).max(beside(letter));
            line[x] = had.saturating_add(more).min(stroke);
        }
        back = had;
    }
}

/// Blends `rgb` at `alpha` over the premultiplied pixel `d`.
#[inline]
fn blend(d: &mut [u8; 4], [r, g, b]: [u8; 3], alpha: f32) {
    if alpha >= 1.0 {
        *d = [r, g, b, u8::MAX];
        return;
    }
    let inv = 1.0 - alpha;
    d[0] = (r as f32 * alpha + d[0] as f32 * inv).min(FULL) as u8;
    d[1] = (g as f32 * alpha + d[1] as f32 * inv).min(FULL) as u8;
    d[2] = (b as f32 * alpha + d[2] as f32 * inv).min(FULL) as u8;
    // Rounded: truncating left text drawn at a partial opacity over an
    // opaque backdrop one step short of opaque.
    d[3] = (alpha * FULL + d[3] as f32 * inv).round().min(FULL) as u8;
}

impl<'a> Canvas<'a> {
    pub fn of(pm: &'a mut tiny_skia::PixmapMut<'_>) -> Self {
        Self { width: pm.width() as i32, height: pm.height() as i32, data: pm.data_mut() }
    }

    /// The pixels from `(x, y)` on.
    fn from(&mut self, x: i32, y: i32) -> &mut [[u8; 4]] {
        let start = (y * self.width + x) as usize;
        &mut self.data.as_chunks_mut::<4>().0[start..]
    }

    /// Blends one row of `coverage` from `(x, y)` on.
    #[inline]
    fn cover(&mut self, x: i32, y: i32, coverage: &[u8], opacity: f32, ink: &impl Fn(i32) -> [u8; 4]) {
        for (n, (pixels, coverage)) in self.from(x, y).chunks_mut(STRETCH).zip(coverage.chunks(STRETCH)).enumerate() {
            // Most of a line's box is blank.
            if *coverage == [0; STRETCH] {
                continue;
            }
            let x = x + (n * STRETCH) as i32;
            for (x, (d, &covered)) in (x..).zip(pixels.iter_mut().zip(coverage)) {
                if covered > 0 {
                    let [r, g, b, a] = ink(x);
                    blend(d, [r, g, b], covered as f32 / FULL * opacity * (a as f32 / FULL));
                }
            }
        }
    }
}

/// Draws lines of text; keeps the coverage buffer from one to the next.
#[derive(Default)]
pub(super) struct LinePainter {
    /// Coverage of the line being drawn; all zero in between.
    coverage: Vec<u8>,
}

impl LinePainter {
    /// Draws the glyphs of one `line` in `ink` (straight RGBA by canvas
    /// column); emoji and other coloured glyphs keep their own colours.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        (fonts, glyphs): (&mut FontSystem, &mut SwashCache),
        line: impl Iterator<Item = PhysicalGlyph> + Clone,
        opacity: f32,
        ink: &impl Fn(i32) -> [u8; 4],
    ) {
        // The box of the letters, and whether two of them may share a pixel.
        let mut area: Option<Area> = None;
        let mut shared = false;
        for glyph in line.clone() {
            let Some(image) = glyphs.get_image(fonts, glyph.cache_key) else { continue };
            if image.content != SwashContent::Mask {
                continue;
            }
            let Some(here) = Area::of(image, &glyph, canvas) else { continue };
            shared |= area.is_some_and(|a| here.x0 < a.x1 && a.x0 < here.x1);
            area = Some(area.map_or(here, |a| a.union(here)));
        }
        let collected = area.filter(|_| shared);
        if let Some(area) = collected {
            let size = area.width() * (area.y1 - area.y0) as usize;
            if self.coverage.len() < size {
                self.coverage.resize(size, 0);
            }
        }
        // What of it is collected and not blended yet.
        let mut waiting: Option<Area> = None;
        for glyph in line {
            let Some(image) = glyphs.get_image(fonts, glyph.cache_key) else { continue };
            let Some(here) = Area::of(image, &glyph, canvas) else { continue };
            match (image.content, collected) {
                (SwashContent::Mask, Some(area)) => {
                    for y in here.y0..here.y1 {
                        let from = (y - area.y0) as usize * area.width() + (here.x0 - area.x0) as usize;
                        let into = &mut self.coverage[from..from + here.width()];
                        join(into, row(image, &glyph, here, y, 1));
                    }
                    waiting = Some(waiting.map_or(here, |w| w.union(here)));
                }
                (SwashContent::Mask, None) => {
                    for y in here.y0..here.y1 {
                        canvas.cover(here.x0, y, row(image, &glyph, here, y, 1), opacity, ink);
                    }
                }
                (SwashContent::Color, _) => {
                    // In the order of the line, over the letters before it.
                    if let (Some(area), Some(part)) = (collected, waiting.take()) {
                        self.blend(canvas, area, part, opacity, ink);
                    }
                    for y in here.y0..here.y1 {
                        let colours = row(image, &glyph, here, y, 4).as_chunks::<4>().0;
                        for (d, &[r, g, b, a]) in canvas.from(here.x0, y).iter_mut().zip(colours) {
                            if a > 0 {
                                blend(d, [r, g, b], a as f32 / FULL * opacity);
                            }
                        }
                    }
                }
                (SwashContent::SubpixelMask, _) => {}
            }
        }
        if let (Some(area), Some(part)) = (collected, waiting) {
            self.blend(canvas, area, part, opacity, ink);
        }
    }

    /// Blends `part` of the coverage collected for `area` and clears it.
    fn blend(&mut self, canvas: &mut Canvas<'_>, area: Area, part: Area, opacity: f32, ink: &impl Fn(i32) -> [u8; 4]) {
        for y in part.y0..part.y1 {
            let from = (y - area.y0) as usize * area.width() + (part.x0 - area.x0) as usize;
            let coverage = &mut self.coverage[from..from + part.width()];
            canvas.cover(part.x0, y, coverage, opacity, ink);
            coverage.fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::paint::{Font, TextPainter};
    use mandara_theme::Color;
    use tiny_skia::Pixmap;

    const SIZE: (u32, u32) = (420, 90);
    const AT: (f32, f32) = (12.0, 14.0);

    fn font(size: f32) -> Font<'static> {
        Font { family: "Alexandria", size, weight: 400, tabular: true, tracking: 0.0 }
    }

    /// `text` drawn on nothing.
    fn drawn(painter: &mut TextPainter, text: &str, size: f32, opacity: f32, gradient: bool) -> Pixmap {
        let mut pm = Pixmap::new(SIZE.0, SIZE.1).unwrap();
        let ink = Color::hex("#e6f0fa");
        if gradient {
            painter.draw_gradient(&mut pm.as_mut(), text, &font(size), AT.0, AT.1, ink, ink, opacity);
        } else {
            painter.draw(&mut pm.as_mut(), text, &font(size), AT.0, AT.1, ink, opacity);
        }
        pm
    }

    /// `text` as it used to be: every pixel of every letter blended by itself.
    fn letter_by_letter(painter: &mut TextPainter, text: &str, size: f32, opacity: f32) -> Pixmap {
        let mut pm = Pixmap::new(SIZE.0, SIZE.1).unwrap();
        let id = painter.shape(text, &font(size));
        let TextPainter { fonts, glyphs, shaped, .. } = painter;
        let mut pixels = pm.as_mut();
        let mut canvas = Canvas::of(&mut pixels);
        let [r, g, b, _] = Color::hex("#e6f0fa").to_rgba8();
        shaped.get_mut(&id).unwrap().buffer.draw(fonts, glyphs, cosmic_text::Color::rgb(r, g, b), |x, y, _, _, c| {
            if c.a() > 0 {
                blend(&mut canvas.from(x + AT.0 as i32, y + AT.1 as i32)[0], [c.r(), c.g(), c.b()], c.a() as f32 / FULL * opacity);
            }
        });
        pm
    }

    fn strongest(pm: &Pixmap) -> u8 {
        pm.pixels().iter().map(|p| p.alpha()).max().unwrap()
    }

    #[test]
    fn joined_letters_are_no_stronger_where_they_meet() {
        const HALF: u8 = 128;
        let mut painter = TextPainter::new();
        for text in ["نهاية الحديث", "الإسناد غير معروض"] {
            for size in [20.0, 34.0] {
                assert!(strongest(&letter_by_letter(&mut painter, text, size, 0.5)) > HALF + 20, "{text}: letters overlap");
                for gradient in [false, true] {
                    assert_eq!(strongest(&drawn(&mut painter, text, size, 0.5, gradient)), HALF, "{text} {size} {gradient}");
                }
            }
        }
    }

    #[test]
    fn letters_that_keep_clear_of_each_other_look_as_before() {
        let mut painter = TextPainter::new();
        for text in ["12:34", "20:45:18", "Friday, 25 December"] {
            for opacity in [1.0, 0.5] {
                assert!(drawn(&mut painter, text, 24.0, opacity, false) == letter_by_letter(&mut painter, text, 24.0, opacity), "{text} {opacity}");
            }
        }
    }

    #[test]
    fn a_join_is_as_strong_as_the_stroke_beside_it() {
        let meet = |mut line: Vec<u8>, letter: &[u8]| {
            join(&mut line, letter);
            line
        };
        // Each covers a part of the pixel they share: no notch, no dot.
        assert_eq!(meet(vec![0, 0, 86, 128, 128], &[128, 128, 96, 0, 0]), [128; 5]);
        assert_eq!(meet(vec![128, 128, 96, 0, 0], &[0, 0, 86, 128, 128]), [128; 5]);
        // Soft edges lying over each other stay as soft.
        assert_eq!(meet(vec![90; 4], &[90; 4]), [90; 4]);
        assert_eq!(meet(vec![0, 40, 0], &[70, 0, 255]), [70, 40, 255]);
        assert_eq!(meet(vec![200], &[100]), [200]);
    }

    /// A coloured glyph (an emoji) between joined letters.
    #[test]
    fn coloured_glyphs_keep_their_colours() {
        let mut painter = TextPainter::new();
        let text = "نهاية ☺";
        let id = painter.shape(text, &font(30.0));
        let at = text.find('☺').unwrap();
        let key = painter.shaped[&id].buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(move |g| (g.start, g.physical((0.0, run.line_y), 1.0).cache_key))).find(|(start, _)| *start == at).unwrap().1;
        let TextPainter { fonts, glyphs, .. } = &mut painter;
        glyphs.get_image(fonts, key);
        let mut image = SwashImage { content: SwashContent::Color, ..SwashImage::default() };
        image.placement = cosmic_text::Placement { left: 0, top: 20, width: 20, height: 20 };
        image.data = [255, 200, 0, 255].repeat(400);
        glyphs.image_cache.insert(key, Some(image));
        for opacity in [1.0, 0.5] {
            let plain = drawn(&mut painter, text, 30.0, opacity, false);
            let before = letter_by_letter(&mut painter, text, 30.0, opacity);
            let yellow = |pm: &Pixmap| pm.pixels().iter().enumerate().filter(|(_, p)| p.red() > p.blue().saturating_add(50)).map(|(i, p)| (i, *p)).collect::<Vec<_>>();
            assert_eq!(yellow(&plain).len(), 400);
            assert!(yellow(&plain) == yellow(&before));
            assert!(yellow(&drawn(&mut painter, text, 30.0, opacity, true)) == yellow(&before), "in a gradient too");
        }
    }

    #[test]
    fn a_line_cut_by_the_edges_of_its_canvas_is_the_same_line() {
        let mut painter = TextPainter::new();
        let whole = drawn(&mut painter, "نهاية الحديث", 30.0, 0.5, false);
        let mut cut = Pixmap::new(60, 24).unwrap();
        painter.draw(&mut cut.as_mut(), "نهاية الحديث", &font(30.0), AT.0 - 40.0, AT.1 - 20.0, Color::hex("#e6f0fa"), 0.5);
        for y in 0..24 {
            for x in 1..59 {
                assert_eq!(cut.pixel(x, y), whole.pixel(x + 40, y + 20), "{x} {y}");
            }
        }
        assert!(strongest(&cut) > 0);
        assert!(painter.line.coverage.iter().all(|c| *c == 0), "left clean for the next line");
        painter.release_glyphs();
        assert_eq!(painter.line.coverage.capacity(), 0);
    }
}
