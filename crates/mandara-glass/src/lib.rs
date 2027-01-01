//! Liquid glass, drawn by Mandara's GPUI itself
//! (`vendor/gpui_wgpu/MANDARA-PATCHES.md`, patch 35), in two kinds that
//! share their optics:
//!
//! **Surfaces** are panes over the wallpaper: a Wayland client can't read the
//! windows under it, so a bar or a panel shows the desktop's own wallpaper,
//! exactly where the desktop has it ([`Placement`]), frosted, bent at its rim
//! and held in the brightness its text reads on ([`Coat`]).
//!
//! * [`pane`]: an element that fills its parent with glass.
//! * [`Plate`]: the same without a GPU, for the desktop's painted widgets.
//! * [`Sheets`]: shapes registered while a view is built, painted as one
//!   sheet, so a bar and its open panel flow into one another.
//!
//! **Controls** are lenses over what the same window drew under them: the
//! panel's glass, a slider's track, the labels a moving choice passes over.
//!
//! * [`Sheet`]: glass the size and shape of its parent: buttons, chips,
//!   cards, bars.
//! * [`selection`]: the mark of a chosen option. It rests as a lit pill and
//!   flows to the next option as a clear drop.
//! * [`Thumb`]: the knob of a switch or slider, solid until it is moved.
//!
//! Nothing is blurred while drawing: a pane's picture holds its own smaller
//! sizes, made once off the UI thread, and a pane takes a few looks into
//! them. A control copies just the pixels under it. Nothing is drawn, kept or
//! loaded while no glass is shown.

/// A colour as a pane takes it: straight sRGB, 0 to 1, and its alpha.
pub type Tint = [f32; 4];

mod flow;
mod material;
mod pane;
mod picture;
mod plate;
mod selection;
mod sheet;
mod sheets;
mod stage;
mod thumb;

pub use flow::{Flow, Shape};
pub use material::{Material, material, set_material};
pub use pane::{Pane, pane};
pub use picture::{Backdrop, Coat, Copy, Placement};
pub use plate::{Canvas, Plate};
pub use selection::{Chosen, Over, Under, selection, underline};
pub use sheet::{Sheet, light_at, sheet};
pub use sheets::{Glass, Sheets};
pub use stage::Stage;
pub use thumb::{Thumb, thumb};
