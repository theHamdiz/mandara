//! The drawing tools of the snipping overlay: what each one is called, the
//! colours and sizes they draw in, and the marks on screen.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{Bounds, FillOptions, FillRule, Path, PathBuilder, Pixels, RenderImage, Window, fill, point, px, size};
use mandara_i18n::tk;
use mandara_services::screenshot::{Annotation, AnnotationKind, Hide, Veil};
use tiny_skia::PathSegment;

/// What a drag inside the selection does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Pen,
    Highlighter,
    Arrow,
    Box,
    Circle,
    Step,
    Hide,
}

impl Tool {
    pub(super) const ALL: [Tool; 8] = [Tool::Select, Tool::Pen, Tool::Highlighter, Tool::Arrow, Tool::Box, Tool::Circle, Tool::Step, Tool::Hide];

    pub(super) fn glyph(self) -> &'static str {
        match self {
            Tool::Select => "pointer",
            Tool::Pen => "pencil",
            Tool::Highlighter => "highlighter",
            Tool::Arrow => "arrow",
            Tool::Box => "maximize",
            Tool::Circle => "circle",
            Tool::Step => "step",
            Tool::Hide => "blur",
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Tool::Select => "tool-select",
            Tool::Pen => "tool-pen",
            Tool::Highlighter => "tool-highlighter",
            Tool::Arrow => "tool-arrow",
            Tool::Box => "tool-rect",
            Tool::Circle => "tool-ellipse",
            Tool::Step => "tool-step",
            Tool::Hide => "tool-hide",
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Tool::Select => tk("Select an area"),
            Tool::Pen => tk("Pen"),
            Tool::Highlighter => tk("Highlighter"),
            Tool::Arrow => tk("Arrow"),
            Tool::Box => tk("Box"),
            Tool::Circle => tk("Circle"),
            Tool::Step => tk("Numbered steps"),
            Tool::Hide => tk("Blur or pixelate"),
        }
    }

    /// The key that picks it.
    pub(super) fn key(self) -> &'static str {
        match self {
            Tool::Select => "V",
            Tool::Pen => "D",
            Tool::Highlighter => "H",
            Tool::Arrow => "A",
            Tool::Box => "B",
            Tool::Circle => "C",
            Tool::Step => "N",
            Tool::Hide => "X",
        }
    }

    pub(super) fn by_key(key: &str) -> Option<Tool> {
        Self::ALL.into_iter().find(|tool| tool.key().eq_ignore_ascii_case(key)).or((key == "o").then_some(Tool::Circle))
    }
}

/// A colour to draw in.
pub(super) struct Ink {
    pub name: &'static str,
    pub rgba: [u8; 4],
}

const fn ink(name: &'static str, [r, g, b]: [u8; 3]) -> Ink {
    Ink { name, rgba: [r, g, b, 255] }
}

pub(super) const INKS: [Ink; 8] = [
    ink(tk("Red"), [255, 69, 58]),
    ink(tk("Orange"), [255, 149, 0]),
    ink(tk("Yellow"), [255, 204, 0]),
    ink(tk("Green"), [52, 199, 89]),
    ink(tk("Blue"), [10, 132, 255]),
    ink(tk("Purple"), [175, 82, 222]),
    ink(tk("Black"), [28, 28, 30]),
    ink(tk("White"), [255, 255, 255]),
];
const RED: usize = 0;
const YELLOW: usize = 2;

pub(super) const SIZES: [&str; 3] = [tk("Thin"), tk("Medium"), tk("Thick")];
/// Logical pixels per size: lines, the highlighter, a step's radius, and the
/// cell of a hidden area (coarse enough that no letter fits in one).
const LINE_PX: [f32; 3] = [2.0, 3.5, 6.5];
const HIGHLIGHT_PX: [f32; 3] = [12.0, 18.0, 28.0];
const STEP_PX: [f32; 3] = [11.0, 14.0, 19.0];
const CELL_PX: [f32; 3] = [12.0, 18.0, 28.0];

/// What the tools draw with, kept for the next screenshot.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Pens {
    pub tool: Tool,
    ink: usize,
    /// The highlighter has a colour of its own.
    highlight: usize,
    pub size: usize,
    pub hide: Hide,
}

const FIRST: Pens = Pens { tool: Tool::Select, ink: RED, highlight: YELLOW, size: 1, hide: Hide::Blur };
static LAST: Mutex<Pens> = Mutex::new(FIRST);

