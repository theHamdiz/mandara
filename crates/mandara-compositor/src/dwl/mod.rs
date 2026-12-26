//! dwl: a bitmask of tags and a layout per output, set in `config.h`.
//!
//! dwl has no socket and no config file. What it tells a program depends on
//! how it was built:
//!
//! * with the widely used `ipc` patch it offers a Wayland object per output
//!   ([`ipc`]): how many tags there are, each one's state and windows, the
//!   layouts by name, and requests to view tags, retag the focused window
//!   and pick a layout. Mandara then has full control.
//! * as shipped it writes status lines to the standard input of the command
//!   it was started with (`dwl -s mandara`): each output's tags, layout and
//!   focused window ([`status`]). They can only be read. Whichever Mandara
//!   process dwl started keeps reading them for as long as it runs and
//!   passes them on ([`relay`]), so dwl never waits for a reader.
//!
//! Windows come from the standard window lists (`ext_foreign_toplevel_list_v1`
//! since dwl 0.9; `zwlr_foreign_toplevel_manager_v1` with dwl's
//! `foreign-toplevel-management` patch), read by the same connection as
//! labwc's and Jay's ([`crate::ext_workspace`]). The first of them doesn't
//! say which window is focused: that comes from dwl's own report.
//!
//! How many tags there are, and what the layout symbols look like, is each
//! person's choice in `config.h`. The status lines don't say how many tags
//! exist, so Mandara shows up to the highest one it has seen in use.
//!
//! MangoWM grew out of dwl and older versions offered the same Wayland
//! object, so the object alone never identifies dwl: the process serving the
//! display does ([`crate::detect`]).

pub mod ipc;
pub mod relay;
pub mod status;

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};

use crate::model::{NavigationModel, TagStatus};

/// The most tags a dwl can be built with (a 32-bit mask with one bit kept).
pub const MAX_TAGS: u32 = 31;

/// Shown when something needs the patch.
pub const NEEDS_PATCH: &str = mandara_i18n::tk("This needs a dwl built with its ipc patch. As shipped, dwl only reports its tags, layout and focused window.");
/// Shown while dwl reports nothing at all.
pub const NO_REPORT: &str = mandara_i18n::tk("dwl isn't sharing its tags with Mandara. Start it with dwl -s mandara, or build dwl with its ipc patch.");
/// Shown when a window that isn't focused is asked to change tags.
pub const FOCUSED_ONLY: &str = mandara_i18n::tk("dwl can only change the tags of the focused window");
/// Shown when the focused window is asked for and there is none.
pub const NO_WINDOW: &str = mandara_i18n::tk("No window is focused");
/// Shown when the next layout is asked for and there is only one.
pub const ONE_LAYOUT: &str = mandara_i18n::tk("dwl was built with only one layout");

/// One tag of one output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub active: bool,
    pub occupied: bool,
    pub urgent: bool,
    /// Windows on it; 0 when dwl only says that there are some.
    pub clients: u32,
    /// The output's focused window is on it.
    pub focused: bool,
}

/// One output as dwl reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The output dwl's keyboard focus is on.
    pub selected: bool,
    /// From tag 1.
    pub tags: Vec<Tag>,
    /// The layout's place in dwl's list (`ipc` only).
    pub layout: Option<u32>,
    /// The layout as dwl writes it (`[]=`).
    pub symbol: String,
    /// The focused window; empty without one.
    pub title: String,
    pub app_id: String,
    pub fullscreen: bool,
    pub floating: bool,
    /// Position and size of the focused window (`ipc` only).
    pub geometry: Option<(i32, i32, i32, i32)>,
}

impl Output {
    fn has_window(&self) -> bool {
        !self.title.is_empty() || !self.app_id.is_empty()
    }

    /// Whether `title`, from the window list, is the focused window's: only
    /// the start of a very long one is kept here.
    pub fn titled(&self, title: &str) -> bool {
        status::kept(&self.title) == status::kept(title)
    }

    /// The tags of the focused window, from 1.
    pub fn window_tags(&self) -> Vec<u32> {
        (1..).zip(&self.tags).filter(|(_, t)| t.focused).map(|(id, _)| id).collect()
    }

    /// The tags shown, as a mask.
    pub fn shown(&self) -> u32 {
        self.tags.iter().enumerate().filter(|(_, t)| t.active).fold(0, |mask, (i, _)| mask | 1 << i)
    }
}

/// Everything dwl reports, by output name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub outputs: BTreeMap<String, Output>,
    /// dwl's layouts, in order (`ipc` only).
    pub layouts: Vec<String>,
    /// Requests are possible (`ipc`).
    pub control: bool,
    /// How many tags dwl has (`ipc`), or the highest number seen so far.
    pub tags: usize,
}

impl View {
    pub fn navigation(&self, output: &str) -> NavigationModel {
        let empty = Output::default();
        let o = self.outputs.get(output).unwrap_or(&empty);
        let tags = (1..)
            .zip(o.tags.iter().copied().chain(std::iter::repeat(Tag::default())))
            .take(self.tags.max(o.tags.len()))
            .map(|(id, t)| TagStatus { id, name: String::new(), active: t.active, occupied: t.occupied, urgent: t.urgent, client_count: t.clients, layout: o.symbol.clone() })
            .collect();
        NavigationModel::BitmaskTags { tags, active_layout: o.symbol.clone(), keymode: String::new() }
    }

    /// The output `name`, or the selected one when empty.
    pub fn output(&self, name: &str) -> Result<(&str, &Output)> {
        if name.is_empty() {
            return self.selected().ok_or_else(|| anyhow!("dwl: no output is selected"));
        }
        let found = self.outputs.get_key_value(name).map(|(name, o)| (name.as_str(), o));
        found.ok_or_else(|| anyhow!("{}", mandara_i18n::tf("No display named {name}", &[("name", &name)])))
    }

    /// The mask of tag `id`, one this dwl has.
    pub fn tag_bit(&self, id: u32) -> Result<u32> {
        let count = u32::try_from(self.tags).unwrap_or(MAX_TAGS).min(MAX_TAGS);
        if !(1..=count).contains(&id) {
            bail!("{}", mandara_i18n::tf("dwl has no tag {tag}: its last one is {last}", &[("tag", &id), ("last", &count)]));
        }
        Ok(1 << (id - 1))
    }

    pub fn selected(&self) -> Option<(&str, &Output)> {
        self.outputs.iter().find(|(_, o)| o.selected).map(|(name, o)| (name.as_str(), o))
    }

    /// Each output's focused window, the selected output's first (so of two
    /// windows that look the same, the focused one is matched).
    pub fn focused_windows(&self) -> impl Iterator<Item = (&str, &Output)> {
        let of = move |selected: bool| self.outputs.iter().filter(move |(_, o)| o.selected == selected && o.has_window()).map(|(name, o)| (name.as_str(), o));
        of(true).chain(of(false))
    }
}

/// Whether what serves this display behaves like dwl, for a dwl under
/// another name: the process it started reads its status lines, or it offers
/// the `ipc` patch's object. Only asked when nothing says it is another
/// compositor.
pub fn running() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() && (relay::Relay::connect().is_some() || ipc::offered())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod live_tests;
