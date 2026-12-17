//! Switching the Keyboard shortcuts plugin off stops native Saves and Undos
//! that have not begun writing.
//!
//! A Save or Undo runs on a blocking worker and first waits for the shared
//! compositor lock, the write fences and the checker. The plugin can be
//! switched off during any of those waits, from Studio or from the
//! terminal. Each request therefore carries a [`Ticket`]: Studio's own
//! stop generation when it was made, and the plugin's switch-off count
//! (`plugins.switch_offs`) in Studio's config then. It is checked after the
//! compositor lock and as the last step before the first byte (or backup)
//! is written, against both Studio's generation and the running shell's
//! word ([`Editing`]), so a switch-off Studio hasn't read yet, or an off and
//! straight back on, still stops it. A shell older than the plugin reports
//! nothing, so that last step reads the switch from the config file itself.
//!
//! An earlier interrupted transaction (a crash, or a rollback that couldn't
//! restore a file) is put back before the ticket is asked: that repair is
//! not this request's write and never waits for one that is wanted.
//!
//! A transaction already past the last check finishes as one unit: it is
//! published completely, or rolled back completely when something else
//! fails. A rollback that can't restore a file keeps its journal, so the
//! next transaction finishes it. Its undo is kept, so a saved edit can still
//! be undone once the plugin is back on. Whatever fails past the check is
//! reported even when the plugin went off meanwhile ([`Ticket::refused`]
//! tells a refusal from a failure).

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use anyhow::Result;
use mandara_i18n::t;

use super::Preferences;

/// The plugin's id, as the config file lists it.
pub const PLUGIN_ID: &str = "shortcuts";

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
            refused: Arc::default(),
        }
    }
}

/// What a Save or Undo was requested under. See the module docs.
#[derive(Clone, Debug)]
pub struct Ticket {
    stops: Arc<AtomicU64>,
    generation: u64,
    switch_offs: u32,
    /// Set when a check refused the request (shared by its clones).
    refused: Arc<AtomicBool>,
}

impl Ticket {
    /// Whether Studio stopped this request (the plugin went off after it).
    pub fn stopped(&self) -> bool {
        self.stops.load(Ordering::Acquire) != self.generation
    }

    /// Whether a check refused the request, so it wrote nothing of its own.
    /// A request that failed otherwise, after being stopped, failed past the
    /// last check (or while putting back an earlier interrupted change): its
    /// error must still reach you.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }

    /// Fails with [`SWITCHED_OFF`] unless `admitted`, remembering it.
    fn check(&self, admitted: bool) -> Result<()> {
        if !admitted {
            self.refused.store(true, Ordering::Release);
            anyhow::bail!("{}", t(SWITCHED_OFF));
        }
        Ok(())
    }

    /// Studio's own word, which needs no call to the shell.
    pub fn live(&self) -> Result<()> {
        self.check(!self.stopped())
    }

    /// Whether the request may still write, by Studio's word and by the
    /// shell's: the plugin is on there and was not switched off since the
    /// request was made. A shell older than the plugin reports nothing; only
    /// Studio's word counts here, and [`Ticket::admit_last`] reads the file.
    pub(super) fn admit(&self, preferences: &Preferences) -> Result<()> {
        self.live()?;
        if let Some(editing) = preferences.editing {
            self.check(editing.on && editing.switch_offs == self.switch_offs)?;
        }
        Ok(())
    }

    /// The last check before the first byte: [`Ticket::admit`], and with a
    /// shell older than the plugin, which can switch it off without telling,
    /// the switch as the config file has it now (`on_disk`): off, or
    /// switched off more often than when the request was made, stops it. A
    /// count still below Studio's is Studio's own switch-off not yet saved,
    /// which Studio's word already covers.
    pub(super) fn admit_last(&self, preferences: &Preferences, on_disk: impl FnOnce() -> Result<mandara_config::plugin_switches::OnDisk>) -> Result<()> {
        self.admit(preferences)?;
        if preferences.editing.is_none() {
            let now = on_disk()?;
            self.check(!now.off && now.switch_offs <= self.switch_offs)?;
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

    /// An older shell can switch the plugin off without saying so: the last
    /// check reads the config file, and only there. A refusal is
    /// remembered, so Studio drops its message; a ticket that passed isn't.
    #[test]
    fn the_last_check_reads_the_switch_from_disk_when_the_shell_cant_say() {
        use mandara_config::plugin_switches::OnDisk;
        let old = preferences(None);
        let ticket = Stops::default().ticket(2);
        assert!(ticket.admit_last(&old, || Ok(OnDisk { off: false, switch_offs: 2 })).is_ok());
        assert!(!ticket.refused());
        assert!(ticket.admit_last(&old, || Ok(OnDisk { off: false, switch_offs: 1 })).is_ok(), "Studio's own switch-off not saved yet");
        let off = ticket.admit_last(&old, || Ok(OnDisk { off: true, switch_offs: 3 })).unwrap_err();
        assert_eq!(off.to_string(), t(SWITCHED_OFF).to_string());
        assert!(ticket.clone().refused(), "remembered, across clones");
        let ticket = Stops::default().ticket(2);
        assert!(ticket.admit_last(&old, || Ok(OnDisk { off: false, switch_offs: 3 })).is_err(), "off and straight back on");
        let unread = Stops::default().ticket(0);
        assert!(unread.admit_last(&old, || anyhow::bail!("unreadable")).is_err() && !unread.refused(), "no guess either way, and it's a failure");
        let ticket = Stops::default().ticket(0);
        let current = preferences(Some(Editing { on: true, switch_offs: 0 }));
        assert!(ticket.admit_last(&current, || panic!("the shell's word is enough")).is_ok());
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
