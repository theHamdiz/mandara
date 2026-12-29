//! "Group by workspace" (#377): the switcher's windows in one labelled
//! section per workspace, in workspace order, output by output.
//!
//! Grouped once when the switcher opens (and adjusted when a window is
//! closed from it), never per frame. A section is a plain index range into
//! the switcher's own window list, which [`group`] reorders so each
//! section's windows sit together and keep their most-recent-first order.
//! Keyboard, Alt+Tab and the pointer still move one window at a time
//! through that list, so they cross the sections in order. The sections
//! live in the open switcher only and go with it.
//!
//! Every compositor reports through the shared model: the client list and
//! each output's [`NavigationModel`]. MangoWM, River, Pinnacle and dwl have tags,
//! DriftWM bookmarks, the others workspaces. A window on several tags or desktops (MangoWM, KWin's "all
//! desktops") is listed once, under the first of them in its output's
//! order, so cycling never meets it twice. Windows the compositor can't
//! place go to a final "Other" section and are never dropped: River's
//! protocol, DriftWM and labwc don't say which workspace a window is on, nor
//! does Jay to a program without its full permission, and special or scratchpad workspaces aren't in the model.
//!
//! [`Grid`] lays the sections out for drawing; it computes positions
//! without allocating, so the grouped view costs the same per frame as the
//! flat one.

use std::collections::HashMap;
use std::ops::Range;

use gpui::SharedString;
use mandara_compositor::{ClientInfo, NavigationModel};
use mandara_core::OutputGeometry;
use mandara_i18n::{t, tf};
use mandara_services::toplevels::Toplevel;

/// Height of a section's header: its label and hairline.
pub const HEADER_H: f32 = 28.0;
/// Space between a section's last row and the next section's header.
pub const SECTION_GAP: f32 = 14.0;

/// One labelled run of the switcher's windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// "Workspace 2", "Tag 3", a named workspace's name, or "Other".
    pub label: SharedString,
    /// The output it is on, named only when there are several.
    pub output: Option<SharedString>,
    /// The workspace shown on the output you're on.
    pub focused: bool,
    /// Its first window in the switcher's list.
    pub start: usize,
    /// How many windows follow from there (never 0).
    pub len: usize,
}

impl Section {
    /// Its windows' indices in the switcher's list.
    pub fn range(&self) -> Range<usize> {
        self.start..self.start + self.len
    }
}

/// What the compositor says about where windows are.
#[derive(Copy, Clone)]
pub struct Places<'a> {
    /// Every window the compositor reports.
    pub clients: &'a [ClientInfo],
    /// Each output's tags or workspaces, by output name.
    pub navigation: &'a HashMap<String, NavigationModel>,
    /// Where the outputs are: sections follow them left to right, then
    /// top to bottom (outputs without a position follow, by name).
    pub positions: &'a [OutputGeometry],
    /// The output you're on.
    pub focused_output: Option<&'a str>,
}

/// Where a window is listed: a workspace of an output (both as positions in
/// their order), or Other, after every workspace.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Workspace { output: usize, position: usize },
    Other,
}

