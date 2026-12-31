//! Wrapped paragraphs that may contain right-to-left text.
//!
//! GPUI wraps a paragraph by walking the glyphs of its single shaped line in
//! storage order and cutting where `x` passes the wrap width
//! (`LineLayout::compute_wrap_boundaries`). That assumes `x` grows with the
//! glyph index. A right-to-left paragraph is shaped with `x` *falling* from
//! the line width to 0, so the second glyph already "passes" the width (a
//! one-letter first row) and every later width comes out negative (the rest
//! never wraps and overflows). Its char-width line wrapper also treats every
//! Arabic letter as a break opportunity (`is_word_char` knows Latin,
//! Cyrillic and Bengali only) and measures letters in their isolated forms.
//!
//! [`paragraph`] wraps by itself instead: it measures whole words with the
//! real shaper (Arabic joins inside words, never across spaces), breaks
//! rows at spaces (characters only inside a word wider than the row), and
//! shapes each row as its own line, so the bidi algorithm orders every row
//! on its own, as UAX #9 asks. A row that opens with a word of the other
//! direction gets an invisible mark so it keeps the paragraph's direction.
//! It follows the inherited text style (font, size, color, line height,
//! alignment, `line_clamp`, `white_space`, `text_overflow`) like GPUI text.
//! Text without right-to-left characters stays plain GPUI text.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, InteractiveText, IntoElement, LayoutId, MouseButton, MouseUpEvent, Pixels, Point, ShapedLine,
    SharedString, Size, StyledText, TextAlign, TextRun, TextStyle, WhiteSpace, Window, point, px,
};
use smallvec::SmallVec;
use unicode_segmentation::UnicodeSegmentation as _;

use super::{LRM, RLM};

/// The space that keeps the words beside it on one row.
const NBSP: char = '\u{00A0}';
/// Appended to a clamped paragraph's last row.
const ELLIPSIS: &str = "…";
/// Width slack before a laid-out paragraph is re-wrapped at paint time.
const REWRAP_EPSILON_PX: f32 = 0.5;
/// How much narrower than asked a box can come out: both its edges land on
/// whole device pixels.
const SNAP_PX: f32 = 1.0;

/// A wrapping paragraph of `text` (see the module docs).
pub fn paragraph(text: impl Into<SharedString>) -> AnyElement {
    styled_paragraph(text, Vec::new())
}

/// [`paragraph`] with styled byte ranges (bold, links, …), sorted and
/// non-overlapping, on char boundaries.
pub fn styled_paragraph(text: impl Into<SharedString>, highlights: Vec<(Range<usize>, HighlightStyle)>) -> AnyElement {
    let (text, highlights) = hold_commands(text.into(), highlights);
    if !super::has_rtl(&text) {
        return Latin { text, highlights }.into_any_element();
    }
    let (text, highlights) = mark_latin(text, highlights);
    Paragraph { text, highlights, families: Vec::new(), links: None, layout: Rc::default(), handle: None, line: None, kept: None, own_side: false, full_width: false, keep_spaces: false }.into_any_element()
}

/// The name every command a sentence can tell you to run starts with.
const COMMAND: &str = "mandara ";
/// The longest command (in bytes) kept on one row. A longer one breaks at
/// its spaces, as it could be wider than the text's column.
const HELD_COMMAND_MAX: usize = 48;
/// Quotation marks around a command, opening or closing.
const QUOTES: [char; 12] = ['`', '"', '“', '”', '„', '«', '»', '‹', '›', '「', '」', '\''];

/// `text` with no-break spaces inside the commands it tells you to run, so
/// `mandara setup --compositor jay` isn't split over two rows, and
/// `highlights` moved along. For drawing only: what a button copies is the
/// command itself.
fn hold_commands(text: SharedString, mut highlights: Vec<(Range<usize>, HighlightStyle)>) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let mut spaces: Vec<usize> = Vec::new();
    for (at, _) in text.match_indices(COMMAND) {
        let before = text[..at].trim_end_matches(NBSP);
        if spaces.last().is_some_and(|&last| at < last) || before.ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        let command = &text[at..at + command_len(&text[at..], before.ends_with(QUOTES))];
        if command.len() <= HELD_COMMAND_MAX {
            spaces.extend(command.match_indices(' ').map(|(i, _)| at + i));
        }
    }
    if spaces.is_empty() {
        return (text, highlights);
    }
    let mut held = String::with_capacity(text.len() + spaces.len());
    let mut from = 0;
    for &at in &spaces {
        held.push_str(&text[from..at]);
        held.push(NBSP);
        from = at + 1;
    }
    held.push_str(&text[from..]);
    for (range, _) in &mut highlights {
        let moved = |at: usize| at + spaces.partition_point(|&space| space < at) * (NBSP.len_utf8() - 1);
        *range = moved(range.start)..moved(range.end);
    }
    (held.into(), highlights)
}

/// How long the command at the start of `text` is: up to the closing mark
/// when it is `quoted`, else its subcommand and the options after it.
fn command_len(text: &str, quoted: bool) -> usize {
    if quoted && let Some(end) = text.find(QUOTES) && text[..end].trim_end_matches(NBSP).is_ascii() {
        return text[..end].trim_end_matches(NBSP).len();
    }
    let mut len = COMMAND.trim_end().len();
    let mut takes_value = true;
    for word in text[len..].split(' ').skip(1) {
        let option = word.starts_with('-');
        if word.is_empty() || !word.is_ascii() || !(option || takes_value) {
            break;
        }
        len += 1 + word.len();
        takes_value = option && word.starts_with("--") && !word.contains('=');
    }
    len
}

/// `text` with the marks its paths, flags, values and items need (see
/// [`super::mark_points`]), and `highlights` moved along.
fn mark_latin(text: SharedString, mut highlights: Vec<(Range<usize>, HighlightStyle)>) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    if !super::paragraph_is_rtl(&text, super::rtl()) {
        return (text, highlights);
    }
    let points = super::mark_points(&text);
    if points.is_empty() {
        return (text, highlights);
    }
    let mut marked = String::with_capacity(text.len() + points.len() * LRM.len_utf8());
    let mut from = 0;
    for &(at, mark) in &points {
        marked.push_str(&text[from..at]);
        marked.push(mark);
        from = at;
    }
    marked.push_str(&text[from..]);
    for (range, _) in &mut highlights {
        let moved = |at: usize| at + points.partition_point(|&(p, _)| p <= at) * LRM.len_utf8();
        *range = moved(range.start)..moved(range.end);
    }
    (marked.into(), highlights)
}

/// Wrapped paragraphs one surface keeps between frames, so a long text is
/// shaped once and then only scrolled: a verse or a hadith of thousands of
/// words costs no wrapping or shaping while the wheel moves it. Rows are
/// reused only for exactly the same words, font, size, colour, line height,
/// alignment, width and fonts (the fallback for Arabic can be changed);
/// anything else wraps anew. Bounded
/// ([`KEPT_LAYOUTS`], the least recently used goes first) and dropped with
/// the surface that owns it.
#[derive(Clone, Default)]
pub struct Kept(Rc<RefCell<Vec<Rc<Rows>>>>);

/// Layouts a [`Kept`] holds at most: a card's four texts (chain, words,
/// what follows, meaning), each at the few widths one layout pass asks for.
const KEPT_LAYOUTS: usize = 12;

impl Kept {
    /// The kept copy of `text` when a layout holds it, else a new one.
    fn text(&self, text: &str) -> SharedString {
        self.0.borrow().iter().find(|r| r.inputs.text.as_ref() == text).map_or_else(|| SharedString::from(text.to_string()), |r| r.inputs.text.clone())
    }

    /// The rows of `inputs` at `width`, wrapped only when no kept layout
    /// matches.
    fn rows(&self, inputs: &Rc<Inputs>, width: Option<Pixels>, line_height: Pixels, align: TextAlign, window: &mut Window) -> Rc<Rows> {
        let mut kept = self.0.borrow_mut();
        forget_other_fonts(&mut kept, window.text_system().fonts_generation());
        let at = kept.iter().position(|r| r.wrapped_for(inputs, width, line_height, align));
        let rows = match at {
            Some(i) => kept.remove(i),
            None => Rc::new(layout_rows(inputs, width, line_height, align, window.text_system())),
        };
        kept.truncate(KEPT_LAYOUTS - 1);
        kept.insert(0, rows.clone());
        rows
    }
}

/// Drops the rows shaped before the fonts or their fallbacks last changed.
fn forget_other_fonts(kept: &mut Vec<Rc<Rows>>, now: usize) {
    kept.retain(|rows| rows.fonts == now);
}

/// A reading paragraph: [`paragraph`]'s own layout whatever the direction
/// (a translation reads like the Arabic beside it), its rows kept in `kept`
/// between frames.
pub fn reading_paragraph(text: &str, kept: &Kept) -> AnyElement {
    Paragraph { text: kept.text(text), highlights: Vec::new(), families: Vec::new(), links: None, layout: Rc::default(), handle: None, line: None, kept: Some(kept.clone()), own_side: true, full_width: false, keep_spaces: false }.into_any_element()
}

/// [`paragraph`] with this module's own layout whatever the direction, for
/// a few clamped lines: they end on a whole word with an ellipsis, never
/// inside a word. Only the rows shown are measured.
pub fn clamped_paragraph(text: impl Into<SharedString>) -> AnyElement {
    Paragraph { text: text.into(), highlights: Vec::new(), families: Vec::new(), links: None, layout: Rc::default(), handle: None, line: None, kept: None, own_side: false, full_width: false, keep_spaces: false }.into_any_element()
}

/// The laid-out rows of an editable paragraph, shared with its editor:
/// caret positions, hit tests and selection rectangles in window space,
/// valid after the paragraph's prepaint (e.g. in a later sibling's paint).
#[derive(Clone, Default)]
pub struct ParagraphLayout {
    rows: Rc<RefCell<Option<Rc<Rows>>>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// How far a line longer than its field is moved to show the caret
    /// ([`editable_line`]).
    shift: Rc<Cell<Pixels>>,
}

/// An editor's text: always this module's own layout (whatever the
/// direction), reporting its rows through `layout`.
pub fn editable_paragraph(text: impl Into<SharedString>, layout: &ParagraphLayout) -> AnyElement {
    Paragraph { text: text.into(), highlights: Vec::new(), families: Vec::new(), links: None, layout: layout.rows.clone(), handle: Some(layout.clone()), line: None, kept: None, own_side: true, full_width: false, keep_spaces: true }.into_any_element()
}

