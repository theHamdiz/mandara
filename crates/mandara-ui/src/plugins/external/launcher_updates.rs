//! Reply-driven launcher invalidation; no polling or hidden-window work.

// AI agents: follow the rules for plugin code in docs/performance.md.

use gpui::{App, Entity, EventEmitter, Global};
use gpui::AppContext as _;

/// A delivery batch is small; larger batches invalidate every active plugin query.
const MAX_CHANGED: usize = 64;

pub(crate) struct Updates;
impl EventEmitter<Change> for Updates {}

struct Bus(Entity<Updates>);
impl Global for Bus {}

pub(crate) struct Change {
    all: bool,
    plugins: Vec<String>,
    /// Plugins were added, reloaded or removed: what they declare (Studio
    /// pages, commands) may have changed, so the launcher's index is
    /// built again, not only refiltered.
    declarations: bool,
}

impl Change {
    pub fn affects(&self, queried: &[String]) -> bool {
        !queried.is_empty() && (self.all || queried.iter().any(|plugin| self.plugins.contains(plugin)))
    }

    /// Whether the launcher's index must be built again.
    pub fn rebuilds_index(&self) -> bool {
        self.declarations
    }
}

/// Created when the first launcher opens. Subscriptions end with their views.
pub(crate) fn events(cx: &mut App) -> Entity<Updates> {
    if let Some(bus) = cx.try_global::<Bus>() { return bus.0.clone(); }
    let events = cx.new(|_| Updates);
    cx.set_global(Bus(events.clone()));
    events
}

pub(super) fn notify(plugins: &[String], cx: &mut App) {
    if plugins.is_empty() { return; }
    let Some(events) = cx.try_global::<Bus>().map(|bus| bus.0.clone()) else { return };
    let all = plugins.len() > MAX_CHANGED;
    let change = Change { all, plugins: if all { Vec::new() } else { plugins.to_vec() }, declarations: false };
    events.update(cx, |_, cx| cx.emit(change));
}

pub(super) fn all(cx: &mut App) {
    let Some(events) = cx.try_global::<Bus>().map(|bus| bus.0.clone()) else { return };
    events.update(cx, |_, cx| cx.emit(Change { all: true, plugins: Vec::new(), declarations: false }));
}

/// Plugins were added, reloaded or removed (hot reload): open launchers
/// build their index again, then refilter.
pub(super) fn declarations(cx: &mut App) {
    let Some(events) = cx.try_global::<Bus>().map(|bus| bus.0.clone()) else { return };
    events.update(cx, |_, cx| cx.emit(Change { all: true, plugins: Vec::new(), declarations: true }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_refresh_only_queries_that_used_the_plugin() {
        let updates = Change { all: false, plugins: vec!["gifs".into()], declarations: false };
        assert!(updates.affects(&["gifs".into()]));
        assert!(!updates.affects(&["moon".into()]));
        assert!(!updates.affects(&[]));
        assert!(!updates.rebuilds_index(), "replies only refilter");
        let all = Change { all: true, plugins: Vec::new(), declarations: false };
        assert!(all.affects(&["moon".into()]));
        assert!(!all.affects(&[]));
    }

    /// A reload that may change what plugins declare (a Studio page added)
    /// rebuilds the index of every open launcher, whatever it searched.
    #[test]
    fn reloads_rebuild_the_launcher_index() {
        let reload = Change { all: true, plugins: Vec::new(), declarations: true };
        assert!(reload.rebuilds_index());
    }
}