/// Sorts `list` (most recent first) into sections, one per workspace in
/// order, then "Other"; each section keeps the most-recent-first order.
/// With `only_current` ("This workspace only", whose filter already chose
/// the windows) and every window on the output you're on, everything is one
/// section: the focused workspace. With windows of other outputs too ("All
/// displays"), each output's shown workspace gets its own section, under
/// its own label, and a window on several tags goes under a shown one.
pub fn group(list: &mut Vec<Toplevel>, places: &Places, only_current: bool) -> Vec<Section> {
    if list.is_empty() {
        return Vec::new();
    }
    let order = output_order(places.navigation, places.positions);
    let several = order.len() > 1;
    let focused_output = places.focused_output.and_then(|f| order.iter().position(|o| same_output(o, f))).or_else(|| (order.len() == 1).then_some(0));
    let all_here = || focused_output.is_some_and(|o| list.iter().all(|w| w.outputs.is_empty() || w.outputs.iter().any(|name| same_output(name, order[o]))));
    if only_current && (!several || all_here()) {
        let model = focused_output.map(|o| &places.navigation[order[o]]);
        let label = model.and_then(active_label).unwrap_or_else(|| t("This workspace").into());
        let output = focused_output.filter(|_| several).map(|o| SharedString::from(order[o].to_string()));
        return vec![Section { label, output, focused: true, start: 0, len: list.len() }];
    }
    let mut claimed = vec![false; places.clients.len()];
    let mut keyed: Vec<(Slot, Toplevel)> = list.drain(..).map(|window| (slot(&window, places, &order, &mut claimed, only_current), window)).collect();
    // Stable: each section keeps the most-recent-first order.
    keyed.sort_by_key(|(slot, _)| *slot);
    let mut sections: Vec<Section> = Vec::new();
    let mut last = None;
    for (i, (slot, _)) in keyed.iter().enumerate() {
        if last == Some(*slot) {
            if let Some(section) = sections.last_mut() {
                section.len += 1;
            }
            continue;
        }
        last = Some(*slot);
        sections.push(match *slot {
            Slot::Workspace { output, position } => {
                let model = &places.navigation[order[output]];
                Section {
                    label: entry_label(model, position),
                    output: several.then(|| SharedString::from(order[output].to_string())),
                    focused: focused_output == Some(output) && entry_active(model, position),
                    start: i,
                    len: 1,
                }
            }
            Slot::Other => Section { label: t("Other").into(), output: None, focused: false, start: i, len: 1 },
        });
    }
    list.extend(keyed.into_iter().map(|(_, window)| window));
    sections
}

/// Forgets window `index` (closed from the switcher): its section shrinks,
/// later ones move up, and a section left empty goes.
pub fn remove(sections: &mut Vec<Section>, index: usize) {
    let Some(at) = sections.iter().position(|s| s.range().contains(&index)) else { return };
    sections[at].len -= 1;
    for later in &mut sections[at + 1..] {
        later.start -= 1;
    }
    if sections[at].len == 0 {
        sections.remove(at);
    }
}

/// Output names in screen order: by position, then the rest by name. The
/// compositor's model keeps outputs that were unplugged, so when outputs
/// are measured only those count (unless none of them is in the model).
fn output_order<'a>(navigation: &'a HashMap<String, NavigationModel>, positions: &[OutputGeometry]) -> Vec<&'a str> {
    let measured = |name: &str| positions.iter().any(|g| same_output(&g.name, name));
    let any_measured = navigation.keys().any(|name| measured(name));
    let mut order: Vec<&str> = navigation.keys().map(String::as_str).filter(|name| !any_measured || measured(name)).collect();
    order.sort_by_cached_key(|name| match positions.iter().find(|g| same_output(&g.name, name)) {
        Some(g) => (false, g.x, g.y, *name),
        None => (true, 0, 0, *name),
    });
    order
}

/// Whether two sources name the same output: as the overlays pick theirs
/// (`outputs::pick_output`), ignoring ASCII case and surrounding spaces.
fn same_output(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Where `window` is listed: the first of its tags or workspaces in its
/// output's order (the first shown one when `shown`), else Other.
fn slot(window: &Toplevel, places: &Places, order: &[&str], claimed: &mut [bool], shown: bool) -> Slot {
    let Some(client) = claim(window, places.clients, claimed) else { return Slot::Other };
    if client.tags.is_empty() {
        return Slot::Other;
    }
    let found = match order.iter().position(|o| same_output(o, &client.monitor)) {
        Some(output) => position(&places.navigation[order[output]], &client.tags, shown).map(|p| (output, p)),
        // No output reported (or one without tags): the first output that has one of its workspaces.
        None => order.iter().enumerate().find_map(|(output, name)| position(&places.navigation[*name], &client.tags, shown).map(|p| (output, p))),
    };
    found.map_or(Slot::Other, |(output, position)| Slot::Workspace { output, position })
}

/// The compositor's client that is `window` (same app and title), each
/// client matched once: two windows with one title get one client each.
/// Prefers the one whose focus matches, then one on the window's output.
fn claim<'a>(window: &Toplevel, clients: &'a [ClientInfo], claimed: &mut [bool]) -> Option<&'a ClientInfo> {
    let on_output = |c: &ClientInfo| !c.monitor.is_empty() && window.outputs.iter().any(|o| same_output(o, &c.monitor));
    let i = (0..clients.len())
        .filter(|&i| !claimed[i] && clients[i].app_id == window.app_id && clients[i].title == window.title)
        .min_by_key(|&i| (clients[i].focused != window.activated, !on_output(&clients[i])))?;
    claimed[i] = true;
    Some(&clients[i])
}