/// [`editable_paragraph`] on one line: longer than its field, it moves so the
/// caret at byte `caret` stays in sight, and shows its start without one.
pub fn editable_line(text: impl Into<SharedString>, layout: &ParagraphLayout, caret: Option<usize>) -> AnyElement {
    Paragraph { text: text.into(), highlights: Vec::new(), families: Vec::new(), links: None, layout: layout.rows.clone(), handle: Some(layout.clone()), line: Some(caret), kept: None, own_side: true, full_width: false, keep_spaces: true }.into_any_element()
}

impl ParagraphLayout {
    /// Where a caret before byte `index` is drawn: a `width`-wide bar the
    /// height of a line.
    pub fn caret_bounds(&self, index: usize, width: Pixels) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds.get()?;
        let rows = self.rows.borrow();
        let rows = rows.as_ref()?;
        if rows.lines.is_empty() {
            return None;
        }
        let index = crate::text_field::floor_boundary(rows.inputs.text.as_ref(), index);
        let r = rows.row_of(index);
        let mut x = rows.caret_x(r, index, bounds);
        if rows.inputs.wrap {
            // Spaces typed past the end of a full row.
            x = x.max(bounds.left()).min(bounds.right());
        }
        Some(Bounds::new(point(x - width / 2.0, bounds.origin.y + rows.line_height * r as f32), gpui::size(width, rows.line_height)))
    }

    /// The caret index (a char boundary) nearest to `pos`.
    pub fn caret_index_at(&self, pos: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds.get()?;
        let rows = self.rows.borrow();
        rows.as_ref().map(|rows| rows.caret_index_at(bounds, pos))
    }

    /// Where the first row begins that is still in sight, by half at least,
    /// with the topmost `hidden` of the paragraph scrolled away.
    pub fn first_in_sight(&self, hidden: Pixels) -> Option<usize> {
        self.rows.borrow().as_ref()?.first_in_sight(hidden)
    }

    /// Rectangles covering the byte range `range`, one per row it touches.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        self.rows.borrow().as_ref().map_or_else(Vec::new, |r| r.selection_rects(self.bounds.get(), &range))
    }
}

/// Called with the index of the clicked link range.
pub type LinkHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// [`linked_paragraph`] laid out by this module whatever its direction,
/// reporting its rows through `layout`, so a sibling painted under it can
/// draw behind ranges of it (`ParagraphLayout::selection_rects`), e.g. the
/// verse being recited.
pub fn linked_paragraph_with_layout(
    text: impl Into<SharedString>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<Range<usize>>,
    on_click: LinkHandler,
    layout: &ParagraphLayout,
) -> AnyElement {
    let links = (!links.is_empty()).then_some((links, on_click));
    Paragraph { text: text.into(), highlights, families: Vec::new(), links, layout: layout.rows.clone(), handle: Some(layout.clone()), line: None, kept: None, own_side: true, full_width: false, keep_spaces: false }.into_any_element()
}

/// [`styled_paragraph`] with font families for byte ranges (`families`,
/// e.g. inline code in the monospace font) and clickable `links` ranges:
/// `on_click` gets the index of the range clicked (`id` keys GPUI's
/// interactive text for left-to-right paragraphs). Both lists are sorted
/// and non-overlapping, on char boundaries.
pub fn linked_paragraph(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    families: Vec<(Range<usize>, SharedString)>,
    links: Vec<Range<usize>>,
    on_click: LinkHandler,
) -> AnyElement {
    let text = text.into();
    if !super::has_rtl(&text) {
        let styled = StyledText::new(text).with_highlights(highlights);
        let styled = if families.is_empty() { styled } else { styled.with_font_family_overrides(families) };
        if links.is_empty() {
            return styled.into_any_element();
        }
        return InteractiveText::new(id, styled).on_click(links, move |ix, window, cx| on_click(ix, window, cx)).into_any_element();
    }
    let links = (!links.is_empty()).then_some((links, on_click));
    Paragraph { text, highlights, families, links, layout: Rc::default(), handle: None, line: None, kept: None, own_side: false, full_width: false, keep_spaces: false }.into_any_element()
}

/// The element behind [`paragraph`] for text with right-to-left characters.
pub struct Paragraph {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    families: Vec<(Range<usize>, SharedString)>,
    links: Option<(Vec<Range<usize>>, LinkHandler)>,
    layout: Rc<RefCell<Option<Rc<Rows>>>>,
    /// Set for an editor's text ([`editable_paragraph`]).
    handle: Option<ParagraphLayout>,
    /// Set for [`editable_line`]: where its caret is, if it has one.
    line: Option<Option<usize>>,
    /// Where a reading paragraph keeps its rows between frames
    /// ([`reading_paragraph`]).
    kept: Option<Kept>,
    /// Text that reads left to right starts at the left even where the
    /// interface starts at the right.
    own_side: bool,
    /// Asked for the least room it needs, it names the width of its longest
    /// line, as GPUI's text does ([`Latin`]).
    full_width: bool,
    /// See [`Inputs::keep_spaces`].
    keep_spaces: bool,
}

/// [`styled_paragraph`]'s text without right-to-left characters: GPUI's own
/// text, unless its rows are lined up at the right or in the middle. GPUI
/// counts the space a row breaks at as part of it, so those rows stood a few
/// pixels short of the edge; [`Paragraph`] ends a row at its last word.
struct Latin {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

/// Whether left-to-right `text` in this alignment is wrapped by
/// [`Paragraph`]. A word alone, or text kept on one row, has no such space
/// and stays GPUI's.
fn needs_own_rows(text: &str, align: TextAlign, white_space: WhiteSpace) -> bool {
    align != TextAlign::Left && white_space == WhiteSpace::Normal && text.contains(' ')
}

impl IntoElement for Latin {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Latin {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, AnyElement) {
        let (text, highlights) = (self.text.clone(), std::mem::take(&mut self.highlights));
        let style = window.text_style();
        let mut drawn = if needs_own_rows(&text, style.text_align, style.white_space) {
            Paragraph { text, highlights, families: Vec::new(), links: None, layout: Rc::default(), handle: None, line: None, kept: None, own_side: false, full_width: true, keep_spaces: false }.into_any_element()
        } else {
            StyledText::new(text).with_highlights(highlights).into_any_element()
        };
        (drawn.request_layout(window, cx), drawn)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, drawn: &mut AnyElement, window: &mut Window, cx: &mut App) {
        drawn.prepaint(window, cx);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, drawn: &mut AnyElement, _: &mut (), window: &mut Window, cx: &mut App) {
        drawn.paint(window, cx);
    }
}

/// What a layout pass needs to (re)wrap the paragraph.
#[derive(PartialEq)]
struct Inputs {
    text: SharedString,
    runs: Vec<TextRun>,
    font_size: Pixels,
    rtl: bool,
    wrap: bool,
    max_lines: Option<usize>,
    ellipsize: bool,
    /// Left-to-right text on one line ([`Latin`]): shaped once as a whole,
    /// its rows cut where its words stand in it.
    whole: bool,
    /// An editor's text: the spaces at the end of a line belong to its row,
    /// so a caret can stand after them.
    keep_spaces: bool,
}

/// The paragraph wrapped at one width.
struct Rows {
    inputs: Rc<Inputs>,
    wrap_width: Option<Pixels>,
    lines: Vec<ShapedLine>,
    /// Per row: where its text starts in the paragraph, and the bytes of
    /// direction mark shaped in front of it.
    starts: Vec<(usize, usize)>,
    /// Per row: where its text (before any ellipsis) ends.
    ends: Vec<usize>,
    line_height: Pixels,
    align: TextAlign,
    size: Size<Pixels>,
    /// [`gpui::TextSystem::fonts_generation`] when they were shaped.
    fonts: usize,
}

impl IntoElement for Paragraph {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Paragraph {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let line_height = window.pixel_snap(style.line_height.to_pixels(font_size.into(), rem));
        let rtl = super::paragraph_is_rtl(&self.text, super::rtl());
        let inputs = Rc::new(Inputs {
            runs: with_families(runs(&self.text, &style, std::mem::take(&mut self.highlights)), &self.families),
            text: self.text.clone(),
            font_size,
            rtl,
            wrap: style.white_space == WhiteSpace::Normal,
            max_lines: style.line_clamp,
            ellipsize: style.line_clamp.is_some() || style.text_overflow.is_some(),
            whole: self.full_width && !self.text.contains('\n'),
            keep_spaces: self.keep_spaces,
        });
        let align = paragraph_align(style.text_align, super::rtl(), rtl, self.own_side);
        let state = self.layout.clone();
        let kept = self.kept.clone();
        let full_width = self.full_width;
        let id = window.request_measured_layout(Default::default(), move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(w) => Some(w),
                AvailableSpace::MinContent if !full_width => Some(Pixels::ZERO),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
            });
            // One frame asks more than once; the last answer often still holds.
            let held = state.borrow().as_ref().filter(|rows| rows.hold_at(&inputs, width, line_height, align)).map(|rows| rows.size);
            held.unwrap_or_else(|| {
                let rows = wrapped(kept.as_ref(), &inputs, width, line_height, align, window);
                let size = rows.size;
                state.replace(Some(rows));
                size
            })
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) {
        let mut state = self.layout.borrow_mut();
        if let Some(handle) = &self.handle {
            let shift = match (self.line, state.as_ref()) {
                (Some(caret), Some(rows)) => rows.shift_to(caret, handle.shift.get(), bounds),
                _ => Pixels::ZERO,
            };
            handle.shift.set(shift);
            handle.bounds.set(Some(bounds + point(shift, Pixels::ZERO)));
        }
        let Some(rows) = state.as_ref() else { return };
        let stale = rows.inputs.wrap && !rows_still_fit(rows.wrap_width.map(f32::from), rows.size.width.into(), bounds.size.width.into());
        if stale {
            let rewrapped = wrapped(self.kept.as_ref(), &rows.inputs.clone(), Some(bounds.size.width), rows.line_height, rows.align, window);
            *state = Some(rewrapped);
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let bounds = self.handle.as_ref().map_or(bounds, |handle| bounds + point(handle.shift.get(), Pixels::ZERO));
        {
            let state = self.layout.borrow();
            let Some(rows) = state.as_ref() else { return };
            // Only the rows in sight: a long text inside a scroller paints
            // a screenful, not all of it.
            let seen = visible_rows(bounds.origin.y, rows.line_height, rows.lines.len(), window.content_mask().bounds);
            for (i, line) in rows.lines.iter().enumerate().take(seen.end).skip(seen.start) {
                let origin = point(bounds.origin.x, bounds.origin.y + rows.line_height * i as f32);
                if let Err(e) = line.paint(origin, rows.line_height, rows.align, Some(bounds.size.width), window, cx) {
                    tracing::debug!("paragraph row failed to paint: {e:#}");
                }
            }
        }
        if let Some((links, on_click)) = self.links.take() {
            let layout = self.layout.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !bounds.contains(&ev.position) {
                    return;
                }
                let hit = layout.borrow().as_ref().and_then(|rows| rows.index_at(bounds, ev.position));
                if let Some(link) = hit.and_then(|ix| links.iter().position(|r| r.contains(&ix))) {
                    on_click(link, window, cx);
                }
            });
        }
    }
}

