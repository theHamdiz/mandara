//! Jay's window tree. The standard protocols say which output a Jay window
//! is on but not its workspace; Jay's own `jay_compositor` answers one
//! question with the whole tree: outputs, workspaces, and every window's
//! place, state and geometry. Jay offers it only to a program started on
//! its privileged socket, so everything here is optional and the driver
//! works from the standard protocols without it.

use std::hash::{DefaultHasher, Hasher as _};

use super::state::Placed;

pub mod protocol {
    use wayland_client;
    pub mod __interfaces {
        wayland_scanner::generate_interfaces!("protocols/mandara-jay-tree.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/mandara-jay-tree.xml");
}

use protocol::jay_tree_query::{Event, JayTreeQuery};

/// `create_tree_query` arrived in 18; 31 adds the overlay workspace's mark.
pub const MIN_VERSION: u32 = 18;
pub const VERSION: u32 = 31;

const KIND_OUTPUT: u32 = 2;
const KIND_WORKSPACE: u32 = 3;
const KIND_WINDOW: u32 = 7;
const KIND_X_WINDOW: u32 = 8;

/// Windows kept from one answer: far past any real session.
const MAX_WINDOWS: usize = 4096;

/// One node being read; children inherit where they are.
#[derive(Clone, Default)]
struct Node {
    kind: u32,
    output: String,
    workspace: String,
    overlay: bool,
    window: Placed,
}

/// Reads one answer, event by event.
#[derive(Default)]
pub struct Reader {
    nodes: Vec<Node>,
    windows: Vec<Placed>,
}

impl Reader {
    /// The windows, once the answer is complete.
    pub fn event(&mut self, event: Event) -> Option<Vec<Placed>> {
        match event {
            Event::Start { kind } => {
                let parent = self.nodes.last();
                self.nodes.push(Node {
                    kind,
                    output: parent.map(|p| p.output.clone()).unwrap_or_default(),
                    workspace: parent.map(|p| p.workspace.clone()).unwrap_or_default(),
                    overlay: parent.is_some_and(|p| p.overlay),
                    window: Placed::default(),
                });
            }
            Event::End => {
                if let Some(node) = self.nodes.pop()
                    && matches!(node.kind, KIND_WINDOW | KIND_X_WINDOW)
                    && self.windows.len() < MAX_WINDOWS
                    && self.windows.iter().all(|w| w.id != node.window.id)
                {
                    self.windows.push(Placed { output: node.output, workspace: node.workspace, overlay: node.overlay, ..node.window });
                }
            }
            Event::Done | Event::NotFound => {
                self.nodes.clear();
                let mut windows = std::mem::take(&mut self.windows);
                // The tree's order follows focus and layout; the list's doesn't.
                windows.sort_by_key(|w| w.id);
                return Some(windows);
            }
            event => {
                if let Some(node) = self.nodes.last_mut() {
                    node.apply(event);
                }
            }
        }
        None
    }
}

impl Node {
    fn apply(&mut self, event: Event) {
        let window = &mut self.window;
        match event {
            Event::OutputName { name } if matches!(self.kind, KIND_OUTPUT | KIND_WORKSPACE) => self.output = name,
            Event::WorkspaceName { name } | Event::Workspace { name } => self.workspace = name,
            Event::WorkspaceType { kind } => self.overlay = kind == "overlay",
            Event::Position { x, y, width, height } => window.rect = (x, y, width, height),
            Event::ToplevelId { identifier } => window.id = window_id(&identifier),
            Event::Title { title } => window.title = title,
            Event::AppId { app_id } => window.app_id = app_id,
            Event::XClass { class } => window.app_id = class,
            Event::Floating => window.floating = true,
            Event::Visible => window.visible = true,
            Event::Urgent => window.urgent = true,
            Event::Focused { .. } => window.focused = true,
            Event::Fullscreen => window.fullscreen = true,
            _ => {}
        }
    }
}

/// Jay names windows with 24 random bytes in hex; Mandara's ids are numbers.
fn window_id(identifier: &str) -> u64 {
    identifier.get(..16).and_then(|head| u64::from_str_radix(head, 16).ok()).unwrap_or_else(|| {
        let mut hasher = DefaultHasher::new();
        hasher.write(identifier.as_bytes());
        hasher.finish()
    })
}

/// The one tree question of a connection: asked again after something
/// changed, never twice at once.
pub struct Tree {
    query: JayTreeQuery,
    asking: bool,
    stale: bool,
    reader: Reader,
}

impl Tree {
    pub fn new(query: JayTreeQuery) -> Self {
        query.set_root_display();
        query.set_recursive(1);
        Self { query, asking: false, stale: false, reader: Reader::default() }
    }