/// Position, in the model's order, of the first of `tags` it has; with
/// `shown`, the first that is shown, if any is.
fn position(model: &NavigationModel, tags: &[u32], shown: bool) -> Option<usize> {
    let first = |active: bool| match model {
        NavigationModel::BitmaskTags { tags: all, .. } => all.iter().position(|t| tags.contains(&t.id) && (!active || t.active)),
        NavigationModel::Workspaces { workspaces } => workspaces.iter().position(|w| tags.contains(&w.id) && (!active || w.active)),
    };
    shown.then(|| first(true)).flatten().or_else(|| first(false))
}

fn entry_active(model: &NavigationModel, position: usize) -> bool {
    match model {
        NavigationModel::BitmaskTags { tags, .. } => tags.get(position).is_some_and(|t| t.active),
        NavigationModel::Workspaces { workspaces } => workspaces.get(position).is_some_and(|w| w.active),
    }
}

fn entry_label(model: &NavigationModel, position: usize) -> SharedString {
    match model {
        NavigationModel::BitmaskTags { tags, .. } => {
            let number = tf("Tag {id}", &[("id", &tags[position].id)]);
            match tags[position].name.trim() {
                "" => number.into(),
                name => format!("{number} · {name}").into(),
            }
        }
        NavigationModel::Workspaces { workspaces } => workspace_label(workspaces[position].id, &workspaces[position].name, position),
    }
}

/// "Workspace 2"; a named one by its name, after its number when it has one.
fn workspace_label(id: u32, name: &str, position: usize) -> SharedString {
    let name = name.trim();
    if mandara_compositor::is_unnumbered(id) {
        return if name.is_empty() { tf("Workspace {id}", &[("id", &(position + 1))]).into() } else { name.to_string().into() };
    }
    let number = tf("Workspace {id}", &[("id", &id)]);
    if name.is_empty() || name.parse::<u32>() == Ok(id) { number.into() } else { format!("{number} · {name}").into() }
}

/// The label of every tag or workspace shown on an output, in order.
fn active_label(model: &NavigationModel) -> Option<SharedString> {
    let count = match model {
        NavigationModel::BitmaskTags { tags, .. } => tags.len(),
        NavigationModel::Workspaces { workspaces } => workspaces.len(),
    };
    let labels: Vec<String> = (0..count).filter(|&p| entry_active(model, p)).map(|p| entry_label(model, p).to_string()).collect();
    (!labels.is_empty()).then(|| labels.join(", ").into())
}

/// The grouped view's geometry: each section a header, then its windows in
/// rows of `cols`, sections stacked with [`SECTION_GAP`] between them.
/// Positions are relative to the content's top-left corner; right to left,
/// a section's windows start at the right edge.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Grid {
    pub cols: usize,
    pub card_w: f32,
    pub card_h: f32,
    pub gap: f32,
    /// Content width (at least one card).
    pub width: f32,
    pub rtl: bool,
}

impl Grid {
    /// A section of `len` windows, header included.
    pub fn section_height(&self, len: usize) -> f32 {
        let rows = len.div_ceil(self.cols.max(1)).max(1);
        HEADER_H + rows as f32 * self.card_h + (rows - 1) as f32 * self.gap
    }

    /// Every section stacked.
    pub fn height(&self, sections: &[Section]) -> f32 {
        let body: f32 = sections.iter().map(|s| self.section_height(s.len)).sum();
        body + sections.len().saturating_sub(1) as f32 * SECTION_GAP
    }

    /// Top-left corner of the `k`-th window of the section whose header is at `top`.
    pub fn card(&self, top: f32, k: usize) -> (f32, f32) {
        let cols = self.cols.max(1);
        let x = (k % cols) as f32 * (self.card_w + self.gap);
        let x = if self.rtl { self.width - self.card_w - x } else { x };
        (x, top + HEADER_H + (k / cols) as f32 * (self.card_h + self.gap))
    }

    /// Top of the header of the section after one at `top` with `len` windows.
    pub fn next_top(&self, top: f32, len: usize) -> f32 {
        top + self.section_height(len) + SECTION_GAP
    }