/// One glyph of a row: the paragraph byte index of its character and its
/// horizontal extent within the row.
#[derive(Clone, Copy, Debug)]
struct GlyphSpan {
    index: usize,
    x0: f32,
    x1: f32,
}

/// The rows of `inputs` at `width`: from `kept` when it holds them.
fn wrapped(kept: Option<&Kept>, inputs: &Rc<Inputs>, width: Option<Pixels>, line_height: Pixels, align: TextAlign, window: &mut Window) -> Rc<Rows> {
    match kept {
        Some(kept) => kept.rows(inputs, width, line_height, align, window),
        None => Rc::new(layout_rows(inputs, width, line_height, align, window.text_system())),
    }
}

/// The rows of a paragraph (its top at `top`, `rows` of them) that reach
/// into `mask`, with one more on either side: marks above and below the
/// letters may leave their own row.
fn visible_rows(top: Pixels, line_height: Pixels, rows: usize, mask: Bounds<Pixels>) -> Range<usize> {
    if line_height <= Pixels::ZERO {
        return 0..rows;
    }
    let first = ((mask.top() - top) / line_height).floor() - 1.0;
    let end = ((mask.bottom() - top) / line_height).ceil() + 1.0;
    let clamp = |v: f32| v.clamp(0.0, rows as f32) as usize;
    clamp(first)..clamp(end)
}

impl Rows {
    /// Whether these are the rows of `inputs` at `width`, as they would be
    /// wrapped now.
    fn wrapped_for(&self, inputs: &Rc<Inputs>, width: Option<Pixels>, line_height: Pixels, align: TextAlign) -> bool {
        // Text that doesn't wrap still ends at the width it is given, which
        // its rows don't record.
        inputs.wrap && self.wrap_width == width && self.line_height == line_height && self.align == align && (Rc::ptr_eq(&self.inputs, inputs) || self.inputs == *inputs)
    }

    /// Whether these rows of whole text ([`Inputs::whole`]) were laid out
    /// without a width and fit `width` as they are.
    fn unwrapped_within(&self, width: Pixels) -> bool {
        self.inputs.whole && self.wrap_width.is_none() && self.size.width <= width
    }

    /// Whether these rows, laid out for the very same `inputs`, are what
    /// `width` would give.
    fn hold_at(&self, inputs: &Rc<Inputs>, width: Option<Pixels>, line_height: Pixels, align: TextAlign) -> bool {
        Rc::ptr_eq(&self.inputs, inputs) && (self.wrapped_for(inputs, width, line_height, align) || (self.line_height == line_height && self.align == align && width.is_some_and(|w| self.unwrapped_within(w))))
    }

    /// See [`ParagraphLayout::first_in_sight`].
    fn first_in_sight(&self, hidden: Pixels) -> Option<usize> {
        let row = (hidden / self.line_height + 0.5).max(0.0) as usize;
        self.starts.get(row.min(self.starts.len().checked_sub(1)?)).map(|s| s.0)
    }

    /// The row's left edge in window space (alignment applied).
    fn row_left(&self, row: usize, bounds: Bounds<Pixels>) -> Pixels {
        let w = self.lines.get(row).map_or(Pixels::ZERO, |l| l.width);
        match self.align {
            TextAlign::Left => bounds.origin.x,
            TextAlign::Center => bounds.origin.x + (bounds.size.width - w) / 2.0,
            TextAlign::Right => bounds.origin.x + bounds.size.width - w,
        }
    }

    /// The row's glyphs of paragraph text (not its mark or ellipsis),
    /// left to right.
    fn glyphs(&self, row: usize) -> Vec<GlyphSpan> {
        let (Some(line), Some(&(start, mark)), Some(&end)) = (self.lines.get(row), self.starts.get(row), self.ends.get(row)) else { return Vec::new() };
        let mut xs: Vec<(f32, usize)> = line.runs.iter().flat_map(|r| r.glyphs.iter()).map(|g| (f32::from(g.position.x), g.index)).collect();
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let width = f32::from(line.width);
        let mut out = Vec::with_capacity(xs.len());
        for (i, &(x0, ix)) in xs.iter().enumerate() {
            let x1 = xs.get(i + 1).map_or(width, |n| n.0);
            if ix < mark || ix - mark >= end - start {
                continue;
            }
            out.push(GlyphSpan { index: start + ix - mark, x0, x1 });
        }
        out
    }

    /// The row a caret at byte `index` sits on.
    fn row_of(&self, index: usize) -> usize {
        let count = self.lines.len().min(self.starts.len()).min(self.ends.len());
        let last = count.saturating_sub(1);
        // The spaces a row breaks at follow it, up to the next row's word.
        let text = self.inputs.text.as_ref();
        let follows = |r: usize| index <= self.ends[r] || text.get(self.ends[r]..index).is_some_and(|gap| gap.chars().all(|c| c != '\n' && c.is_whitespace()));
        (0..count).find(|&r| (r == last || index < self.starts[r + 1].0) && follows(r)).unwrap_or(last)
    }

    /// Whether the character at byte `index` reads right to left. A space or
    /// a sign reads the way it is drawn: `glyphs` (its row, left to right)
    /// has the character before or after it on one of its sides. One that
    /// touches neither reads like the paragraph.
    fn reads_rtl(&self, glyphs: &[GlyphSpan], index: usize) -> bool {
        let Some(c) = self.inputs.text.get(index..).and_then(|s| s.chars().next()) else { return false };
        if c.is_alphanumeric() || super::is_rtl_char(c) {
            return super::is_rtl_char(c);
        }
        let (Some(first), Some(last)) = (glyphs.iter().position(|g| g.index == index), glyphs.iter().rposition(|g| g.index == index)) else { return self.inputs.rtl };
        let left = first.checked_sub(1).map(|i| glyphs[i].index);
        let right = glyphs.get(last + 1).map(|g| g.index);
        let before = glyphs.iter().map(|g| g.index).filter(|&i| i < index).max();
        let after = glyphs.iter().map(|g| g.index).filter(|&i| i > index).min();
        let touches = |a: Option<usize>, b: Option<usize>| a.is_some() && a == b;
        if touches(left, before) || touches(right, after) {
            false
        } else {
            touches(right, before) || touches(left, after) || self.inputs.rtl
        }
    }

    /// The window x of a caret before byte `index` on `row`.
    fn caret_x(&self, row: usize, index: usize, bounds: Bounds<Pixels>) -> Pixels {
        let left = self.row_left(row, bounds);
        let text = self.inputs.text.as_ref();
        // IME callbacks can query caret bounds right after text mutates and
        // before the next prepaint updates `self.inputs.text`.
        let index = crate::text_field::floor_boundary(text, index);
        let glyphs = self.glyphs(row);
        let at = |i: usize| glyphs.iter().filter(|g| g.index == i).copied().reduce(|a, b| GlyphSpan { index: a.index, x0: a.x0.min(b.x0), x1: a.x1.max(b.x1) });
        let rtl_at = |i: usize| self.reads_rtl(&glyphs, i);
        // The leading edge of the character after the caret…
        if let Some(g) = at(index) {
            return left + px(if rtl_at(index) { g.x1 } else { g.x0 });
        }
        // …else the trailing edge of the last one drawn before it: letters
        // drawn as one, and the spaces a row breaks at, have no place of
        // their own.
        let prev = glyphs.iter().map(|g| g.index).filter(|&i| i < index).max();
        if let Some((p, g)) = prev.and_then(|p| at(p).map(|g| (p, g))) {
            return left + px(if rtl_at(p) { g.x0 } else { g.x1 });
        }
        // An empty row: its start edge.
        let w = self.lines.get(row).map_or(Pixels::ZERO, |l| l.width);
        if self.inputs.rtl { left + w } else { left }
    }

    /// How far the only row moves from its place in `bounds` so the caret at
    /// `caret` is in sight: as little as it can from `shift`, never past the
    /// row's ends. Without a caret, or with room for all of it: not at all.
    fn shift_to(&self, caret: Option<usize>, shift: Pixels, bounds: Bounds<Pixels>) -> Pixels {
        /// Room for the caret itself at the field's edges.
        const EDGE: Pixels = px(2.0);
        let width = self.lines.first().map_or(Pixels::ZERO, |line| line.width);
        let Some(caret) = caret.filter(|_| width > bounds.size.width) else {
            return Pixels::ZERO;
        };
        let (left, x) = (self.row_left(0, bounds), self.caret_x(0, caret, bounds));
        let least = (bounds.right() - EDGE - (left + width)).min(Pixels::ZERO);
        let most = if left < bounds.left() { bounds.left() + EDGE - left } else { Pixels::ZERO };
        shift.max(bounds.left() + EDGE - x).min(bounds.right() - EDGE - x).max(least).min(most)
    }

