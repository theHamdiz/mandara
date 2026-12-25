//! Pinnacle's outputs, tags and windows as Mandara shows them, independent
//! of the connection.
//!
//! Pinnacle numbers tags with one counter for the whole session, starting
//! at 0 and again after every config reload; what people see is each
//! output's own list of named tags. So a tag's number here is its place in
//! its output's list, from 1, and the list may be any length.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};

use super::messages::{MODE_FLOATING, MODE_FULLSCREEN};
use crate::{ClientInfo, MonitorInfo, NavigationModel, TagStatus};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub focused: bool,
    /// Its tags, in order.
    pub tags: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub title: String,
    pub app_id: String,
    pub focused: bool,
    /// `LayoutMode`.
    pub mode: i32,
    pub tags: Vec<u32>,
    pub rect: Option<(i32, i32, i32, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// By name.
    pub outputs: Vec<Output>,
    pub tags: BTreeMap<u32, Tag>,
    pub windows: BTreeMap<u32, Window>,
}

impl State {
    fn output_of(&self, tag: u32) -> Option<(&Output, u32)> {
        self.outputs.iter().find_map(|o| o.tags.iter().zip(1u32..).find(|(id, _)| **id == tag).map(|(_, number)| (o, number)))
    }

    /// Whether any of the window's tags is on screen.
    pub fn visible(&self, window: &Window) -> bool {
        window.tags.iter().any(|tag| self.tags.get(tag).is_some_and(|tag| tag.active))
    }

    pub fn navigation(&self) -> Vec<(String, NavigationModel)> {
        self.outputs
            .iter()
            .map(|output| {
                let tags = output
                    .tags
                    .iter()
                    .zip(1u32..)
                    .map(|(key, id)| {
                        let tag = self.tags.get(key).cloned().unwrap_or_default();
                        let windows = self.windows.values().filter(|w| w.tags.contains(key)).count();
                        TagStatus {
                            id,
                            name: if tag.name == id.to_string() { String::new() } else { tag.name },
                            active: tag.active,
                            occupied: windows > 0,
                            urgent: false,
                            client_count: u32::try_from(windows).unwrap_or(u32::MAX),
                            layout: String::new(),
                        }
                    })
                    .collect();
                (output.name.clone(), NavigationModel::BitmaskTags { tags, active_layout: String::new(), keymode: String::new() })
            })
            .collect()
    }

    fn client(&self, id: u32, window: &Window) -> ClientInfo {
        let output = window.tags.iter().find_map(|tag| self.output_of(*tag)).map(|(output, _)| output);
        ClientInfo {
            id: u64::from(id),
            title: window.title.clone(),
            app_id: window.app_id.clone(),
            monitor: output.map(|o| o.name.clone()).unwrap_or_default(),
            tags: output.map(|o| o.tags.iter().zip(1u32..).filter(|(key, _)| window.tags.contains(key)).map(|(_, number)| number).collect()).unwrap_or_default(),
            focused: window.focused,
            floating: window.mode == MODE_FLOATING,
            fullscreen: window.mode == MODE_FULLSCREEN,
            geometry: window.rect,
            ..Default::default()
        }
    }

    pub fn clients(&self) -> Vec<ClientInfo> {
        self.windows.iter().map(|(id, w)| self.client(*id, w)).collect()
    }

    pub fn focused(&self) -> Option<ClientInfo> {
        self.windows.iter().find(|(_, w)| w.focused).map(|(id, w)| self.client(*id, w))
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        self.outputs
            .iter()
            .filter(|o| o.width > 0 && o.height > 0)
            .map(|o| MonitorInfo { name: o.name.clone(), x: o.x, y: o.y, width: o.width, height: o.height, scale: o.scale, active: o.focused })
            .collect()
    }

    /// Pinnacle's id of tag `number` on `monitor` (the focused one when
    /// empty).
    pub fn tag(&self, monitor: &str, number: u32) -> Result<u32> {
        let output = if monitor.is_empty() { self.outputs.iter().find(|o| o.focused).or(self.outputs.first()) } else { self.outputs.iter().find(|o| o.name == monitor) };
        let index = usize::try_from(number).ok().and_then(|n| n.checked_sub(1));
        output.zip(index).and_then(|(o, i)| o.tags.get(i).copied()).ok_or_else(|| anyhow!("{}", mandara_i18n::t("Workspace not found")))
    }