    /// Top-left corner of window `index` of the list.
    pub fn slot(&self, sections: &[Section], index: usize) -> Option<(f32, f32)> {
        let mut top = 0.0;
        for section in sections {
            if section.range().contains(&index) {
                return Some(self.card(top, index - section.start));
            }
            top = self.next_top(top, section.len);
        }
        None
    }
}

/// How far the grouped content scrolls so the selected card, whose top is at
/// `card_y`, sits in a window of `visible` px: centred where possible,
/// never past either end.
pub fn scroll_for(card_y: f32, card_h: f32, content: f32, visible: f32) -> f32 {
    if content <= visible {
        return 0.0;
    }
    (card_y + card_h / 2.0 - visible / 2.0).clamp(0.0, content - visible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_compositor::{TagStatus, WorkspaceStatus};

    fn window(id: u64, app: &str, output: &str) -> Toplevel {
        Toplevel { id, app_id: app.into(), title: format!("{app} {id}"), outputs: vec![output.into()], activated: id == 1, ..Default::default() }
    }

    fn client(id: u64, app: &str, monitor: &str, tags: &[u32]) -> ClientInfo {
        ClientInfo { id: id + 100, app_id: app.into(), title: format!("{app} {id}"), monitor: monitor.into(), tags: tags.to_vec(), focused: id == 1, ..Default::default() }
    }

    fn workspaces(ids: &[u32], active: u32) -> NavigationModel {
        NavigationModel::Workspaces { workspaces: ids.iter().map(|&id| WorkspaceStatus { id, name: id.to_string(), active: id == active, occupied: true, urgent: false, layout: String::new() }).collect() }
    }

    fn tags(active: &[u32]) -> NavigationModel {
        NavigationModel::BitmaskTags { tags: (1..=9).map(|id| TagStatus { id, name: String::new(), active: active.contains(&id), occupied: true, urgent: false, client_count: 1, layout: "T".into() }).collect(), active_layout: "T".into(), keymode: "default".into() }
    }

    fn geometry(name: &str, x: i32) -> OutputGeometry {
        OutputGeometry { name: name.into(), x, y: 0, width: 1920, height: 1080, mode: None }
    }

    fn ids(list: &[Toplevel]) -> Vec<u64> {
        list.iter().map(|t| t.id).collect()
    }

    fn labels(sections: &[Section]) -> Vec<(String, Option<String>, bool, Range<usize>)> {
        sections.iter().map(|s| (s.label.to_string(), s.output.as_ref().map(ToString::to_string), s.focused, s.range())).collect()
    }

    /// Sections follow workspace order, not most-recent order; each keeps
    /// its windows most recent first; the focused workspace is marked.
    #[test]
    fn sections_follow_workspace_order_and_keep_recency_inside() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1"), window(3, "foot", "DP-1"), window(4, "mpv", "DP-1")];
        let clients = [client(1, "zed", "DP-1", &[3]), client(2, "firefox", "DP-1", &[1]), client(3, "foot", "DP-1", &[3]), client(4, "mpv", "DP-1", &[2])];
        let navigation = HashMap::from([("DP-1".to_string(), workspaces(&[1, 2, 3], 3))]);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [2, 4, 1, 3]);
        assert_eq!(
            labels(&sections),
            [("Workspace 1".into(), None, false, 0..1), ("Workspace 2".into(), None, false, 1..2), ("Workspace 3".into(), None, true, 2..4)],
            "one output: not named; workspace 3 is the focused one"
        );
    }

    /// Several outputs: left to right, each output's workspaces in order,
    /// the output named and only the focused output's workspace marked.
    #[test]
    fn several_outputs_follow_the_screen_and_name_the_output() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "HDMI-A-1"), window(3, "foot", "DP-1")];
        let clients = [client(1, "zed", "DP-1", &[2]), client(2, "firefox", "HDMI-A-1", &[1]), client(3, "foot", "DP-1", &[1])];
        let navigation = HashMap::from([("DP-1".to_string(), workspaces(&[1, 2], 2)), ("HDMI-A-1".to_string(), workspaces(&[1, 2], 1))]);
        // HDMI-A-1 sits left of DP-1.
        let positions = [geometry("DP-1", 1920), geometry("HDMI-A-1", 0)];
        let places = Places { clients: &clients, navigation: &navigation, positions: &positions, focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [2, 3, 1]);
        assert_eq!(
            labels(&sections),
            [
                ("Workspace 1".into(), Some("HDMI-A-1".into()), false, 0..1),
                ("Workspace 1".into(), Some("DP-1".into()), false, 1..2),
                ("Workspace 2".into(), Some("DP-1".into()), true, 2..3),
            ],
            "HDMI-A-1's shown workspace isn't the focused one: you're on DP-1"
        );
    }

    /// MangoWM: a window on tags 2 and 5 is listed once, under tag 2, so
    /// cycling never meets it twice; KWin's "all desktops" the same.
    #[test]
    fn a_window_on_several_tags_is_listed_once_under_its_lowest() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1"), window(3, "foot", "DP-1")];
        let clients = [client(1, "zed", "DP-1", &[5, 2]), client(2, "firefox", "DP-1", &[5]), client(3, "foot", "DP-1", &[9, 1, 5])];
        let navigation = HashMap::from([("DP-1".to_string(), tags(&[2, 5]))]);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [3, 1, 2], "each window exactly once");
        assert_eq!(labels(&sections), [("Tag 1".into(), None, false, 0..1), ("Tag 2".into(), None, true, 1..2), ("Tag 5".into(), None, true, 2..3)], "both viewed tags are marked");
    }

    /// Windows the compositor can't place (no client, no tags, a workspace
    /// not in the model) end up in "Other", last, never dropped.
    #[test]
    fn windows_without_a_known_workspace_go_to_other() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1"), window(3, "foot", "DP-1"), window(4, "mpv", "DP-1")];
        // zed: a special workspace (no tags); firefox: unknown to the
        // compositor; foot: workspace 7 isn't in the model; mpv: placed.
        let clients = [client(1, "zed", "DP-1", &[]), client(3, "foot", "DP-1", &[7]), client(4, "mpv", "DP-1", &[2])];
        let navigation = HashMap::from([("DP-1".to_string(), workspaces(&[1, 2], 1))]);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [4, 1, 2, 3]);
        assert_eq!(labels(&sections), [("Workspace 2".into(), None, false, 0..1), ("Other".into(), None, false, 1..4)]);
        // A compositor that places nothing at all (River, DriftWM, labwc, Jay with the plain rule).
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1")];
        let none = HashMap::new();
        let sections = group(&mut list, &Places { clients: &[], navigation: &none, positions: &[], focused_output: None }, false);
        assert_eq!(labels(&sections), [("Other".into(), None, false, 0..2)]);
    }

    /// With "This workspace only" its filter already chose the windows:
    /// they form one section, the focused workspace, whatever else is known.
    #[test]
    fn this_workspace_only_shows_one_section() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1"), window(3, "foot", "DP-1")];
        let clients = [client(1, "zed", "DP-1", &[2]), client(2, "firefox", "DP-1", &[]), client(3, "foot", "DP-1", &[2, 3])];
        let navigation = HashMap::from([("DP-1".to_string(), tags(&[2, 3]))]);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, true);
        assert_eq!(ids(&list), [1, 2, 3], "order untouched");
        assert_eq!(labels(&sections), [("Tag 2, Tag 3".into(), None, true, 0..3)]);
        let none = HashMap::new();
        let sections = group(&mut list, &Places { clients: &[], navigation: &none, positions: &[], focused_output: None }, true);
        assert_eq!(labels(&sections), [("This workspace".into(), None, true, 0..3)]);
        assert!(group(&mut Vec::new(), &places, true).is_empty() && group(&mut Vec::new(), &places, false).is_empty());
    }

    /// "This workspace only" with "All displays" on two outputs: each
    /// output's shown workspace is its own section under its own label,
    /// never all of them under the focused output's. A window on a hidden
    /// and a shown tag goes under the shown one. With every window on the
    /// output you're on it is still one section.
    #[test]
    fn this_workspace_only_on_several_outputs_labels_each_output() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "HDMI-A-1"), window(3, "foot", "DP-1"), window(4, "mpv", "HDMI-A-1")];
        let clients = [client(1, "zed", "DP-1", &[2]), client(2, "firefox", "HDMI-A-1", &[5]), client(3, "foot", "DP-1", &[2]), client(4, "mpv", "HDMI-A-1", &[1, 5])];
        let navigation = HashMap::from([("DP-1".to_string(), tags(&[2])), ("HDMI-A-1".to_string(), tags(&[5]))]);
        let positions = [geometry("DP-1", 0), geometry("HDMI-A-1", 1920)];
        let places = Places { clients: &clients, navigation: &navigation, positions: &positions, focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, true);
        assert_eq!(ids(&list), [1, 3, 2, 4]);
        assert_eq!(
            labels(&sections),
            [("Tag 2".into(), Some("DP-1".into()), true, 0..2), ("Tag 5".into(), Some("HDMI-A-1".into()), false, 2..4)],
            "HDMI-A-1's windows under its own shown tag, mpv under tag 5 (shown), not tag 1"
        );
        // Only the focused output's windows: one section, as before.
        let mut here = vec![window(1, "zed", "DP-1"), window(3, "foot", "DP-1")];
        let sections = group(&mut here, &places, true);
        assert_eq!(labels(&sections), [("Tag 2".into(), Some("DP-1".into()), true, 0..2)]);
        // Grouping without the filter still lists mpv under its lowest tag.
        let mut all = vec![window(4, "mpv", "HDMI-A-1")];
        assert_eq!(labels(&group(&mut all, &places, false)), [("Tag 1".into(), Some("HDMI-A-1".into()), false, 0..1)]);
    }

    /// The compositor's model keeps an unplugged output; with the outputs
    /// measured, only those count: one screen left reads as one screen
    /// (no output names, its workspace the focused one).
    #[test]
    fn an_unplugged_output_is_left_out() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "DP-1")];
        let clients = [client(1, "zed", "DP-1", &[2]), client(2, "firefox", "DP-1", &[1])];
        let navigation = HashMap::from([("DP-1".to_string(), workspaces(&[1, 2], 2)), ("HDMI-A-1".to_string(), workspaces(&[1], 1))]);
        let positions = [geometry("DP-1", 0)];
        let places = Places { clients: &clients, navigation: &navigation, positions: &positions, focused_output: None };
        let sections = group(&mut list, &places, false);
        assert_eq!(labels(&sections), [("Workspace 1".into(), None, false, 0..1), ("Workspace 2".into(), None, true, 1..2)]);
        let sections = group(&mut list, &places, true);
        assert_eq!(labels(&sections), [("Workspace 2".into(), None, true, 0..2)]);
        // Nothing measured yet (or no name in common): the model is all there is.
        let unmeasured = Places { positions: &[], ..places };
        assert_eq!(output_order(unmeasured.navigation, unmeasured.positions), ["DP-1", "HDMI-A-1"]);
        assert_eq!(output_order(&navigation, &[geometry("eDP-1", 0)]), ["DP-1", "HDMI-A-1"]);
    }

    /// Output names from different sources match as the overlays match
    /// them, ignoring case: "DP-1" measured, "dp-1" in the model and on the
    /// client still group, in screen order, with the focus found.
    #[test]
    fn output_names_match_whatever_their_case() {
        let mut list = vec![window(1, "zed", "DP-1"), window(2, "firefox", "hdmi-a-1")];
        let clients = [client(1, "zed", "dp-1", &[2]), client(2, "firefox", "HDMI-A-1", &[1])];
        let navigation = HashMap::from([("dp-1".to_string(), workspaces(&[1, 2], 2)), ("HDMI-A-1".to_string(), workspaces(&[1], 1))]);
        // DP-1 measured left of HDMI-A-1 (by name alone it would come
        // second), both under other spellings.
        let positions = [geometry("DP-1", 0), geometry("hdmi-a-1", 1920)];
        let places = Places { clients: &clients, navigation: &navigation, positions: &positions, focused_output: Some("DP-1 ") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [1, 2]);
        assert_eq!(labels(&sections), [("Workspace 2".into(), Some("dp-1".into()), true, 0..1), ("Workspace 1".into(), Some("HDMI-A-1".into()), false, 1..2)]);
        // "This workspace only": DP-1's window is on the focused output.
        let mut here = vec![window(1, "zed", "DP-1")];
        assert_eq!(labels(&group(&mut here, &places, true)), [("Workspace 2".into(), Some("dp-1".into()), true, 0..1)]);
    }

    /// Two windows with one title get one client each: the focused window
    /// the focused client, the other one the other.
    #[test]
    fn same_titled_windows_are_matched_once_each() {
        let mut list = vec![window(1, "foot", "DP-1"), window(2, "foot", "DP-1")];
        list[1].title = list[0].title.clone();
        let mut background = client(2, "foot", "DP-1", &[1]);
        background.title = list[0].title.clone();
        let clients = [background, client(1, "foot", "DP-1", &[2])];
        let navigation = HashMap::from([("DP-1".to_string(), workspaces(&[1, 2], 2))]);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(ids(&list), [2, 1]);
        assert_eq!(labels(&sections), [("Workspace 1".into(), None, false, 0..1), ("Workspace 2".into(), None, true, 1..2)]);
        // Neither focused: nothing tells them apart but that each client
        // is used once, so the second window gets the second client.
        let mut list = vec![window(2, "foot", "DP-1"), window(3, "foot", "DP-1")];
        list[1].title = list[0].title.clone();
        let (first, mut second) = (client(2, "foot", "DP-1", &[1]), client(3, "foot", "DP-1", &[2]));
        second.title = first.title.clone();
        let clients = [first, second];
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let sections = group(&mut list, &places, false);
        assert_eq!(labels(&sections), [("Workspace 1".into(), None, false, 0..1), ("Workspace 2".into(), None, true, 1..2)], "one window per client, not both on the first");
    }

    #[test]
    fn named_workspaces_show_their_names() {
        assert_eq!(workspace_label(3, "", 0), "Workspace 3");
        assert_eq!(workspace_label(3, "3", 0), "Workspace 3");
        assert_eq!(workspace_label(3, " web ", 0), "Workspace 3 · web");
        assert_eq!(workspace_label(mandara_compositor::UNNUMBERED_ID_BASE + 4, "mail", 1), "mail");
        assert_eq!(workspace_label(mandara_compositor::UNNUMBERED_ID_BASE, "", 1), "Workspace 2");
    }

    /// Closing a window from the switcher shrinks its section and moves
    /// the later ones up; an emptied section goes.
    #[test]
    fn removing_a_window_keeps_the_sections_consistent() {
        let section = |start, len| Section { label: "x".into(), output: None, focused: false, start, len };
        let mut sections = vec![section(0, 2), section(2, 1), section(3, 2)];
        remove(&mut sections, 1);
        assert_eq!(sections.iter().map(Section::range).collect::<Vec<_>>(), [0..1, 1..2, 2..4]);
        remove(&mut sections, 1);
        assert_eq!(sections.iter().map(Section::range).collect::<Vec<_>>(), [0..1, 1..3]);
        remove(&mut sections, 9);
        assert_eq!(sections.len(), 2, "an index past the end changes nothing");
    }

    /// Positions walk the sections in list order: stepping one window at a
    /// time crosses into the next section's first card.
    #[test]
    fn the_grid_places_each_window_once_in_section_order() {
        let section = |start, len| Section { label: "x".into(), output: None, focused: false, start, len };
        let sections = [section(0, 3), section(3, 1)];
        let grid = Grid { cols: 2, card_w: 100.0, card_h: 50.0, gap: 10.0, width: 210.0, rtl: false };
        let at = |i| grid.slot(&sections, i).unwrap();
        assert_eq!(at(0), (0.0, HEADER_H));
        assert_eq!(at(1), (110.0, HEADER_H));
        assert_eq!(at(2), (0.0, HEADER_H + 60.0), "wraps within its section");
        let second = HEADER_H + 110.0 + SECTION_GAP;
        assert_eq!(at(3), (0.0, second + HEADER_H), "the next section starts below its own header");
        assert_eq!(grid.slot(&sections, 4), None);
        assert_eq!(grid.height(&sections), second + HEADER_H + 50.0);
        let rtl = Grid { rtl: true, ..grid };
        assert_eq!(rtl.slot(&sections, 0).unwrap(), (110.0, HEADER_H), "right to left: the first card on the right");
        assert_eq!(rtl.slot(&sections, 1).unwrap(), (0.0, HEADER_H));
        assert_eq!(grid.height(&[]), 0.0);
    }

    #[test]
    fn scrolling_keeps_the_selection_in_view() {
        assert_eq!(scroll_for(500.0, 100.0, 400.0, 600.0), 0.0, "everything fits");
        assert_eq!(scroll_for(0.0, 100.0, 1000.0, 400.0), 0.0);
        assert_eq!(scroll_for(500.0, 100.0, 1000.0, 400.0), 350.0, "centred");
        assert_eq!(scroll_for(900.0, 100.0, 1000.0, 400.0), 600.0, "never past the end");
    }
}