    /// The char boundary nearest to `pos` (rows painted in `bounds`).
    fn caret_index_at(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> usize {
        let last = self.lines.len().saturating_sub(1);
        let row = (((pos.y - bounds.origin.y) / self.line_height).floor().max(0.0) as usize).min(last);
        let (start, end) = (self.starts.get(row).map_or(0, |s| s.0), self.ends.get(row).copied().unwrap_or(0));
        let x = f32::from(pos.x - self.row_left(row, bounds));
        let text = self.inputs.text.as_ref();
        let glyphs = self.glyphs(row);
        let (Some(first), Some(last_g)) = (glyphs.first(), glyphs.last()) else { return start };
        // Past the row's left / right edge: its start or end by direction.
        let (left_end, right_end) = if self.inputs.rtl { (end, start) } else { (start, end) };
        // Beside the box as well, where spaces may hang out of sight.
        let wrap = self.inputs.wrap;
        if x < first.x0 || (wrap && pos.x < bounds.left()) {
            return left_end;
        }
        if x >= last_g.x1 || (wrap && pos.x >= bounds.right()) {
            return right_end;
        }
        let Some(g) = glyphs.iter().find(|g| x >= g.x0 && x < g.x1) else { return right_end };
        let c = text.get(g.index..).and_then(|s| s.chars().next()).unwrap_or(' ');
        let after = x > (g.x0 + g.x1) / 2.0;
        if after != self.reads_rtl(&glyphs, g.index) { g.index + c.len_utf8() } else { g.index }
    }

    /// Selection rectangles for `range` (window space).
    fn selection_rects(&self, bounds: Option<Bounds<Pixels>>, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let Some(bounds) = bounds else { return Vec::new() };
        let mut out = Vec::new();
        for row in 0..self.lines.len() {
            let left = self.row_left(row, bounds);
            let sel = self.glyphs(row).into_iter().filter(|g| range.contains(&g.index));
            let span = sel.fold(None::<(f32, f32)>, |acc, g| Some(acc.map_or((g.x0, g.x1), |(a, b)| (a.min(g.x0), b.max(g.x1)))));
            if let Some((a, b)) = span {
                out.push(Bounds::new(point(left + px(a), bounds.origin.y + self.line_height * row as f32), gpui::size(px(b - a), self.line_height)));
            }
        }
        out
    }

    /// The paragraph byte index of the glyph under `pos` (rows painted in
    /// `bounds`), whatever order the row's glyphs are stored in.
    fn index_at(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<usize> {
        let row = ((pos.y - bounds.origin.y) / self.line_height).floor();
        if row < 0.0 {
            return None;
        }
        let row = row as usize;
        let line = self.lines.get(row)?;
        let (start, mark) = *self.starts.get(row)?;
        let left = match self.align {
            TextAlign::Left => bounds.origin.x,
            TextAlign::Center => bounds.origin.x + (bounds.size.width - line.width) / 2.0,
            TextAlign::Right => bounds.origin.x + bounds.size.width - line.width,
        };
        let x = pos.x - left;
        if x < Pixels::ZERO || x >= line.width {
            return None;
        }
        let glyph = line.runs.iter().flat_map(|r| r.glyphs.iter()).filter(|g| g.position.x <= x).max_by(|a, b| f32::from(a.position.x).total_cmp(&f32::from(b.position.x)))?;
        Some((start + glyph.index).saturating_sub(mark))
    }
}

/// Whether rows wrapped at `wrapped` (`None`: unbounded), the widest of
/// them `widest` px, are the ones a box `room` px wide gets. Wrapping them
/// again in a box made to measure, but snapped a little narrower by a
/// fractional display scale, would drop the last word to a row of its own.
fn rows_still_fit(wrapped: Option<f32>, widest: f32, room: f32) -> bool {
    match wrapped {
        Some(w) if (w - room).abs() <= REWRAP_EPSILON_PX => true,
        Some(w) if w < room => false,
        _ => widest <= room + SNAP_PX,
    }
}

/// The alignment a paragraph paints with: text aligned to the UI's reading
/// start goes to the *paragraph's* start (an Arabic body in an English UI
/// hugs the right); centered and end-aligned text stays as asked. Text that
/// reads left to right in a right-to-left UI leaves the reading start only
/// with `own_side`: a plain English text stays there, so one with an Arabic
/// word or sign in it does too.
fn paragraph_align(inherited: TextAlign, ui_rtl: bool, paragraph_rtl: bool, own_side: bool) -> TextAlign {
    let ui_start = if ui_rtl { TextAlign::Right } else { TextAlign::Left };
    if inherited != ui_start {
        return inherited;
    }
    if paragraph_rtl || (ui_rtl && !own_side) { TextAlign::Right } else { TextAlign::Left }
}

/// Text runs for `text` in `style` with `highlights` applied (as
/// `StyledText::with_highlights` computes them).
fn runs(text: &str, style: &TextStyle, highlights: Vec<(Range<usize>, HighlightStyle)>) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut ix = 0;
    for (range, highlight) in highlights {
        if range.start < ix || range.end > text.len() || range.is_empty() {
            continue;
        }
        if ix < range.start {
            out.push(style.to_run(range.start - ix));
        }
        out.push(style.clone().highlight(highlight).to_run(range.len()));
        ix = range.end;
    }
    if ix < text.len() || out.is_empty() {
        out.push(style.to_run(text.len() - ix));
    }
    out
}

/// `runs` with the font family of each `families` range replaced (runs are
/// split at the ranges' edges).
fn with_families(runs: Vec<TextRun>, families: &[(Range<usize>, SharedString)]) -> Vec<TextRun> {
    if families.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + families.len() * 2);
    let mut start = 0;
    for run in runs {
        let end = start + run.len;
        // Cut points inside this run.
        let mut cuts: SmallVec<[usize; 4]> = families.iter().flat_map(|(r, _)| [r.start, r.end]).filter(|&c| c > start && c < end).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut from = start;
        for to in cuts.into_iter().chain([end]) {
            let mut piece = TextRun { len: to - from, ..run.clone() };
            if let Some((_, family)) = families.iter().find(|(r, _)| r.start <= from && to <= r.end) {
                piece.font.family = family.clone();
            }
            out.push(piece);
            from = to;
        }
        start = end;
    }
    out
}

/// The runs covering `range` of the text, clipped to it.
fn slice_runs(runs: &[TextRun], range: Range<usize>) -> SmallVec<[TextRun; 4]> {
    let mut out = SmallVec::new();
    let mut start = 0;
    for run in runs {
        let end = start + run.len;
        let (a, b) = (start.max(range.start), end.min(range.end));
        if a < b {
            out.push(TextRun { len: b - a, ..run.clone() });
        }
        start = end;
        if start >= range.end {
            break;
        }
    }
    if out.is_empty()
        && let Some(last) = runs.iter().rev().find(|r| r.len > 0).or(runs.last())
    {
        out.push(TextRun { len: range.len(), ..last.clone() });
    }
    out
}

/// Wraps and shapes `inputs` at `width` (`None`: unbounded).
fn layout_rows(inputs: &Rc<Inputs>, width: Option<Pixels>, line_height: Pixels, align: TextAlign, ts: &gpui::WindowTextSystem) -> Rows {
    let text = inputs.text.as_ref();
    let font_size = inputs.font_size;
    let wrap_width = if inputs.wrap { width } else { None };
    let stops = (inputs.whole && wrap_width.is_some()).then(|| Stops::new(&ts.layout_line(text, font_size, &inputs.runs, None)));
    let mut measure = |r: Range<usize>| -> f32 {
        if r.is_empty() {
            return 0.0;
        }
        // Inside a word, letters move closer to their neighbours: a piece of
        // one is as wide as it is on its own.
        if let Some(stops) = stops.as_ref().filter(|_| beside_space(text, r.start) && beside_space(text, r.end)) {
            return stops.x(r.end) - stops.x(r.start);
        }
        f32::from(ts.layout_line(&text[r.clone()], font_size, &slice_runs(&inputs.runs, r), None).width)
    };
    let mut ranges = break_rows_past(text, wrap_width.map(f32::from), inputs.max_lines.filter(|&m| m > 0), &mut measure);
    let mut clipped_last = false;
    if let Some(max) = inputs.max_lines.filter(|&m| m > 0)
        && ranges.len() > max
    {
        ranges.truncate(max);
        clipped_last = true;
    }
    let limit = width.map(f32::from);
    let mut lines = Vec::with_capacity(ranges.len());
    let mut starts = Vec::with_capacity(ranges.len());
    let mut ends = Vec::with_capacity(ranges.len());
    let mut widest = Pixels::ZERO;
    let last = ranges.len().saturating_sub(1);
    for (i, range) in ranges.into_iter().enumerate() {
        let overflows = limit.is_some_and(|l| measure(range.clone()) > l + REWRAP_EPSILON_PX);
        let ellipsis = inputs.ellipsize && i == last && (clipped_last || overflows);
        let (body, suffix) = if ellipsis {
            let room = limit.map_or(f32::INFINITY, |l| l - measure_str(ts, ELLIPSIS, &inputs.runs, range.end, font_size));
            (fit_prefix(text, range.clone(), room, &mut measure), ELLIPSIS)
        } else {
            (if inputs.keep_spaces { range.start..line_spaces_end(text, range.end) } else { range.clone() }, "")
        };
        let hung = body.end > range.end && wrap_width.is_some();
        starts.push((body.start, row_mark(&text[body.clone()], inputs.rtl).map_or(0, char::len_utf8)));
        ends.push(body.end);
        let line = shape_row(ts, inputs, body, suffix);
        // Spaces that hang past the last word of a wrapped row ask for no room.
        widest = widest.max(if hung { line.width.min(px(measure(range))) } else { line.width });
        lines.push(line);
    }
    let size = Size { width: widest.ceil(), height: line_height * lines.len().max(1) as f32 };
    Rows { inputs: inputs.clone(), wrap_width, lines, starts, ends, line_height, align, size, fonts: ts.fonts_generation() }
}

/// Where the spaces after a row's last word (it ends at `end`) stop, when
/// nothing else follows on that line; `end` itself when a word does.
fn line_spaces_end(text: &str, end: usize) -> usize {
    let rest = &text[end..];
    match rest.char_indices().find(|&(_, c)| c == '\n' || !c.is_whitespace()) {
        Some((spaces, '\n')) => end + spaces,
        Some(_) => end,
        None => text.len(),
    }
}

/// Whether byte `at` of `text` is one of its ends or has a space beside it.
fn beside_space(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(char::is_whitespace) || text[at..].chars().next().is_none_or(char::is_whitespace)
}

/// Where the characters of a left-to-right line stand in it.
struct Stops {
    /// Byte index and left edge of each glyph, in reading order.
    glyphs: Vec<(usize, f32)>,
    width: f32,
}

impl Stops {
    fn new(line: &gpui::LineLayout) -> Self {
        let mut glyphs = Vec::with_capacity(line.runs.iter().map(|r| r.glyphs.len()).sum());
        glyphs.extend(line.runs.iter().flat_map(|r| &r.glyphs).map(|g| (g.index, f32::from(g.position.x))));
        Self { glyphs, width: f32::from(line.width) }
    }

    /// The left edge of the character at byte `index`, or the line's end.
    fn x(&self, index: usize) -> f32 {
        self.glyphs.get(self.glyphs.partition_point(|g| g.0 < index)).map_or(self.width, |g| g.1)
    }
}

/// Width of `s` styled like the text at byte `at`.
fn measure_str(ts: &gpui::WindowTextSystem, s: &str, runs: &[TextRun], at: usize, font_size: Pixels) -> f32 {
    let style = run_at(runs, at);
    f32::from(ts.layout_line(s, font_size, &[TextRun { len: s.len(), ..style }], None).width)
}

