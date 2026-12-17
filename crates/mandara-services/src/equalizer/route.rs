//! Which output the equalizer plays to, and when the default output moves
//! to the equalizer.
//!
//! The equalizer sits between apps and a device: the device you chose as
//! the default becomes its target, and the default moves to the equalizer
//! sink once that exists. Choosing another output later (the default moves
//! to a real device) makes that device the new target. If the target goes
//! away (unplugged, Bluetooth gone), the equalizer follows the output with
//! the highest priority; with no outputs left it waits.

use super::conf::SINK_NAME;

/// A sink, as the equalizer sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sink {
    pub name: String,
    pub description: String,
    /// One of the equalizer's own nodes.
    pub equalizer: bool,
    /// PipeWire's node id (`object.id`), for live changes.
    pub object_id: Option<u32>,
    /// `priority.session`: higher is preferred when the target goes away.
    pub priority: i64,
}

/// The sinks and the default output, read at once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub default: Option<String>,
    pub sinks: Vec<Sink>,
}

impl Snapshot {
    /// The equalizer's sink, once it exists.
    pub fn equalizer(&self) -> Option<&Sink> {
        self.sinks.iter().find(|s| s.equalizer && s.name == SINK_NAME)
    }

    pub fn sink(&self, name: &str) -> Option<&Sink> {
        self.sinks.iter().find(|s| s.name == name)
    }

    fn real(&self, name: &str) -> Option<&Sink> {
        self.sinks.iter().find(|s| s.name == name && !s.equalizer)
    }
}

/// What to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// The device to play to.
    pub target: String,
    /// Make the equalizer the default output now.
    pub take_default: bool,
}

/// The route for `snap`, given the device played to so far. `None`: no
/// output to play to.
pub fn decide(snap: &Snapshot, current: Option<&str>) -> Option<Route> {
    let chosen = snap.default.as_deref().and_then(|d| snap.real(d));
    let target = chosen
        .or_else(|| current.and_then(|c| snap.real(c)))
        .or_else(|| snap.sinks.iter().filter(|s| !s.equalizer).max_by(|a, b| a.priority.cmp(&b.priority).then_with(|| b.name.cmp(&a.name))))?;
    let take_default = snap.equalizer().is_some() && snap.default.as_deref() != Some(SINK_NAME);
    Some(Route { target: target.name.clone(), take_default })
}

/// The output to give the default back to when the equalizer stops: the
/// one it played to, while it exists.
pub fn give_back<'a>(snap: &Snapshot, target: Option<&'a str>) -> Option<&'a str> {
    let target = target?;
    (snap.default.as_deref() == Some(SINK_NAME) || snap.default.is_none()).then_some(())?;
    snap.real(target).map(|_| target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(name: &str, priority: i64) -> Sink {
        Sink { name: name.into(), description: name.into(), priority, ..Default::default() }
    }

    fn eq() -> Sink {
        Sink { name: SINK_NAME.into(), equalizer: true, object_id: Some(77), ..Default::default() }
    }

    fn snap(default: Option<&str>, sinks: Vec<Sink>) -> Snapshot {
        Snapshot { default: default.map(str::to_string), sinks }
    }

    #[test]
    fn the_chosen_default_is_the_target_and_the_default_moves_once_the_sink_exists() {
        let before = snap(Some("speakers"), vec![sink("speakers", 1000), sink("hdmi", 500)]);
        assert_eq!(decide(&before, None), Some(Route { target: "speakers".into(), take_default: false }), "no sink yet: nothing to move to");
        let started = snap(Some("speakers"), vec![sink("speakers", 1000), sink("hdmi", 500), eq()]);
        assert_eq!(decide(&started, Some("speakers")), Some(Route { target: "speakers".into(), take_default: true }));
        let routed = snap(Some(SINK_NAME), started.sinks.clone());
        assert_eq!(decide(&routed, Some("speakers")), Some(Route { target: "speakers".into(), take_default: false }), "settled");
        assert_eq!(routed.equalizer().and_then(|s| s.object_id), Some(77));
    }

    #[test]
    fn choosing_another_output_retargets() {
        let s = snap(Some("hdmi"), vec![sink("speakers", 1000), sink("hdmi", 500), eq()]);
        assert_eq!(decide(&s, Some("speakers")), Some(Route { target: "hdmi".into(), take_default: true }));
    }

    #[test]
    fn a_vanished_target_falls_to_the_highest_priority() {
        let s = snap(Some(SINK_NAME), vec![sink("hdmi", 500), sink("speakers", 1000), eq()]);
        assert_eq!(decide(&s, Some("bluez_output.gone")).map(|r| r.target), Some("speakers".into()));
        let tie = snap(Some(SINK_NAME), vec![sink("b", 1), sink("a", 1), eq()]);
        assert_eq!(decide(&tie, None).map(|r| r.target), Some("a".into()), "ties break by name, stably");
        let none = snap(Some(SINK_NAME), vec![eq()]);
        assert_eq!(decide(&none, Some("speakers")), None, "nothing to play to");
        assert_eq!(decide(&snap(None, vec![]), None), None);
    }

    #[test]
    fn the_default_goes_back_only_from_the_equalizer() {
        let s = snap(Some(SINK_NAME), vec![sink("speakers", 1), eq()]);
        assert_eq!(give_back(&s, Some("speakers")), Some("speakers"));
        assert_eq!(give_back(&s, Some("gone")), None);
        assert_eq!(give_back(&s, None), None);
        let moved = snap(Some("hdmi"), vec![sink("speakers", 1), sink("hdmi", 1), eq()]);
        assert_eq!(give_back(&moved, Some("speakers")), None, "you chose another output: leave it");
    }
}
