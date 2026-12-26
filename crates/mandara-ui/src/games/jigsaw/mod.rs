//! The picture puzzle: the rules ([`board`]), the interlocking outlines
//! ([`shape`]), turning a picture into pieces ([`picture`]), large ones in a
//! process of their own ([`worker`]), the save file ([`save`]), the shell's shared model ([`model`]) and the table's view.

pub mod board;
pub mod model;
pub mod picture;
pub mod save;
pub mod shape;
pub mod view;
pub mod worker;
