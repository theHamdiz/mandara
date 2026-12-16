//! Switching the Keyboard shortcuts plugin off stops native Saves and Undos
//! that have not begun writing.
//!
//! A Save or Undo runs on a blocking worker and first waits for the shared
//! compositor lock, the write fences and the checker. The plugin can be
//! switched off during any of those waits, from Studio or from the
//! terminal. Each request therefore carries a [`Ticket`]: Studio's own
//! stop generation when it was made, and the plugin's switch-off count
//! (`plugins.switch_offs`) in Studio's config then. It is checked after the
//! compositor lock, before an earlier interrupted transaction is recovered
//! (recovery rewrites files), and as the last step before the first byte
//! (or backup) is written, against both Studio's generation and the running
//! shell's word ([`Editing`]), so a switch-off Studio hasn't read yet, or an
//! off and straight back on, still stops it.
//!
//! A transaction already past that last check finishes as one unit: it is
//! published completely, or rolled back completely when something else
//! fails, and never left half-written. Its undo is kept, so a saved edit can
//! still be undone once the plugin is back on.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use anyhow::{Result, ensure};
use mandara_i18n::t;

use super::Preferences;

/// What a Save or Undo stopped by a switch-off says.
pub const SWITCHED_OFF: &str = mandara_i18n::tk(
    "Keyboard shortcuts was switched off before this change was written. Nothing was changed.",
);

/// The Keyboard shortcuts plugin as the running shell sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Editing {
    /// Whether the plugin is on.
    pub on: bool,
    /// How often it has been switched off or removed (`plugins.switch_offs`).
    pub switch_offs: u32,
}

/// Studio's switch for every request it has handed to a worker. One per
/// editor; [`Stops::stop`] runs when the plugin is switched off.
#[derive(Clone, Debug, Default)]
pub struct Stops(Arc<AtomicU64>);

impl Stops {
    /// Every request made before now stops before it writes.
    pub fn stop(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// A request made now, while Studio's config counted `switch_offs`
    /// switch-offs of the plugin.
    pub fn ticket(&self, switch_offs: u32) -> Ticket {
        Ticket {
            stops: self.0.clone(),
            generation: self.0.load(Ordering::Acquire),
            switch_offs,
        }
    }
}

/// What a Save or Undo was requested under. See the module docs.
#[derive(Clone, Debug)]
pub struct Ticket {
    stops: Arc<AtomicU64>,
    generation: u64,
    switch_offs: u32,
}

impl Ticket {
    /// Whether Studio stopped this request (the plugin went off after it).
    pub fn stopped(&self) -> bool {
        self.stops.load(Ordering::Acquire) != self.generation
    }

    /// Studio's own word, which needs no call to the shell.
    pub(super) fn live(&self) -> Result<()> {
        ensure!(!self.stopped(), "{}", t(SWITCHED_OFF));
        Ok(())
    }

    /// Whether the request may still write, by Studio's word and by the
    /// shell's: the plugin is on there and was not switched off since the
    /// request was made. A shell older than the plugin reports nothing; only
    /// Studio's word counts then.
    pub(super) fn admit(&self, preferences: &Preferences) -> Result<()> {
        self.live()?;
        if let Some(editing) = preferences.editing {
            ensure!(
                editing.on && editing.switch_offs == self.switch_offs,
                "{}",
                t(SWITCHED_OFF)
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::compositor::Target;

    fn preferences(editing: Option<Editing>) -> Preferences {
        Preferences {
            target: Target::Mango,
            manage: true,
            keybinds: Vec::new(),
            editing,
        }
    }

    #[test]
    fn stopping_invalidates_every_earlier_ticket_and_none_after() {
        let stops = Stops::default();
        let before = stops.ticket(0);
        let on = preferences(Some(Editing { on: true, switch_offs: 0 }));
        assert!(before.admit(&on).is_ok());
        stops.stop();
        assert!(before.stopped());
        assert!(before.live().is_err() && before.admit(&on).is_err());
        let after = stops.ticket(0);
        assert!(!after.stopped() && after.admit(&on).is_ok(), "the next request starts fresh");
        assert!(before.clone().stopped(), "a clone shares the switch");
    }

    #[test]
    fn the_shells_switch_off_stops_a_request_studio_has_not_seen_go_off() {
        let ticket = Stops::default().ticket(3);
        assert!(ticket.admit(&preferences(Some(Editing { on: true, switch_offs: 3 }))).is_ok());
        let off = ticket.admit(&preferences(Some(Editing { on: false, switch_offs: 4 }))).unwrap_err();
        assert_eq!(off.to_string(), t(SWITCHED_OFF).to_string());
        assert!(
            ticket.admit(&preferences(Some(Editing { on: true, switch_offs: 4 }))).is_err(),
            "switched off and straight back on still stops it"
        );
        assert!(ticket.admit(&preferences(Some(Editing { on: false, switch_offs: 3 }))).is_err());
    }

    #[test]
    fn a_shell_older_than_the_plugin_leaves_only_studios_word() {
        let stops = Stops::default();
        let ticket = stops.ticket(2);
        let old: Preferences = serde_json::from_value(serde_json::json!({
            "target": serde_json::to_value(Target::Mango).unwrap(),
            "manage": true,
            "keybinds": [],
        }))
        .unwrap();
        assert_eq!(old.editing, None);
        assert!(ticket.admit(&old).is_ok());
        stops.stop();
        assert!(ticket.admit(&old).is_err());
    }

    #[test]
    fn the_plugins_state_round_trips_and_is_left_out_of_the_bindings_comparison() {
        let on = preferences(Some(Editing { on: true, switch_offs: 1 }));
        let text = serde_json::to_string(&on).unwrap();
        assert_eq!(serde_json::from_str::<Preferences>(&text).unwrap(), on);
        let off = preferences(Some(Editing { on: false, switch_offs: 2 }));
        assert!(on.same_bindings(&off), "a switch-off during a write doesn't undo it");
        let mut other = on.clone();
        other.manage = false;
        assert!(!on.same_bindings(&other));
    }
}