impl Pens {
    /// As they were left, with the selecting tool in hand.
    pub(super) fn last() -> Self {
        Self { tool: Tool::Select, ..LAST.lock().map_or(FIRST, |pens| *pens) }
    }

    pub(super) fn keep(self) {
        if let Ok(mut last) = LAST.lock() {
            *last = self;
        }
    }

    pub(super) fn ink(&self) -> usize {
        if self.tool == Tool::Highlighter { self.highlight } else { self.ink }
    }

    pub(super) fn set_ink(&mut self, ink: usize) {
        if self.tool == Tool::Highlighter { self.highlight = ink } else { self.ink = ink }
    }

    /// Picks `tool`; the hiding tool again changes how it hides.
    pub(super) fn pick(&mut self, tool: Tool) {
        if tool == Tool::Hide && self.tool == Tool::Hide {
            self.hide = if self.hide == Hide::Blur { Hide::Pixelate } else { Hide::Blur };
        }
        self.tool = tool;
    }

    /// The mark a press at `at` starts; `next` numbers a step.
    pub(super) fn start(&self, at: (f32, f32), next: u16) -> Option<Annotation> {
        let (kind, sizes) = match self.tool {
            Tool::Select => return None,
            Tool::Pen => (AnnotationKind::Pen, LINE_PX),
            Tool::Highlighter => (AnnotationKind::Highlighter, HIGHLIGHT_PX),
            Tool::Arrow => (AnnotationKind::Arrow, LINE_PX),
            Tool::Box => (AnnotationKind::Rect, LINE_PX),
            Tool::Circle => (AnnotationKind::Ellipse, LINE_PX),
            Tool::Step => (AnnotationKind::Step(next), STEP_PX),
            Tool::Hide => (AnnotationKind::Hide(self.hide), CELL_PX),
        };
        Some(Annotation::new(kind, at, INKS[self.ink()].rgba, sizes[self.size]))
    }
}

/// Smallest move of a pen worth a point of its own, logical px.
const PEN_STEP_PX: f32 = 1.5;
/// Shorter drags are slips of the hand.
const SLIP_PX: f32 = 6.0;

/// A mark with the paths it is painted as (made once, not per frame).
#[derive(Clone)]
pub(super) struct Mark {
    pub shape: Annotation,
    paths: Vec<(Path<Pixels>, gpui::Rgba)>,
}

impl Mark {
    pub(super) fn new(shape: Annotation) -> Self {
        let paths = painted(&shape);
        Self { shape, paths }
    }

    /// The pointer went on to `p`.
    pub(super) fn drag(&mut self, p: (f32, f32)) {
        self.shape.to = p;
        if let Some(last) = self.shape.trail.last() {
            if (p.0 - last.0).hypot(p.1 - last.1) < PEN_STEP_PX {
                return;
            }
            self.shape.trail.push(p);
        }
        self.paths = painted(&self.shape);
    }

    /// Whether it is more than an accidental click.
    pub(super) fn meant(&self) -> bool {
        let a = &self.shape;
        match a.kind {
            AnnotationKind::Step(_) => true,
            // A fast stroke may come as few points, far apart.
            AnnotationKind::Pen | AnnotationKind::Highlighter => a.trail.len() > 2 || a.trail.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum::<f32>() > SLIP_PX,
            _ => (a.to.0 - a.from.0).abs() + (a.to.1 - a.from.1).abs() > SLIP_PX,
        }
    }
}

fn painted(shape: &Annotation) -> Vec<(Path<Pixels>, gpui::Rgba)> {
    let at = |p: tiny_skia::Point| point(px(p.x), px(p.y));
    shape
        .layers()
        .into_iter()
        .filter_map(|layer| {
            let mut pb = PathBuilder::fill().with_style(gpui::PathStyle::Fill(FillOptions::default().with_fill_rule(FillRule::NonZero)));
            for segment in layer.path.segments() {
                match segment {
                    PathSegment::MoveTo(p) => pb.move_to(at(p)),
                    PathSegment::LineTo(p) => pb.line_to(at(p)),
                    PathSegment::QuadTo(c, p) => pb.curve_to(at(p), at(c)),
                    PathSegment::CubicTo(a, b, p) => pb.cubic_bezier_to(at(p), at(a), at(b)),
                    PathSegment::Close => pb.close(),
                }
            }
            let [r, g, b, a] = layer.color.map(|c| f32::from(c) / 255.0);
            pb.build().ok().map(|path| (path, gpui::Rgba { r, g, b, a }))
        })
        .collect()
}