    /// A window (the focused one for `None`) and the id of tag `number` on
    /// its own output.
    pub fn window_tag(&self, client: Option<u64>, number: u32) -> Result<(u32, u32)> {
        let id = match client {
            Some(id) => u32::try_from(id).ok().filter(|id| self.windows.contains_key(id)),
            None => self.windows.iter().find(|(_, w)| w.focused).map(|(id, _)| *id),
        };
        let id = id.ok_or_else(|| anyhow!("{}", mandara_i18n::t("The window is no longer available")))?;
        let monitor = self.windows[&id].tags.iter().find_map(|tag| self.output_of(*tag)).map(|(o, _)| o.name.as_str()).unwrap_or_default();
        Ok((id, self.tag(monitor, number)?))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Two outputs whose tags share one counter that starts at 0.
    pub(in super::super) fn fixture() -> State {
        let output = |name: &str, x, focused, tags: Vec<u32>| Output { name: name.into(), x, y: 0, width: 1920, height: 1080, scale: 1.5, focused, tags };
        let mut tags: BTreeMap<u32, Tag> = (0..12).map(|id| (id, Tag { name: (id + 1).to_string(), active: id == 1 || id == 10 })).collect();
        tags.insert(20, Tag { name: "web".into(), active: true });
        tags.insert(21, Tag { name: "2".into(), active: false });
        let window = |app: &str, focused, mode, tags: &[u32]| Window { title: app.into(), app_id: app.into(), focused, mode, tags: tags.to_vec(), rect: Some((0, 0, 10, 10)) };
        State {
            outputs: vec![output("DP-1", 0, true, (0..12).collect()), output("DP-2", 1920, false, vec![20, 21])],
            tags,
            windows: BTreeMap::from([(0, window("foot", true, 1, &[1, 10])), (3, window("zed", false, MODE_FLOATING, &[21])), (4, window("lost", false, 1, &[]))]),
        }
    }

    fn shown(model: &NavigationModel) -> Vec<(u32, String, bool, u32)> {
        let NavigationModel::BitmaskTags { tags, .. } = model else { panic!("tags expected") };
        tags.iter().map(|t| (t.id, t.name.clone(), t.active, t.client_count)).collect()
    }

    #[test]
    fn tags_are_numbered_per_output_and_only_real_names_are_kept() {
        let nav = fixture().navigation();
        let first = shown(&nav[0].1);
        assert_eq!(first.len(), 12, "more than nine tags are all there");
        assert_eq!(first[1], (2, String::new(), true, 1));
        assert_eq!(first[10], (11, String::new(), true, 1));
        assert_eq!(nav[0].1.active_ids().collect::<Vec<_>>(), [2, 11], "several at once");
        assert_eq!(shown(&nav[1].1), [(1, "web".into(), true, 0), (2, String::new(), false, 1)]);
    }

    #[test]
    fn windows_carry_every_tag_and_their_output() {
        let state = fixture();
        let clients = state.clients();
        assert_eq!((clients[0].id, clients[0].monitor.as_str(), clients[0].tags.as_slice()), (0, "DP-1", &[2, 11][..]));
        assert_eq!((clients[1].monitor.as_str(), clients[1].tags.as_slice(), clients[1].floating), ("DP-2", &[2][..], true));
        assert!(clients[2].monitor.is_empty() && clients[2].tags.is_empty());
        assert_eq!(state.focused().unwrap().id, 0);
        assert!(state.visible(&state.windows[&0]) && !state.visible(&state.windows[&3]));
        assert!(state.monitors()[0].active && state.monitors()[1].x == 1920);
    }

    #[test]
    fn numbers_resolve_on_the_output_asked_for() {
        let state = fixture();
        assert_eq!(state.tag("DP-2", 1).unwrap(), 20);
        assert_eq!(state.tag("", 12).unwrap(), 11, "the focused output");
        for (monitor, number) in [("DP-2", 3), ("DP-1", 0), ("DP-9", 1)] {
            assert!(state.tag(monitor, number).is_err());
        }
        assert_eq!(state.window_tag(None, 1).unwrap(), (0, 0));
        assert_eq!(state.window_tag(Some(3), 1).unwrap(), (3, 20), "on the window's own output");
        assert_eq!(state.window_tag(Some(4), 1).unwrap(), (4, 0), "an untagged window goes to the focused output");
        assert!(state.window_tag(Some(99), 1).is_err());
    }
}
