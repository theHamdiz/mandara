//! The Wayland object of dwl's `ipc` patch, `zdwl_ipc_manager_v2`.
//!
//! The manager says how many tags there are and names the layouts, then
//! gives one object per output. An output's events are a batch that counts
//! as of its `frame`. `set_tags` shows a set of tags (asking for the *other*
//! tag set keeps the previous view for dwl's "last view" key, as dwl's own
//! `view` does); `set_client_tags` changes the output's focused window: the
//! tags kept, then the tags flipped. dwl ignores a request that would leave
//! no tag at all.
//!
//! A patched dwl announces the manager twice; one is enough.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use super::{MAX_TAGS, Output, Tag, View, tag_bit};

pub mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/mandara-dwl-ipc.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/mandara-dwl-ipc.xml");
}

pub use protocol::zdwl_ipc_manager_v2::{self as manager, ZdwlIpcManagerV2};
pub use protocol::zdwl_ipc_output_v2::{self as output, ZdwlIpcOutputV2};

pub const VERSION: u32 = 2;
/// `tag.state` bits.
const TAG_ACTIVE: u32 = 1;
const TAG_URGENT: u32 = 2;
/// Layouts kept from the manager: far past any real config.
const MAX_LAYOUTS: usize = 64;

/// Reads the display's globals and nothing else.
struct Probe;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

/// Whether this display offers the patch's object.
pub fn offered() -> bool {
    let Ok(conn) = Connection::connect_to_env() else { return false };
    let Ok((globals, _)) = registry_queue_init::<Probe>(&conn) else { return false };
    globals.contents().with_list(|list| list.iter().any(|g| g.interface == ZdwlIpcManagerV2::interface().name))
}

/// What the bar can ask of dwl.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Show one tag.
    View(u32),
    /// Add a tag to what is shown, or take it away.
    ToggleView(u32),
    /// Put the focused window on one tag.
    Move(u32),
    /// Put the focused window on a tag as well, or take it off.
    ToggleTag(u32),
    NextLayout,
}

/// A request as it goes to one output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    SetTags { mask: u32, other_set: bool },
    SetClientTags { keep: u32, flip: u32 },
    SetLayout(u32),
}

/// What `ask` means for `output` now; `None` when there is nothing to do.
pub fn plan(ask: Ask, output: &Output, layouts: usize) -> Result<Option<Request>> {
    Ok(Some(match ask {
        Ask::View(tag) => Request::SetTags { mask: tag_bit(tag)?, other_set: true },
        // The last tag shown stays: dwl never shows none.
        Ask::ToggleView(tag) => match output.shown() ^ tag_bit(tag)? {
            0 => return Ok(None),
            mask => Request::SetTags { mask, other_set: false },
        },
        Ask::Move(tag) => Request::SetClientTags { keep: 0, flip: tag_bit(tag)? },
        Ask::ToggleTag(tag) => Request::SetClientTags { keep: u32::MAX, flip: tag_bit(tag)? },
        Ask::NextLayout => {
            let count = u32::try_from(layouts).unwrap_or_default();
            if count < 2 {
                return Ok(None);
            }
            Request::SetLayout(output.layout.map_or(0, |at| (at + 1) % count))
        }
    }))
}

/// The bound manager and what it and its outputs have said.
pub struct Ipc {
    manager: ZdwlIpcManagerV2,
    handles: BTreeMap<u32, ZdwlIpcOutputV2>,
    state: Report,
}

/// The state behind [`Ipc`], by `wl_output` id: fed by the Wayland handlers
/// and by the tests.
#[derive(Default)]
pub struct Report {
    tags: usize,
    layouts: Vec<String>,
    pending: BTreeMap<u32, Output>,
    current: BTreeMap<u32, Output>,
}