/// The steps already placed, plus one.
pub(super) fn next_step(marks: &[Rc<Mark>]) -> u16 {
    marks.iter().filter_map(|m| if let AnnotationKind::Step(n) = m.shape.kind { Some(n) } else { None }).max().unwrap_or(0).saturating_add(1)
}

/// The averaged screen for one size of hidden areas, and its blur, small.
#[derive(Clone)]
pub(super) struct Cover {
    pub veil: Arc<Veil>,
    blur: Arc<RenderImage>,
}

/// Pixels of the small blur per cell: smooth once the screen is `cell` / this
/// times larger.
const BLUR_TEXELS: u32 = 4;

/// The side of a hidden area's cells, in pixels of the frame.
pub(super) fn cell(mark: &Annotation, scale: f32) -> u32 {
    (mark.width * scale).round().max(1.0) as u32
}

impl Cover {
    /// Call off the UI thread.
    pub(super) fn new(bgra: &[u8], width: u32, cell: u32) -> Self {
        let veil = Veil::new(bgra, width, cell);
        let mut blur = veil.blurred_small(BLUR_TEXELS);
        for pixel in blur.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Self { veil: Arc::new(veil), blur: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(blur)])) }
    }

    /// `area` in the frame's pixels, the ones the picture will have there.
    fn paint(&self, (l, t, r, b): (f32, f32, f32, f32), how: Hide, scale: f32, window: &mut Window) {
        let bounds = |l: f32, t: f32, r: f32, b: f32| Bounds { origin: point(px(l / scale), px(t / scale)), size: size(px((r - l) / scale), px((b - t) / scale)) };
        match how {
            Hide::Pixelate => {
                for ((l, t, r, b), [red, green, blue]) in self.veil.squares((l as u32, t as u32, r as u32, b as u32)) {
                    let color = gpui::Rgba { r: f32::from(red) / 255.0, g: f32::from(green) / 255.0, b: f32::from(blue) / 255.0, a: 1.0 };
                    window.paint_quad(fill(bounds(l as f32, t as f32, r as f32, b as f32), color));
                }
            }
            Hide::Blur => {
                let small = self.blur.size(0);
                let grow = self.veil.cell() as f32 / BLUR_TEXELS as f32;
                let whole = bounds(0.0, 0.0, i32::from(small.width) as f32 * grow, i32::from(small.height) as f32 * grow);
                let shown = gpui::ContentMask { bounds: bounds(l, t, r, b), corner_radii: gpui::Corners::default() };
                window.with_content_mask(Some(shown), |window| {
                    if let Err(err) = window.paint_image(whole, whole, gpui::Corners::default(), self.blur.clone(), 0, false) {
                        tracing::debug!("blurred area: {err:#}");
                    }
                });
            }
        }
    }
}

/// Draws `marks`, placed in the picture, onto it. `origin` is the picture's
/// first pixel in the frame. A hidden area whose veil isn't in `veils` gets
/// one here. Call off the UI thread.
pub(super) fn draw(image: &mut image::RgbaImage, marks: &[Annotation], mut veils: Vec<Arc<Veil>>, (bgra, width): (&[u8], u32), origin: (u32, u32)) {
    for mark in marks {
        let AnnotationKind::Hide(how) = mark.kind else {
            mandara_services::screenshot::annotate(image, mark);
            continue;
        };
        let cell = cell(mark, 1.0);
        let known = veils.iter().position(|v| v.cell() == cell).unwrap_or_else(|| {
            veils.push(Arc::new(Veil::new(bgra, width, cell)));
            veils.len() - 1
        });
        veils[known].cover(image, origin, mark.area(), how);
    }
}

/// Stands in for a hidden area until its cells are ready.
const UNREADY: gpui::Rgba = gpui::Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };

/// Paints `mark` over the frozen screen, as it will be in the picture.
pub(super) fn paint(mark: &Mark, covers: &[Cover], scale: f32, window: &mut Window) {
    if let AnnotationKind::Hide(how) = mark.shape.kind {
        let (l, t, r, b) = mark.shape.pixels(scale);
        match covers.iter().find(|c| c.veil.cell() == cell(&mark.shape, scale)) {
            Some(cover) => cover.paint((l, t, r, b), how, scale, window),
            None => window.paint_quad(fill(Bounds { origin: point(px(l / scale), px(t / scale)), size: size(px((r - l) / scale), px((b - t) / scale)) }, UNREADY)),
        }
    }
    for (path, color) in &mark.paths {
        window.paint_path(path.clone(), *color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_key_of_its_own() {
        for tool in Tool::ALL {
            assert_eq!(Tool::by_key(&tool.key().to_lowercase()), Some(tool));
        }
        assert_eq!(Tool::by_key("o"), Some(Tool::Circle));
        assert_eq!(Tool::by_key("p"), None, "P is the pointer's");
    }

    #[test]
    fn steps_count_up_and_an_undone_one_comes_back() {
        let pens = Pens { tool: Tool::Step, ..FIRST };
        let mut marks: Vec<Rc<Mark>> = Vec::new();
        for want in 1..=12 {
            assert_eq!(next_step(&marks), want);
            marks.extend(pens.start((5.0, 5.0), next_step(&marks)).map(|a| Rc::new(Mark::new(a))));
        }
        marks.pop();
        assert_eq!(next_step(&marks), 12);
    }

    #[test]
    fn a_click_places_a_step_and_nothing_else() {
        for tool in Tool::ALL.into_iter().skip(1) {
            let mark = Mark::new(Pens { tool, ..FIRST }.start((5.0, 5.0), 1).expect("a drawing tool"));
            assert_eq!(mark.meant(), tool == Tool::Step, "{tool:?}");
        }
        assert!(FIRST.start((5.0, 5.0), 1).is_none());
    }

    #[test]
    fn a_picture_hides_what_the_overlay_hides_before_its_cells_are_ready_too() {
        let frame: Vec<u8> = (0..200 * 100u32).flat_map(|i| [if i / 2 % 2 == 0 { 255 } else { 0 }; 3].into_iter().chain([255])).collect();
        let mark = Annotation { to: (60.0, 40.0), ..Pens { tool: Tool::Hide, ..FIRST }.start((10.0, 10.0), 1).expect("a mark") };
        let mut veils = Vec::new();
        for _ in 0..2 {
            let mut picture = image::RgbaImage::new(100, 60);
            draw(&mut picture, std::slice::from_ref(&mark), std::mem::take(&mut veils), (&frame, 200), (50, 20));
            assert!((90..=165).contains(&picture.get_pixel(30, 30).0[0]));
            assert_eq!(picture.get_pixel(5, 5).0, [0; 4]);
            veils = vec![Arc::new(Veil::new(&frame, 200, cell(&mark, 1.0)))];
        }
    }

    #[test]
    fn a_pen_follows_the_pointer_without_piling_up_points() {
        let mut mark = Mark::new(Pens { tool: Tool::Pen, ..FIRST }.start((0.0, 0.0), 1).expect("a pen"));
        for i in 1..=100 {
            mark.drag((i as f32 * 0.5, 0.0));
        }
        assert!(mark.meant());
        assert!((30..=36).contains(&mark.shape.trail.len()), "{}", mark.shape.trail.len());
        assert_eq!(mark.shape.to, (50.0, 0.0));
        assert_eq!(mark.paths.len(), 1);
    }

    #[test]
    fn a_fast_stroke_counts_however_few_points_it_came_as() {
        for tool in [Tool::Pen, Tool::Highlighter] {
            let stroke = |to: f32| {
                let mut mark = Mark::new(Pens { tool, ..FIRST }.start((0.0, 0.0), 1).expect("a stroke"));
                mark.drag((to, 0.0));
                mark.meant()
            };
            assert!(stroke(100.0));
            assert!(!stroke(3.0), "a slip of the hand");
        }
    }

    #[test]
    fn the_highlighter_keeps_its_own_colour_and_hiding_changes_style() {
        let mut pens = FIRST;
        pens.pick(Tool::Highlighter);
        pens.set_ink(3);
        pens.pick(Tool::Pen);
        assert_eq!(pens.ink(), RED);
        pens.pick(Tool::Hide);
        assert_eq!(pens.hide, Hide::Blur);
        pens.pick(Tool::Hide);
        assert_eq!(pens.hide, Hide::Pixelate);
        pens.pick(Tool::Highlighter);
        assert_eq!(pens.ink(), 3);
    }
}
