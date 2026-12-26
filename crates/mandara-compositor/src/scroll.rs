//! What scroll adds to Sway's IPC.
//!
//! scroll is a Sway fork whose workspaces are scrolling rows or columns of
//! windows. It speaks the i3 / Sway protocol on `$SCROLLSOCK`, so
//! [`SwayDriver`](crate::sway::SwayDriver) drives it; this module holds the
//! differences:
//!
//! * there are no split, tabbed or stacked containers to switch between. A
//!   workspace has a *mode* instead: new windows open in a column of their
//!   own (`horizontal`) or join the current one (`vertical`). The layout
//!   pill shows it, and a click switches it ([`CYCLE_LAYOUT`]). The tree
//!   reports it as the workspace's `orientation`; its `layout` is the
//!   direction the workspace scrolls in, which has no event.
//! * a mode change arrives as an event of scroll's own ([`SCROLLER_EVENT`]).
//! * [`OVERVIEW`] shows every workspace of each output at once. Windows
//!   stay usable in it and get the keys typed, so it isn't reported as an
//!   overview that Mandara's launcher may type into.
//!
//! Tested against output captured from a real (headless) scroll 1.12.22 in
//! `tests/fixtures/scroll/`.

use anyhow::Result;
use serde_json::Value;

use crate::sway::{SwayNode, Tree};

/// The events the shell follows: Sway's, and scroll's `scroller`.
pub const EVENTS: [&str; 7] = ["workspace", "window", "output", "mode", "shutdown", "input", "scroller"];

/// The type of a `scroller` event.
pub const SCROLLER_EVENT: u32 = 0x8000_001e;

/// Switches where new windows open.
pub const CYCLE_LAYOUT: &str = "set_mode t";

/// Opens and closes the overview of all workspaces.
pub const OVERVIEW: (&str, &[&str]) = ("scale_workspaces", &["toggle"]);

/// Windows and workspaces of a layout tree, each workspace with its mode.
pub fn tree(root: &SwayNode) -> Tree {
    Tree::with_layout(root, |ws| &ws.orientation)
}

/// Whether a `scroller` event changed a workspace's mode. The others (the
/// scale, the overview, how windows fit) change nothing the shell shows.
pub fn changes_layout(payload: &[u8]) -> Result<bool> {
    let body: Value = serde_json::from_slice(payload)?;
    Ok(body.get("change").and_then(Value::as_str) == Some("mode"))
}

#[cfg(test)]
mod tests;