impl Report {
    pub fn manager_event(&mut self, event: manager::Event) {
        match event {
            manager::Event::Tags { amount } => self.tags = amount.min(MAX_TAGS) as usize,
            manager::Event::Layout { name } if self.layouts.len() < MAX_LAYOUTS => self.layouts.push(name),
            manager::Event::Layout { .. } => {}
        }
    }

    /// Whether the event completed a batch that changed something.
    pub fn output_event(&mut self, id: u32, event: output::Event) -> bool {
        use output::Event;
        let o = self.pending.entry(id).or_default();
        match event {
            Event::Active { active } => o.selected = active != 0,
            Event::Tag { tag, state, clients, focused } if tag < MAX_TAGS => {
                let at = tag as usize;
                if o.tags.len() <= at {
                    o.tags.resize(at + 1, Tag::default());
                }
                o.tags[at] = Tag { active: state & TAG_ACTIVE != 0, occupied: clients > 0, urgent: state & TAG_URGENT != 0, clients, focused: focused != 0 };
            }
            Event::Layout { layout } => o.layout = Some(layout),
            Event::Title { title } => o.title = title,
            Event::Appid { appid } => o.app_id = appid,
            Event::LayoutSymbol { layout } => o.symbol = layout,
            Event::Fullscreen { is_fullscreen } => o.fullscreen = is_fullscreen != 0,
            Event::Floating { is_floating } => o.floating = is_floating != 0,
            Event::FocusedGeometry { x, y, width, height } => o.geometry = (width > 0 && height > 0).then_some((x, y, width, height)),
            Event::Frame => {
                let changed = self.current.get(&id) != Some(o);
                if changed {
                    self.current.insert(id, o.clone());
                }
                return changed;
            }
            // dwl's own bar: nothing to do with Mandara's.
            Event::Tag { .. } | Event::ToggleVisibility => {}
        }
        false
    }

    pub fn gone(&mut self, id: u32) {
        self.pending.remove(&id);
        self.current.remove(&id);
    }

    pub fn view<'a>(&self, name: impl Fn(u32) -> Option<&'a str>) -> View {
        View {
            outputs: self.current.iter().filter_map(|(id, o)| Some((name(*id)?.to_string(), o.clone()))).collect(),
            layouts: self.layouts.clone(),
            control: true,
            tags: self.tags,
        }
    }
}

impl Ipc {
    pub fn new(manager: ZdwlIpcManagerV2) -> Self {
        Self { manager, handles: BTreeMap::new(), state: Report::default() }
    }

    pub fn report(&mut self) -> &mut Report {
        &mut self.state
    }

    pub fn watch<S: Dispatch<ZdwlIpcOutputV2, u32> + 'static>(&mut self, output: &wl_output::WlOutput, qh: &QueueHandle<S>) {
        let id = output.id().protocol_id();
        self.handles.insert(id, self.manager.get_output(output, qh, id));
    }

    pub fn gone(&mut self, id: u32) {
        if let Some(handle) = self.handles.remove(&id) {
            handle.release();
        }
        self.state.gone(id);
    }

    /// Sends `ask` to the output `id`.
    pub fn ask(&self, id: u32, ask: Ask) -> Result<()> {
        let (Some(handle), Some(output)) = (self.handles.get(&id), self.state.current.get(&id)) else { bail!("dwl: the output is gone") };
        match plan(ask, output, self.state.layouts.len())? {
            Some(Request::SetTags { mask, other_set }) => handle.set_tags(mask, other_set.into()),
            Some(Request::SetClientTags { keep, flip }) => handle.set_client_tags(keep, flip),
            Some(Request::SetLayout(index)) => handle.set_layout(index),
            None => {}
        }
        Ok(())
    }

    /// The output `ask` is for: the one named, or the selected one.
    pub fn output(&self, id: Option<u32>) -> Result<u32> {
        id.or_else(|| self.state.current.iter().find(|(_, o)| o.selected).map(|(id, _)| *id)).ok_or_else(|| anyhow!("dwl: no output is selected"))
    }
}