/// The run style at byte `at` (the last run past the end).
fn run_at(runs: &[TextRun], at: usize) -> TextRun {
    let mut start = 0;
    for run in runs {
        if at < start + run.len {
            return run.clone();
        }
        start += run.len;
    }
    runs.last().cloned().expect("a paragraph has at least one run")
}

/// Trailing characters a cut row drops before its ellipsis: spaces and
/// the separators that would sit oddly against it (`word,…`).
fn cut_trim(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | ':' | '.' | '،' | '؛' | '-' | '–' | '—')
}

/// The longest prefix of `range` whose width fits `room`, for a row that
/// ends in an ellipsis: it ends after a whole word (never inside one);
/// only a single word wider than the room is cut, and then between
/// graphemes (a letter keeps its marks: tashkeel never loses its letter).
/// Trailing spaces and separators are dropped.
fn fit_prefix(text: &str, range: Range<usize>, room: f32, measure: &mut impl FnMut(Range<usize>) -> f32) -> Range<usize> {
    let row = &text[range.clone()];
    // Word ends: before each space that follows a word, then the row's end.
    let mut words: Vec<usize> = Vec::new();
    let mut prev_space = true;
    for (i, c) in row.char_indices() {
        let space = c == ' ' || c == '\t';
        if space && !prev_space {
            words.push(range.start + i);
        }
        prev_space = space;
    }
    words.push(range.end);
    let n = words.partition_point(|&end| measure(range.start..end) <= room);
    let end = if n > 0 {
        words[n - 1]
    } else {
        // The first word alone is wider than the room: whole graphemes.
        let first = words[0];
        let ends: Vec<usize> = text[range.start..first].grapheme_indices(true).skip(1).map(|(i, _)| range.start + i).chain([first]).collect();
        let n = ends.partition_point(|&end| measure(range.start..end) <= room);
        if n == 0 { range.start } else { ends[n - 1] }
    };
    range.start..range.start + text[range.start..end].trim_end_matches(cut_trim).len()
}

/// Shapes `body` (+ `suffix`) as one row, opening it with a direction mark
/// when its first letter reads the other way than the paragraph.
fn shape_row(ts: &gpui::WindowTextSystem, inputs: &Inputs, body: Range<usize>, suffix: &str) -> ShapedLine {
    let row = &inputs.text[body.clone()];
    let mark = row_mark(row, inputs.rtl);
    if mark.is_none() && suffix.is_empty() && body == (0..inputs.text.len()) && !row.is_empty() {
        return ts.shape_line(inputs.text.clone(), inputs.font_size, &inputs.runs, None);
    }
    let mut runs = slice_runs(&inputs.runs, body.clone());
    let mut s = String::with_capacity(row.len() + suffix.len() + RLM.len_utf8());
    if let Some(m) = mark {
        s.push(m);
        if let Some(first) = runs.first_mut() {
            first.len += m.len_utf8();
        }
    }
    s.push_str(row);
    if !suffix.is_empty() {
        s.push_str(suffix);
        match runs.last_mut() {
            Some(r) => r.len += suffix.len(),
            None => runs.push(TextRun { len: suffix.len(), ..run_at(&inputs.runs, body.end) }),
        }
    }
    // A row that is only the mark still needs a run covering it.
    let total: usize = runs.iter().map(|r| r.len).sum();
    if total < s.len() {
        match runs.last_mut() {
            Some(r) => r.len += s.len() - total,
            None => runs.push(TextRun { len: s.len(), ..run_at(&inputs.runs, body.start) }),
        }
    }
    ts.shape_line(s.into(), inputs.font_size, &runs, None)
}

/// The direction mark a row needs: RLM when a right-to-left paragraph's row
/// starts with a left-to-right letter (or has no letter), LRM for the
/// reverse; `None` when the row already starts in the paragraph's direction.
fn row_mark(row: &str, paragraph_rtl: bool) -> Option<char> {
    let first = row.chars().find(|c| c.is_alphabetic()).map(super::is_rtl_char);
    match (paragraph_rtl, first) {
        (true, Some(true)) | (false, Some(false) | None) => None,
        (true, _) => Some(RLM),
        (false, Some(true)) => Some(LRM),
    }
}

/// Byte ranges of the rows `text` wraps into at `max_width` (`None`: only
/// at newlines), stopping once there are more than `limit`: a one-line row
/// of a list measures the words it shows, not a whole hadith. Rows break
/// after spaces, which stay at the end of the row they follow (and out of
/// its range); a word wider than a row is split between characters.
/// `measure` is the width of a byte range.
fn break_rows_past(text: &str, max_width: Option<f32>, limit: Option<usize>, measure: &mut impl FnMut(Range<usize>) -> f32) -> Vec<Range<usize>> {
    let enough = |rows: &Vec<Range<usize>>| limit.is_some_and(|l| rows.len() > l);
    let mut rows = Vec::new();
    let mut line_start = 0;
    for line in text.split('\n') {
        if enough(&rows) {
            break;
        }
        let start = line_start;
        line_start += line.len() + 1;
        let line_end = start + line.trim_end().len();
        let Some(max) = max_width else {
            rows.push(start..line_end);
            continue;
        };
        let words = words(line, start);
        if words.is_empty() {
            rows.push(start..start);
            continue;
        }
        let mut row_start = start;
        let mut row_end: Option<usize> = None;
        // Width of the row's words before the current one, with their spaces.
        let mut acc = 0.0;
        let mut i = 0;
        while i < words.len() && !enough(&rows) {
            let w = &words[i];
            let from = if row_end.is_none() { row_start } else { w.start };
            let word_w = measure(from..w.end);
            if acc + word_w <= max {
                acc += measure(from..w.spaces_end);
                row_end = Some(w.end);
                i += 1;
                continue;
            }
            // Words measured alone can add up to more than the row they make
            // together, and an element as wide as its own text has no room
            // for that: the row's real width decides.
            if row_end.is_some() && measure(row_start..w.end) <= max {
                acc = measure(row_start..w.spaces_end);
                row_end = Some(w.end);
                i += 1;
                continue;
            }
            if let Some(end) = row_end {
                rows.push(row_start..end);
                row_start = w.start;
                row_end = None;
                acc = 0.0;
                continue;
            }
            // A word wider than a whole row: split it after a no-break space
            // when it has one, else between characters.
            let piece = fit_chars(text, from..w.end, max, measure);
            let piece = if piece < w.end { text[from..piece].rfind(NBSP).map_or(piece, |at| from + at + NBSP.len_utf8()) } else { piece };
            rows.push(from..piece);
            row_start = piece;
            if piece >= w.end {
                row_start = w.spaces_end;
                i += 1;
            }
        }
        if let Some(end) = row_end {
            rows.push(row_start..end);
        }
    }
    rows
}

/// One word of a line: `start..end`, then its spaces up to `spaces_end`.
struct Word {
    start: usize,
    end: usize,
    spaces_end: usize,
}

fn words(line: &str, offset: usize) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut in_word = false;
    for (i, c) in line.char_indices() {
        let space = (c == ' ' || c == '\t') && !(in_word && super::breaks::held(line, i));
        match (space, in_word) {
            (false, false) => {
                in_word = true;
                out.push(Word { start: offset + i, end: offset + line.len(), spaces_end: offset + line.len() });
            }
            (true, true) => {
                in_word = false;
                if let Some(w) = out.last_mut() {
                    w.end = offset + i;
                }
            }
            _ => {}
        }
        if !space && let Some(w) = out.last_mut() {
            w.end = offset + i + c.len_utf8();
        }
    }
    for i in 0..out.len() {
        out[i].spaces_end = out.get(i + 1).map_or(offset + line.len(), |n| n.start);
    }
    out
}