    /// Something changed: ask now, or once the running answer is in.
    pub fn refresh(&mut self) {
        if self.asking {
            self.stale = true;
        } else {
            self.asking = true;
            self.query.execute();
        }
    }

    pub fn event(&mut self, event: Event) -> Option<Vec<Placed>> {
        let windows = self.reader.event(event)?;
        self.asking = false;
        if std::mem::take(&mut self.stale) {
            self.refresh();
        }
        Some(windows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(event: fn(String) -> Event, value: &str) -> Event {
        event(value.into())
    }

    /// The shape Jay 1.15.1 answered with for a terminal in a container on
    /// the second output's workspace `1`, a floating window on `web`, and
    /// one on the overlay workspace.
    fn answer() -> Vec<Event> {
        let window = |id: &str, app: &str, more: Vec<Event>| {
            let mut events = vec![
                Event::Start { kind: KIND_WINDOW },
                Event::ToplevelId { identifier: id.into() },
                Event::Position { x: 800, y: 36, width: 800, height: 564 },
                Event::ClientId { client: vec![6, 0, 0, 0, 0, 0, 0, 0] },
                text(|title| Event::Title { title }, app),
                text(|app_id| Event::AppId { app_id }, app),
            ];
            events.extend(more);
            events.push(Event::End);
            events
        };
        let mut events = vec![
            Event::Start { kind: 1 },
            Event::Position { x: 0, y: 0, width: 1600, height: 600 },
            Event::Start { kind: KIND_OUTPUT },
            Event::Position { x: 800, y: 0, width: 800, height: 600 },
            Event::OutputName { name: "VO-HL-2".into() },
            Event::Start { kind: KIND_WORKSPACE },
            Event::WorkspaceName { name: "1".into() },
            Event::OutputName { name: "VO-HL-2".into() },
            Event::WorkspaceType { kind: "normal".into() },
            Event::Start { kind: 5 },
            Event::ToplevelId { identifier: "e60e2f9cefd1c7d0ec829e5d2d00dde0bf91994da61c1eac".into() },
            Event::Title { title: "H[foot]".into() },
        ];
        events.extend(window("f0363f09da0667802d54ef9a1054023180d4e35105786a6f", "foot", vec![Event::Visible, Event::Focused { seat: 3 }]));
        events.extend([Event::End, Event::End, Event::Start { kind: KIND_WORKSPACE }, Event::WorkspaceName { name: "web".into() }, Event::Start { kind: 4 }]);
        events.extend(window("a1363f09da0667802d54ef9a1054023180d4e35105786a6f", "browser", vec![Event::Floating, Event::Urgent, Event::Workspace { name: "web".into() }]));
        events.extend([Event::End, Event::End, Event::Start { kind: KIND_WORKSPACE }, Event::WorkspaceName { name: "scratch".into() }, Event::WorkspaceType { kind: "overlay".into() }]);
        events.extend(window("b2363f09da0667802d54ef9a1054023180d4e35105786a6f", "notes", vec![]));
        events.extend([Event::End, Event::End, Event::End]);
        events
    }

    #[test]
    fn every_window_knows_its_output_workspace_and_state() {
        let mut reader = Reader::default();
        for event in answer() {
            assert!(reader.event(event).is_none());
        }
        let windows = reader.event(Event::Done).unwrap();
        let seen: Vec<_> = windows.iter().map(|w| (w.app_id.as_str(), w.output.as_str(), w.workspace.as_str(), w.overlay)).collect();
        assert_eq!(seen, [("browser", "VO-HL-2", "web", false), ("notes", "VO-HL-2", "scratch", true), ("foot", "VO-HL-2", "1", false)]);
        assert!(windows[0].floating && windows[0].urgent && !windows[0].visible);
        assert!(windows[2].focused && windows[2].visible && windows[2].rect == (800, 36, 800, 564));
        assert_eq!(windows[2].id, 0xf036_3f09_da06_6780);
        assert!(reader.event(Event::Done).unwrap().is_empty(), "the next answer starts empty");
    }

    #[test]
    fn a_cut_or_unbalanced_answer_never_leaks_into_the_next() {
        let mut reader = Reader::default();
        reader.event(Event::End);
        reader.event(Event::Start { kind: KIND_WINDOW });
        reader.event(Event::ToplevelId { identifier: "short".into() });
        assert!(reader.event(Event::NotFound).unwrap().is_empty());
        for event in answer() {
            reader.event(event);
        }
        assert_eq!(reader.event(Event::Done).unwrap().len(), 3);
    }
}
