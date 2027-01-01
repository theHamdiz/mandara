//! Several shapes as one sheet of glass: a bar and the panel it opened.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Bounds, BoxShadow, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, PANE_MAX_SHAPES, PaneShape, PaneStyle, Pixels, Position, Rgba, Style, Window, fill};
use smallvec::SmallVec;

use crate::{Backdrop, Coat, material};

/// What a sheet is made of.
#[derive(Clone, Debug)]
pub struct Glass {
    pub backdrop: Backdrop,
    /// Under every shape, at full strength: each casts its own share.
    pub shadows: Vec<BoxShadow>,
    /// The thinnest shape's thickness, logical px: all share one rim.
    pub thickness: f32,
    /// How far shapes reach out to join, logical px.
    pub merge: f32,
    /// Holds the picture's brightness; the tint is each shape's own.
    pub coat: Coat,
}

/// The glass shapes of a view being built. Cheap to clone (shared handle).
#[derive(Clone, Default)]
pub struct Sheets(Rc<RefCell<Shapes>>);

#[derive(Default)]
struct Shapes {
    panes: SmallVec<[PaneShape<Pixels>; PANE_MAX_SHAPES]>,
    /// How strong the shadow of each is: none for those that are only there
    /// for others to flow into.
    shadows: SmallVec<[f32; PANE_MAX_SHAPES]>,
}

impl Sheets {
    /// Starts a frame: forgets the shapes of the one before.
    pub fn begin(&self) {
        let mut shapes = self.0.borrow_mut();
        shapes.panes.clear();
        shapes.shadows.clear();
    }

    /// How many shapes this frame has so far.
    pub fn len(&self) -> usize {
        self.0.borrow().panes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.borrow().panes.is_empty()
    }

    /// Adds a rounded rectangle, also after [`Self::sheet`]: the sheet paints
    /// what the finished view holds. One that isn't there yet (or any more)
    /// is skipped. `shadow`: how much of the sheet's shadow it casts.
    pub fn add(&self, bounds: Bounds<Pixels>, corner_radii: Corners<Pixels>, tint: crate::Tint, opacity: f32, shadow: f32) {
        self.push(PaneShape { bounds, corner_radii, tint, opacity }, shadow);
    }

    /// Adds an edge out of sight that other shapes flow into. It casts no
    /// shadow.
    pub fn add_edge(&self, bounds: Bounds<Pixels>, tint: crate::Tint, opacity: f32) {
        self.push(PaneShape { bounds, corner_radii: Corners::default(), tint, opacity }, 0.0);
    }

    fn push(&self, mut shape: PaneShape<Pixels>, shadow: f32) {
        if shape.opacity > 0.0 && !shape.bounds.is_empty() {
            shape.corner_radii = shape.corner_radii.clamp_radii_for_quad_size(shape.bounds.size);
            let mut shapes = self.0.borrow_mut();
            shapes.panes.push(shape);
            shapes.shadows.push(shadow);
        }
    }

    /// The sheet itself, of every shape of this frame. Put it behind
    /// everything that lies on it.
    pub fn sheet(&self, glass: Glass) -> impl IntoElement {
        Sheet { sheets: self.clone(), glass }
    }
}

/// Paints `shapes`, in their own colour where the glass can't be drawn.
pub(crate) fn paint(window: &mut Window, shapes: &[PaneShape<Pixels>], backdrop: &Backdrop, style: &PaneStyle) {
    let Err(error) = window.paint_pane(shapes, &backdrop.behind(), style) else { return };
    for shape in shapes {
        let [r, g, b, a] = shape.tint;
        // (Nothing is behind it: it has to cover by itself.)
        let colour = Rgba { r, g, b, a: a.max(PLAIN_ALPHA) * shape.opacity };
        window.paint_quad(fill(shape.bounds, colour).corner_radii(shape.corner_radii));
    }
    // A picture the graphics card won't take is the same every frame.
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::warn!("glass is drawn plain: {error}"));
}

/// A shadow's colour at `strength`, which can be more than full.
fn cast(mut color: Hsla, strength: f32) -> Hsla {
    color.a = (color.a * strength).clamp(0.0, 1.0);
    color
}

/// How solid a pane is without its picture.
const PLAIN_ALPHA: f32 = 0.9;

struct Sheet {
    sheets: Sheets,
    glass: Glass,
}

impl IntoElement for Sheet {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Sheet {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(Style { position: Position::Absolute, ..Style::default() }, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        let Glass { backdrop, shadows, thickness, merge, coat } = &self.glass;
        let style = material::pane_style(*thickness, *merge, backdrop.hold(coat.band), backdrop.density());
        let shapes = self.sheets.0.borrow();
        if !shadows.is_empty() {
            for (shape, strength) in shapes.panes.iter().zip(&shapes.shadows).filter(|(_, strength)| **strength > 0.0) {
                let faded: SmallVec<[BoxShadow; 4]> = shadows.iter().map(|shadow| BoxShadow { color: cast(shadow.color, strength * shape.opacity), ..shadow.clone() }).collect();
                window.paint_drop_shadows(shape.bounds, shape.corner_radii, &faded);
            }
        }
        // (More than one pane joins is rare: a bar of many pills.)
        for shapes in shapes.panes.chunks(PANE_MAX_SHAPES) {
            paint(window, shapes, backdrop, &style);
        }
    }
}
