//! The font library: find, preview, install and remove fonts.
//!
//! * [`source`]: where fonts are listed (Google Fonts and Noto, and index
//!   addresses the person adds), fetched on request and kept in the cache.
//! * [`catalog`]: a source compiled into one small file; [`view`] searches,
//!   filters and sorts it without allocating.
//! * [`store`]: the folder of installed families and their receipts;
//!   [`queue`] fills it, [`import`] does so from the person's own files.
//! * [`preview`]: pictures of names in their own faces.
//!
//! Nothing here runs or is held by itself: no thread, no request and no
//! catalogue exists until a caller opens the library or gives the queue
//! work, and dropping those releases everything.

pub mod catalog;
pub mod import;
pub mod index;
pub mod left;
pub mod net;
pub mod preview;
pub mod queue;
pub mod source;
pub mod store;
pub mod verify;
pub mod view;

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;

pub use catalog::{Catalog, Category, Detail, Family, Script, SourceMeta};
pub use left::Left;
pub use queue::{Env, Event, Halt, JobState, Key, Outcome, Queue, Work};
pub use source::{Sources, State};
pub use store::{Installed, Store};
pub use view::{FamilyRef, FamilySet, Filter, Library, Sort};