/// Where a word from `range.start` on that is wider than `max` breaks
/// ([`super::breaks`]).
fn fit_chars(text: &str, range: Range<usize>, max: f32, measure: &mut impl FnMut(Range<usize>) -> f32) -> usize {
    range.start + super::breaks::row_end(&text[range.clone()], |end| measure(range.start..range.start + end) <= max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn break_rows(text: &str, max_width: Option<f32>, measure: &mut impl FnMut(Range<usize>) -> f32) -> Vec<Range<usize>> {
        break_rows_past(text, max_width, None, measure)
    }

    #[test]
    fn a_marked_path_keeps_its_highlight() {
        let bold = HighlightStyle { font_weight: Some(gpui::FontWeight::BOLD), ..Default::default() };
        let text = "في ~/.config/ ثم";
        let word = text.find("ثم").unwrap();
        let (marked, styles) = mark_latin(text.into(), vec![(word..text.len(), bold)]);
        assert_eq!(marked.as_ref(), "في \u{200e}~/.config/\u{200e} ثم");
        assert_eq!(&marked[styles[0].0.clone()], "ثم");
        // A left-to-right sentence with an Arabic name in it is left alone.
        assert_eq!(mark_latin("in ~/.config: المندرة".into(), Vec::new()).0.as_ref(), "in ~/.config: المندرة");
    }

    /// Rows lined up at the right or in the middle end at their last word:
    /// the space they break at isn't counted, whatever the direction.
    #[test]
    fn rows_that_line_up_at_the_end_leave_their_space_out() {
        for align in [TextAlign::Right, TextAlign::Center] {
            assert!(needs_own_rows("Run it", align, WhiteSpace::Normal));
            assert!(!needs_own_rows("Run it", align, WhiteSpace::Nowrap), "one row has no such space");
            assert!(!needs_own_rows("100%", align, WhiteSpace::Normal));
        }
        assert!(!needs_own_rows("Run it", TextAlign::Left, WhiteSpace::Normal), "text at the left stays GPUI's");
        for text in ["Run it for the lines that start it", "شغّل الأمر لعرض الأسطر"] {
            let rows = break_rows(text, Some(12.0), &mut chars(text));
            assert!(rows.len() > 1 && rows.iter().all(|r| !text[r.clone()].ends_with(' ')), "{rows:?}");
        }
    }

    /// A command in a sentence keeps to one row when it fits on one.
    #[test]
    fn a_command_in_a_sentence_stays_on_one_row() {
        let shown = |text: &str| hold_commands(text.to_string().into(), Vec::new()).0.to_string();
        let command = "mandara setup --compositor jay";
        let held = command.replace(' ', "\u{a0}");
        for (before, after) in [
            ("شغّل «", "» لعرض الأسطر"),
            ("برای دیدن خط‌ها «", "» را اجرا کنید."),
            ("سطریں دیکھنے کے لیے “", "” چلائیں"),
            ("Run “", "” for the lines"),
            ("Lancez «\u{a0}", "\u{a0}» pour les lignes"),
            ("运行“", "”可查看"),
            ("Exécutez `", "` pour la réparer"),
            ("Add them later with: ", ""),
        ] {
            assert_eq!(shown(&format!("{before}{command}{after}")), format!("{before}{held}{after}"));
        }
        // Without quotes a command ends where the sentence goes on.
        assert_eq!(shown("run mandara setup and wait"), "run mandara\u{a0}setup and wait");
        assert_eq!(shown("mandara setup --restore latest."), "mandara\u{a0}setup\u{a0}--restore\u{a0}latest.");
        // Nothing else is touched.
        for text in ["Welcome to Mandara Shell", "add “mandara &” to autostart", "a mandara", "شغّل المندرة"] {
            assert_eq!(shown(text), text.replace("mandara &", "mandara\u{a0}&"));
        }
        // A styled range after a command moves along with its text.
        let bold = HighlightStyle { font_weight: Some(gpui::FontWeight::BOLD), ..Default::default() };
        let text = format!("شغّل «{command}» ثم");
        let word = text.find("ثم").unwrap();
        let (kept, styles) = hold_commands(text.clone().into(), vec![(word..text.len(), bold)]);
        assert_eq!(&kept[styles[0].0.clone()], "ثم");

        // The row before it ends early; a row too narrow for the command
        // breaks it at a space, not inside a word.
        let text = shown("شغّل «mandara setup --compositor jay» الآن");
        assert_eq!(rows(&text, Some(34.0)), ["شغّل", &format!("«{held}»"), "الآن"]);
        assert_eq!(rows(&held, Some(15.0)), ["mandara\u{a0}setup\u{a0}", "--compositor\u{a0}", "jay"]);
    }

    fn chars(text: &str) -> impl FnMut(Range<usize>) -> f32 + '_ {
        move |r| text[r].chars().count() as f32
    }

    #[test]
    fn a_row_never_starts_with_a_pause_sign() {
        assert_eq!(rows("كتب ۗ وفي", Some(5.0)), ["كتب ۗ", "وفي"]);
        assert_eq!(rows("ان كتب ۗ وفي", Some(6.0)), ["ان", "كتب ۗ", "وفي"]);
        assert_eq!(rows("قال \" نعم \" . ثم", Some(9.0)), ["قال", "\" نعم \" .", "ثم"]);
    }

    /// The text's own direction decides, never the interface's: Muslim 1807a
    /// with the marks its dataset has, in an English and an Arabic interface.
    #[test]
    fn scripture_breaks_alike_in_every_interface() {
        let text = "مِنَ النَّاسِ قَالَ \u{200F}\"\u{200F} بَايِعْ يَا سَلَمَةُ \u{200F}\"\u{200F} \u{200F}.\u{200F} قَالَ قُلْتُ قَدْ بَايَعْتُكَ \u{200F}-\u{200F} قَالَ \u{200F}-\u{200F} فَرَآنِي";
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Ar] {
            let _interface = mandara_i18n::scoped(Some(lang));
            for width in 24..90 {
                let shown = rows(text, Some(width as f32));
                for row in &shown {
                    let bare: String = row.chars().filter(|c| !matches!(c, '\u{200E}' | '\u{200F}')).collect();
                    assert!(!bare.starts_with("\" .") && !bare.starts_with('.'), "{lang:?} {width}: {bare}");
                    assert!(!bare.starts_with("- فَرَآنِي") && !bare.ends_with('-') || bare.ends_with("قَالَ -"), "{lang:?} {width}: {bare}");
                }
            }
        }
    }

    /// Muslim 1807a as the reader lays it out: the real shaper, font and
    /// widths, not a count of characters.
    #[test]
    fn the_real_shaper_starts_no_row_with_a_closing_mark() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        let catalog = mandara_services::jannah::catalog::catalog();
        let text = catalog.get(catalog.find("muslim-1807a").unwrap()).unwrap().arabic;
        let mut shown = Vec::new();
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Ar] {
            let _interface = mandara_i18n::scoped(Some(lang));
            let mut all = Vec::new();
            for size in [17.0, 21.0, 26.0] {
                for width in (240..760).step_by(20) {
                    let rows = layout_rows(&inputs(text, size), Some(px(width as f32)), px(size * 2.0), TextAlign::Left, &ts);
                    assert!(rows.lines.len() > 10 && rows.size.width <= px(width as f32 + 1.0), "{size} {width}");
                    for ((start, _), end) in rows.starts.iter().zip(&rows.ends) {
                        let row: String = text[*start..*end].chars().filter(|c| !matches!(c, '\u{200E}' | '\u{200F}')).collect();
                        assert!(!row.starts_with("\" .") && !row.starts_with(['.', '،', '؛', '؟']), "{lang:?} {size} px in {width}: {row}");
                        all.push((*start, *end));
                    }
                }
            }
            shown.push(all);
        }
        assert_eq!(shown[0], shown[1], "the interface's language moves no break");
    }

    /// The bundled hadith, at every width of a panel or a narrow card.
    #[test]
    fn no_row_of_the_collection_starts_with_what_closes_the_one_before() {
        let catalog = mandara_services::jannah::catalog::catalog();
        let bare = |s: &str| s.chars().filter(|c| !matches!(c, '\u{200E}' | '\u{200F}')).collect::<String>();
        let dashes = |s: &str| bare(s).split_whitespace().filter(|w| matches!(*w, "-" | "–" | "ـ")).count();
        let mut met = 0;
        for text in catalog.hadith_ids().filter_map(|id| catalog.get(id)).map(|i| i.arabic) {
            let paired = dashes(text).is_multiple_of(2);
            for width in [48.0, 61.0, 74.0, 97.0] {
                for r in break_rows(text, Some(width), &mut chars(text)) {
                    let row = bare(&text[r.clone()]);
                    assert!(!row.starts_with(['.', '،', '؛', '؟']) && !row.starts_with("\" ."), "{width}: {row}");
                    let first = row.split_whitespace().next().unwrap_or_default();
                    if paired && matches!(first, "-" | "–" | "ـ") {
                        met += 1;
                        assert!(dashes(&text[..r.start]).is_multiple_of(2), "{width}: a closing dash starts {row}");
                    }
                }
            }
        }
        assert!(met > 0, "the collection has phrases between dashes");
    }

    fn rows(text: &str, max: Option<f32>) -> Vec<&str> {
        break_rows(text, max, &mut chars(text)).into_iter().map(|r| &text[r]).collect()
    }

    fn inputs(text: &str, size: f32) -> Rc<Inputs> {
        let style = TextStyle::default();
        Rc::new(Inputs { runs: vec![style.to_run(text.len())], text: SharedString::from(text.to_string()), font_size: px(size), rtl: super::super::text_is_rtl(text), wrap: true, max_lines: None, ellipsize: false, whole: false, keep_spaces: false })
    }

    /// The rows of `text` in an editor `width` wide (`None`: on one line that
    /// scrolls), at the side its paragraph starts from.
    fn edited(ts: &gpui::WindowTextSystem, text: &str, width: Option<f32>) -> (ParagraphLayout, Bounds<Pixels>) {
        let plain = inputs(text, 14.0);
        let inputs = Rc::new(Inputs { runs: plain.runs.clone(), text: plain.text.clone(), wrap: width.is_some(), keep_spaces: true, ..*plain });
        let align = if inputs.rtl { TextAlign::Right } else { TextAlign::Left };
        let rows = layout_rows(&inputs, width.map(px), px(20.0), align, ts);
        let bounds = Bounds::new(point(px(10.0), px(20.0)), gpui::size(px(width.unwrap_or(400.0)), rows.size.height));
        (ParagraphLayout { rows: Rc::new(RefCell::new(Some(Rc::new(rows)))), bounds: Rc::new(Cell::new(Some(bounds))), shift: Rc::default() }, bounds)
    }

    /// Every character moves the caret on in reading order, a space at the
    /// end of a line or between two words as much as a letter.
    #[test]
    fn the_caret_moves_on_after_every_space() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        for text in ["amen", "amen ", "two words  ", "مرحبا ", "مرحبا بك  ", "مرحبا، بك. ", "\u{200F}مرحبا بك "] {
            for width in [None, Some(300.0)] {
                let (layout, bounds) = edited(&ts, text, width);
                let rtl = super::super::text_is_rtl(text);
                let stops: Vec<f32> = text.char_indices().map(|(i, _)| i).chain([text.len()]).filter(|&i| i == 0 || !text[..i].ends_with('\u{200F}')).map(|i| f32::from(layout.caret_bounds(i, px(2.0)).unwrap().center().x)).collect();
                let on = |a: f32, b: f32| if rtl { b < a - 1.0 } else { b > a + 1.0 };
                assert!(stops.windows(2).all(|w| on(w[0], w[1])), "{text:?} in {width:?}: {stops:?}");
                let start = f32::from(if rtl { bounds.right() } else { bounds.left() });
                assert!((stops[0] - start).abs() < 1.0, "{text:?} starts at {start}: {stops:?}");
                // A click past the end stands after the spaces too, and a
                // selection covers them.
                let past = point(if rtl { bounds.left() } else { bounds.right() - px(1.0) }, bounds.top() + px(4.0));
                assert_eq!(layout.caret_index_at(past), Some(text.len()), "{text:?}");
                let selected = layout.selection_rects(0..text.len());
                assert!((f32::from(selected[0].size.width) - (stops[0] - stops[stops.len() - 1]).abs()).abs() < 1.0, "{text:?}: {selected:?}");
            }
        }
    }

    /// Spaces alone on a line, before a line break, and more of them than
    /// the box has room for: the caret stays on its row, in the box.
    #[test]
    fn spaces_move_the_caret_on_every_line_and_never_out_of_the_box() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        let at = |layout: &ParagraphLayout, i: usize| layout.caret_bounds(i, px(2.0)).unwrap().center();
        let (layout, bounds) = edited(&ts, "one \n   \ntwo", Some(300.0));
        assert!(at(&layout, 4).x > at(&layout, 3).x && at(&layout, 4).y == at(&layout, 3).y);
        assert!(at(&layout, 8).x > at(&layout, 5).x && at(&layout, 8).y == at(&layout, 5).y);
        assert_eq!(at(&layout, 9).x, bounds.left(), "the next line starts at the edge");
        for word in ["word", "مرحبا"] {
            let text = format!("{word}{}", " ".repeat(60));
            let (layout, bounds) = edited(&ts, &text, Some(80.0));
            assert_eq!(layout.rows.borrow().as_ref().unwrap().lines.len(), 1);
            assert!(layout.rows.borrow().as_ref().unwrap().size.width <= px(81.0), "the spaces ask for no room");
            for i in word.len()..=text.len() {
                let x = at(&layout, i).x;
                assert!(x >= bounds.left() && x <= bounds.right(), "{word} {i}: {x:?}");
            }
            assert_ne!(at(&layout, text.len()).x, at(&layout, 0).x, "{word}");
        }
    }

    /// The caret between a word and a space stands where the two touch,
    /// whichever way numbers and words beside them read.
    #[test]
    fn a_space_reads_as_it_is_drawn() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        for (text, word) in [("hello مرحبا 57", "مرحبا"), ("مرحبا hello 57", "hello"), ("hello world", "hello"), ("مرحبا بك", "مرحبا")] {
            let (layout, _) = edited(&ts, text, None);
            let start = text.find(word).unwrap();
            let end = start + word.len();
            let (word_box, space) = (layout.selection_rects(start..end)[0], layout.selection_rects(end..end + 1)[0]);
            let touch = if (word_box.left() - space.right()).abs() < px(0.5) { word_box.left() } else { word_box.right() };
            let caret = layout.caret_bounds(end, px(2.0)).unwrap().center().x;
            assert!((caret - touch).abs() < px(0.5), "{text:?}: {caret:?}, not {touch:?}");
        }
        // Two letters drawn as one leave the last without a place of its own.
        let (layout, bounds) = edited(&ts, "أهلا", None);
        let caret = layout.caret_bounds("أهلا".len(), px(2.0)).unwrap().center().x;
        assert!((caret - layout.selection_rects(0.."أهلا".len())[0].left()).abs() < px(0.5) && caret < bounds.right());
    }

    /// Spaces a row breaks at: the caret waits at the end of that row until
    /// the next word, and a line without text keeps its own row.
    #[test]
    fn the_caret_stays_on_the_row_its_spaces_follow() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        for (word, next) in [("aaaaa", "bbbbb"), ("مرحبا", "وسهلا")] {
            let (layout, bounds) = edited(&ts, &format!("{word}   {next}"), Some(50.0));
            let at = |i: usize| layout.caret_bounds(i, px(2.0)).unwrap().center();
            for i in 0..3 {
                assert_eq!(at(word.len() + i), at(word.len()), "{word} {i}");
            }
            assert_eq!(at(word.len()).y, bounds.top() + px(10.0));
            assert_eq!(at(word.len() + 3).y, bounds.top() + px(30.0), "{next} has a row of its own");
        }
        let (layout, bounds) = edited(&ts, "one\n\ntwo", Some(300.0));
        let row = |i: usize| f32::from(layout.caret_bounds(i, px(2.0)).unwrap().top() - bounds.top()) / 20.0;
        assert_eq!([row(3), row(4), row(5)], [0.0, 1.0, 2.0]);
    }

    /// A pointer beside the box means the row's own end, not a space hidden
    /// past the edge.
    #[test]
    fn a_drag_out_of_the_box_ends_at_the_end_of_the_row() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        for word in ["word", "مرحبا"] {
            let text = format!("{word}{}", " ".repeat(60));
            let (layout, bounds) = edited(&ts, &text, Some(80.0));
            let hit = |x: Pixels| layout.caret_index_at(point(x, bounds.top() + px(4.0))).unwrap();
            let sides = [hit(bounds.left() - px(10.0)), hit(bounds.right() + px(10.0))];
            assert_eq!(sides, if word == "word" { [0, text.len()] } else { [text.len(), 0] }, "{word}");
        }
    }

    #[test]
    fn spaces_after_a_row_are_counted_up_to_the_next_word_only() {
        assert_eq!(line_spaces_end("one  \ntwo", 3), 5);
        assert_eq!(line_spaces_end("one  ", 3), 5);
        assert_eq!(line_spaces_end("one  two", 3), 3);
        assert_eq!(line_spaces_end("one", 3), 3);
    }

    /// Text that is only read still ends at its last word.
    #[test]
    fn only_an_editor_keeps_the_spaces_at_the_end() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        let width = |text: &str| layout_rows(&inputs(text, 14.0), Some(px(300.0)), px(20.0), TextAlign::Right, &ts).size.width;
        assert_eq!(width("Up to date   "), width("Up to date"));
    }

    /// Cut from one shaped line, the rows are those of words measured one by
    /// one, at every width.
    #[test]
    fn a_text_shaped_whole_breaks_where_its_words_do() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        let ranges = |rows: &Rows| rows.starts.iter().map(|s| s.0).zip(rows.ends.iter().copied()).collect::<Vec<_>>();
        for text in ["Backups run every night at two and keep the last seven copies.", "Up to date", "To AWAY: 1,204 files (~/.config/mandara) — a-very-long-word-that-is-split"] {
            let words = inputs(text, 13.0);
            let whole = Rc::new(Inputs { runs: words.runs.clone(), text: words.text.clone(), font_size: words.font_size, whole: true, ..*words });
            let natural = layout_rows(&whole, None, px(18.0), TextAlign::Right, &ts);
            assert_eq!((natural.lines.len(), natural.unwrapped_within(natural.size.width)), (1, true));
            for width in (30..500).step_by(7).map(|w| px(w as f32)) {
                let rows = layout_rows(&whole, Some(width), px(18.0), TextAlign::Right, &ts);
                let old = layout_rows(&words, Some(width), px(18.0), TextAlign::Right, &ts);
                assert_eq!(ranges(&rows), ranges(&old), "{text} in {width:?}");
                assert_eq!(rows.size, old.size, "{text} in {width:?}");
                if natural.unwrapped_within(width) {
                    assert_eq!(ranges(&rows), ranges(&natural), "{text} in {width:?}");
                }
            }
        }
    }

    #[test]
    fn kept_rows_are_reused_only_for_the_very_same_text_and_look() {
        let (width, line) = (Some(px(300.0)), px(24.0));
        let one = inputs("one two", 14.0);
        let rows = Rows { inputs: one.clone(), wrap_width: width, lines: Vec::new(), starts: Vec::new(), ends: Vec::new(), line_height: line, align: TextAlign::Left, size: Size::default(), fonts: 4 };
        assert!(rows.wrapped_for(&one, width, line, TextAlign::Left));
        assert!(rows.wrapped_for(&inputs("one two", 14.0), width, line, TextAlign::Left), "a new render of the same words");
        assert!(!rows.wrapped_for(&inputs("one three", 14.0), width, line, TextAlign::Left), "other words");
        assert!(!rows.wrapped_for(&inputs("one two", 15.0), width, line, TextAlign::Left), "another size");
        assert!(!rows.wrapped_for(&one, Some(px(299.0)), line, TextAlign::Left), "another width");
        assert!(!rows.wrapped_for(&one, None, line, TextAlign::Left), "unbounded");
        assert!(!rows.wrapped_for(&one, width, px(25.0), TextAlign::Left), "another leading");
        assert!(!rows.wrapped_for(&one, width, line, TextAlign::Center), "another alignment");
        // A kept text is handed out again instead of copied (one too long
        // to be held in place).
        let long = "one two ".repeat(20);
        let one = inputs(&long, 14.0);
        let kept = Kept(Rc::new(RefCell::new(vec![Rc::new(Rows { inputs: one.clone(), ..rows })])));
        assert!(std::ptr::eq(kept.text(&long).as_ref().as_ptr(), one.text.as_ref().as_ptr()));
        assert_eq!(kept.text("one three").as_ref(), "one three");
        // Another font for Arabic: the same words are shaped again.
        forget_other_fonts(&mut kept.0.borrow_mut(), 4);
        assert_eq!(kept.0.borrow().len(), 1);
        forget_other_fonts(&mut kept.0.borrow_mut(), 5);
        assert!(kept.0.borrow().is_empty());
    }

    #[test]
    fn the_first_row_in_sight_is_the_one_shown_by_half() {
        let rows = Rows { inputs: inputs("one two three", 14.0), wrap_width: None, lines: Vec::new(), starts: vec![(0, 0), (4, 0), (8, 0)], ends: vec![3, 7, 13], line_height: px(20.0), align: TextAlign::Left, size: Size::default(), fonts: 0 };
        let at = |hidden: f32| rows.first_in_sight(px(hidden));
        assert_eq!([at(0.0), at(9.0), at(11.0), at(29.0), at(31.0), at(500.0)], [Some(0), Some(0), Some(4), Some(4), Some(8), Some(8)]);
        assert_eq!(Rows { starts: Vec::new(), ..rows }.first_in_sight(px(0.0)), None);
    }

    #[test]
    fn only_the_rows_in_sight_are_painted() {
        let mask = Bounds::new(point(px(0.0), px(100.0)), gpui::size(px(200.0), px(100.0)));
        // 50 rows of 20 px from y = 0: rows 5..10 fill the mask.
        assert_eq!(visible_rows(px(0.0), px(20.0), 50, mask), 4..11);
        // Scrolled: the paragraph starts above the mask.
        assert_eq!(visible_rows(px(-400.0), px(20.0), 50, mask), 24..31);
        // Wholly inside, wholly above and wholly below.
        assert_eq!(visible_rows(px(120.0), px(20.0), 3, mask), 0..3);
        assert!(visible_rows(px(-2000.0), px(20.0), 50, mask).is_empty());
        assert!(visible_rows(px(900.0), px(20.0), 50, mask).is_empty());
        assert_eq!(visible_rows(px(0.0), px(0.0), 7, mask), 0..7);
    }

    #[test]
    fn a_line_that_fits_is_never_broken() {
        // Each piece measured alone is a little wider than inside the line.
        let mut measure = |r: Range<usize>| r.len() as f32 + 0.4;
        assert_eq!(break_rows("aaa bbb 5", Some(9.5), &mut measure), std::slice::from_ref(&(0..9)));
        assert_eq!(break_rows("aaa bbb 5", Some(9.0), &mut measure), [0..7, 8..9]);
    }

    #[test]
    fn rows_that_fit_are_not_wrapped_again() {
        // Laid out in 600 px, 101 px wide, in a box snapped to 100.4 px.
        assert!(rows_still_fit(Some(600.0), 101.0, 100.4));
        assert!(rows_still_fit(None, 101.0, 101.0));
        assert!(rows_still_fit(Some(300.0), 290.0, 300.3));
        // Narrower than its widest row, or room for longer rows: wrap.
        assert!(!rows_still_fit(Some(600.0), 580.0, 300.0));
        assert!(!rows_still_fit(None, 580.0, 300.0));
        assert!(!rows_still_fit(Some(300.0), 290.0, 600.0));
    }

    #[test]
    fn a_row_that_fits_as_a_whole_is_not_broken() {
        // Words measured one by one add up to more than the shaped row.
        let text = "الأفضل: 0:06، 21 حركة";
        let mut measure = |r: Range<usize>| if r.is_empty() { 0.0 } else { text[r].chars().count() as f32 + 0.5 };
        let whole = measure(0..text.len());
        let kept: Vec<&str> = break_rows(text, Some(whole), &mut measure).into_iter().map(|r| &text[r]).collect();
        assert_eq!(kept, [text]);
        assert_eq!(break_rows(text, Some(whole - 1.0), &mut measure).len(), 2, "a narrower row still wraps");
    }

    #[test]
    fn arabic_wraps_between_words() {
        let text = "يطلب تطبيق صلاحيات المسؤول للمتابعة";
        assert_eq!(rows(text, Some(16.0)), ["يطلب تطبيق", "صلاحيات المسؤول", "للمتابعة"]);
        // No row ends up as a lone letter, and nothing overflows.
        for row in rows(text, Some(16.0)) {
            assert!(row.chars().count() > 1 && row.chars().count() <= 16, "{row:?}");
        }
    }

    #[test]
    fn a_clamped_text_measures_only_what_it_shows() {
        let text = "one two ".repeat(500);
        let measured = Cell::new(0usize);
        let mut m = |r: Range<usize>| {
            measured.set(measured.get() + 1);
            text[r].chars().count() as f32
        };
        let all = break_rows(&text, Some(20.0), &mut m);
        let whole = measured.replace(0);
        let mut m = |r: Range<usize>| {
            measured.set(measured.get() + 1);
            text[r].chars().count() as f32
        };
        let some = break_rows_past(&text, Some(20.0), Some(1), &mut m);
        assert_eq!(some[..2], all[..2], "the same rows, and one more to know it was cut");
        assert!(measured.get() * 50 < whole, "{} of {whole}", measured.get());
    }

    #[test]
    fn spaces_newlines_and_unbounded() {
        assert_eq!(rows("aa bb  cc", Some(5.0)), ["aa bb", "cc"]);
        assert_eq!(rows("aa\n\nbb cc", Some(5.0)), ["aa", "", "bb cc"]);
        assert_eq!(rows("aa bb cc", None), ["aa bb cc"]);
        assert_eq!(rows("one two\nthree", None), ["one two", "three"]);
        assert_eq!(rows("  indented word", Some(11.0)), ["  indented", "word"]);
    }

    #[test]
    fn long_words_split_between_characters() {
        assert_eq!(rows("abcdefghij kl", Some(4.0)), ["abcd", "efgh", "ij", "kl"]);
        assert_eq!(rows("ابتثجحخدذر", Some(3.0)), ["ابت", "ثجح", "خدذ", "ر"]);
        // Even a zero-width row advances one character at a time.
        assert_eq!(rows("ab", Some(0.0)), ["a", "b"]);
    }

    #[test]
    fn prefixes_fit_the_room() {
        let text = "hello world";
        // A cut row ends after a whole word, never inside the next one.
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 7.0, &mut chars(text))], "hello");
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 6.0, &mut chars(text))], "hello");
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 11.0, &mut chars(text))], "hello world");
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 0.0, &mut chars(text))], "");
        // Only one word wider than the room is cut, between graphemes.
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 3.0, &mut chars(text))], "hel");
        // A separator before the ellipsis goes.
        let text = "first, second";
        assert_eq!(&text[fit_prefix(text, 0..text.len(), 9.0, &mut chars(text))], "first");
    }

    #[test]
    fn arabic_cuts_keep_words_and_their_marks_whole() {
        // Fully voweled: every letter carries combining marks.
        let text = "إِنَّمَا الْأَعْمَالُ بِالنِّيَّاتِ";
        let words: Vec<&str> = text.split(' ').collect();
        for room in 1..text.chars().count() {
            let cut = &text[fit_prefix(text, 0..text.len(), room as f32, &mut chars(text))];
            // Whole words when one fits…
            if cut.chars().count() >= words[0].chars().count() {
                assert!(text.starts_with(cut) && (cut.len() == text.len() || text[cut.len()..].starts_with(' ')), "room {room}: {cut:?}");
            }
            // …and never a letter without its marks.
            assert!(!text[cut.len()..].chars().next().is_some_and(|c| matches!(c, '\u{064B}'..='\u{065F}' | '\u{0670}')), "room {room}: {cut:?}");
        }
        // A long voweled word split across rows keeps marks on their letter.
        for row in rows("بِالنِّيَّاتِ", Some(3.0)) {
            assert!(!row.chars().next().is_some_and(|c| matches!(c, '\u{064B}'..='\u{065F}')), "{row:?}");
        }
    }

    #[test]
    fn family_overrides_split_runs() {
        let style = TextStyle::default();
        let base = runs("ab code cd", &style, Vec::new());
        let out = with_families(base, &[(3..7, "Mono".into())]);
        assert_eq!(out.iter().map(|r| r.len).collect::<Vec<_>>(), vec![3, 4, 3]);
        assert_eq!(out[1].font.family.as_ref(), "Mono");
        assert_ne!(out[0].font.family.as_ref(), "Mono");
        assert_ne!(out[2].font.family.as_ref(), "Mono");
    }

    #[test]
    fn rows_keep_the_paragraph_direction() {
        assert_eq!(row_mark("Mandara يطلب", true), Some(RLM));
        assert_eq!(row_mark("123", true), Some(RLM));
        assert_eq!(row_mark("يطلب", true), None);
        assert_eq!(row_mark("يطلب hello", false), Some(LRM));
        assert_eq!(row_mark("hello", false), None);
    }

    #[test]
    fn alignment_follows_the_paragraph_start() {
        for own_side in [true, false] {
            // English UI, Arabic body: start-aligned text hugs the right.
            assert_eq!(paragraph_align(TextAlign::Left, false, true, own_side), TextAlign::Right);
            assert_eq!(paragraph_align(TextAlign::Center, true, false, own_side), TextAlign::Center);
            assert_eq!(paragraph_align(TextAlign::Right, false, true, own_side), TextAlign::Right);
        }
        // Arabic UI, an English text in an editor or a reader.
        assert_eq!(paragraph_align(TextAlign::Right, true, false, true), TextAlign::Left);
    }

    /// In an Arabic UI an English message starts at the right, beside its
    /// icon, and an Arabic name or a ﷺ in it doesn't move it.
    #[test]
    fn a_sign_in_a_text_does_not_change_its_side() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            for text in ["The Prophet ﷺ said", "ﷺ said to them", "Lunch with أحمد tomorrow at two", "مرحبا بك"] {
                let rtl = super::super::paragraph_is_rtl(text, super::super::rtl());
                assert_eq!(paragraph_align(TextAlign::Right, super::super::rtl(), rtl, false), TextAlign::Right, "{text}");
            }
        });
    }

    /// A line longer than its field follows the caret, in both directions of
    /// writing, and goes no further than it has to.
    #[test]
    fn a_long_line_follows_its_caret() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_chain() else { return };
        let ts = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(std::sync::Arc::new(system))));
        for text in ["org.gnome.Nautilus, firefox, org.telegram.desktop, dev.zed.Zed", "متصفح الويب، مدير الملفات، تيليجرام، محرر النصوص، الموسيقى"] {
            let (layout, all) = edited(&ts, text, None);
            let rows = layout.rows.borrow().clone().unwrap();
            let width = rows.lines[0].width;
            let bounds = Bounds::new(all.origin, gpui::size(width / 3.0, all.size.height));
            let mut shift = Pixels::ZERO;
            let ends = [0, text.len()];
            for caret in text.char_indices().map(|(i, _)| i).chain(ends).chain(text.char_indices().rev().map(|(i, _)| i)) {
                let before = shift;
                shift = rows.shift_to(Some(caret), shift, bounds);
                let x = rows.caret_x(0, caret, bounds);
                assert!(x + shift >= bounds.left() && x + shift <= bounds.right(), "{caret} in {text:?}");
                let was_seen = x + before >= bounds.left() + px(2.0) && x + before <= bounds.right() - px(2.0);
                assert!(!was_seen || shift == before, "moved for a caret in sight: {caret} in {text:?}");
            }
            assert_eq!(rows.shift_to(None, shift, bounds), Pixels::ZERO, "shows its start without a caret");
            let roomy = Bounds::new(all.origin, gpui::size(width + px(1.0), all.size.height));
            assert_eq!(rows.shift_to(Some(text.len()), shift, roomy), Pixels::ZERO);
        }
    }

    /// Querying caret or selection bounds against a previous frame's shorter
    /// layout (as Wayland IME `Done` does right after preedit mutates text)
    /// clamps safely instead of panicking on out-of-bounds or mid-char indices.
    #[test]
    fn stale_layout_clamps_caret_and_selection_queries() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), gpui::size(px(200.0), px(20.0)));
        let empty = Rows {
            inputs: inputs("", 14.0),
            wrap_width: None,
            lines: Vec::new(),
            starts: Vec::new(),
            ends: Vec::new(),
            line_height: px(20.0),
            align: TextAlign::Left,
            size: Size::default(),
            fonts: 0,
        };
        let layout = ParagraphLayout {
            rows: Rc::new(RefCell::new(Some(Rc::new(empty)))),
            bounds: Rc::new(Cell::new(Some(bounds))), shift: Rc::default(),
        };
        assert_eq!(layout.caret_bounds(3, px(1.5)), None);
        assert!(layout.selection_rects(0..6).is_empty());

        let one_line = Rows {
            inputs: inputs("한", 14.0),
            wrap_width: None,
            lines: vec![ShapedLine::default()],
            starts: vec![(0, 0)],
            ends: vec![3],
            line_height: px(20.0),
            align: TextAlign::Left,
            size: gpui::size(px(14.0), px(20.0)),
            fonts: 0,
        };
        let layout = ParagraphLayout {
            rows: Rc::new(RefCell::new(Some(Rc::new(one_line)))),
            bounds: Rc::new(Cell::new(Some(bounds))), shift: Rc::default(),
        };
        // Past-end index (e.g. "한ㄱ" queried against previous frame's "한")
        // and mid-codepoint indices must clamp cleanly without panicking.
        for index in [0, 1, 2, 3, 6, 9] {
            let caret = layout.caret_bounds(index, px(1.5)).expect("caret bounds");
            assert_eq!(caret.origin.y, bounds.origin.y);
            assert_eq!(caret.size.height, px(20.0));
        }
        assert!(layout.selection_rects(3..9).is_empty());
    }
}
