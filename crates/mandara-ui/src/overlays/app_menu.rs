//! The menu of an app in the launcher: a right click on it, or the Menu key
//! or Shift+F10 on the selected one, in every look.
//!
//! It holds, in this order, Open and New Window, the app's own desktop
//! actions, and Keep in Dock and Pin in Launcher. It is drawn by the dock's
//! item menu ([`sheet::menu_card`]) on the launcher's own surface, over
//! everything else there. Nothing of it exists until it opens.
//!
//! While it is open the arrow keys, Home, End, Enter and Esc are the menu's,
//! typing goes back to the search, and what lies behind it takes no hover,
//! click or wheel. A press anywhere else only closes it, except a right
//! click on another app, which opens that one's.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, InteractiveElement, IntoElement, Keystroke, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, ScrollHandle, ScrollEvent, StatefulInteractiveElement, Styled, Window, canvas,
};
use mandara_config::dock::DockConfig;
use mandara_core::{FrameClock, SpringConfig, SpringValue};
use mandara_i18n::t;
use mandara_theme::MandaraPalette;

use super::{Effect, Item, LauncherView, plan, prefers_focus, running_window_for};
use crate::apps::{App as DesktopApp, DesktopAction};
use crate::launcher_ext::{HitAction, action_hit};
use crate::launcher_place::Rect;
use crate::plugins::dock::sheet::{self, MENU_EDGE, MENU_W, MenuRow};
use crate::state::{config, update_config};

/// Gap between an item and the menu a key opened beside it.
const BESIDE_GAP: f32 = 6.0;
/// It drops this far into place as it opens.
const DROP_PX: f32 = 6.0;
const OPEN_SPRING: SpringConfig = SpringConfig::new(620.0, 46.0, 1.0);
/// Frames an item asked for by a key has to report where it is, before the
/// menu opens on the launcher itself.
const MEASURE_FRAMES: u8 = 4;

/// What a row does.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    Open,
    NewWindow,
    Action(DesktopAction),
    /// Keep the app in the dock, or remove it.
    Dock(bool),
    /// Pin the app at the top of the launcher, or unpin it.
    Pin(bool),
}

/// What the menu knows about an app beyond its entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Facts {
    /// Open would bring its running window forward.
    focuses: bool,
    /// Whether the dock keeps it (`None`: the dock is off).
    in_dock: Option<bool>,
    pinned: bool,
}

/// Where the menu opens.
enum Anchor {
    Pointer(f32, f32),
    /// Beside the selected item, once it reported its bounds.
    Item(Rc<Cell<Option<Bounds<Pixels>>>>),
}

pub(super) struct AppMenu {
    app: DesktopApp,
    choices: Vec<Choice>,
    rows: Vec<MenuRow>,
    anchor: Anchor,
    marked: Option<usize>,
    scroll: ScrollHandle,
    /// The card as last drawn.
    card: Option<Rect>,
    waited: u8,
    /// The result the pointer is on, in the launcher behind.
    behind: Option<usize>,
    /// A right click elsewhere: it closes unless that opens another one.
    leaving: bool,
    open: SpringValue<f32>,
    clock: FrameClock,
}

/// The app a result stands for: an app, or one of an app's actions.
pub(super) fn app_of(item: &Item) -> Option<&DesktopApp> {
    match item {
        Item::App(app) => Some(app),
        Item::Hit(hit) => match &hit.action {
            HitAction::AppAction(app, _) => Some(app),
            _ => None,
        },
        _ => None,
    }
}

/// The dock's pin that stands for desktop id `id`, the way the dock finds it
/// (`installed`: whether an app has that exact id).
fn dock_pin<'a>(dock: &'a DockConfig, id: &str, installed: impl Fn(&str) -> bool) -> Option<&'a str> {
    let of_file = |pin: &&String| mandara_config::dock::pin_file_stem(pin).is_some_and(|stem| stem.eq_ignore_ascii_case(id)) && !installed(pin);
    let at = dock.pin_index(id).map(|i| &dock.pinned[i]);
    at.or_else(|| dock.pinned.iter().find(of_file)).map(String::as_str)
}

/// The rows of `app`'s menu and what each does.
fn entries(app: &DesktopApp, facts: Facts) -> (Vec<Choice>, Vec<MenuRow>) {
    let mut choices = vec![Choice::Open];
    let mut rows = vec![MenuRow::new(t("Open"), "play")];
    let mut add = |choice: Choice, row: MenuRow| {
        choices.push(choice);
        rows.push(row);
    };
    if facts.focuses {
        add(Choice::NewWindow, MenuRow::new(t("New Window"), "plus"));
    }
    // As in the dock: the app's own New Window is left out next to ours.
    let own = app.actions.iter().filter(|a| !(facts.focuses && crate::plugins::dock::menu::is_new_window(a)));
    for (i, action) in own.enumerate() {
        let mut row = MenuRow::new(action.name.clone(), crate::bidi::dir_icon("chevron-right"));
        row.sep = i == 0;
        add(Choice::Action(action.clone()), row);
    }
    if let Some(kept) = facts.in_dock {
        let row = if kept { MenuRow::new(t("Remove from Dock"), "pin-off") } else { MenuRow::new(t("Keep in Dock"), "pin") };
        add(Choice::Dock(!kept), row.sep());
    }
    let mut row = if facts.pinned { MenuRow::new(t("Unpin from Launcher"), "bookmark") } else { MenuRow::new(t("Pin in Launcher"), "bookmark") };
    row.sep = facts.in_dock.is_none();
    add(Choice::Pin(!facts.pinned), row);
    (choices, rows)
}

/// What a row that starts something runs, and whether to start another
/// instance.
fn launch_of(app: &DesktopApp, choice: &Choice) -> Option<(Effect, bool)> {
    let own = |action: &DesktopAction| Item::Hit(action_hit(app, action));
    let (item, force) = match choice {
        Choice::Open => (Item::App(app.clone()), false),
        // The app's own way to open one, when it names it.
        Choice::NewWindow => (app.actions.iter().find(|a| crate::plugins::dock::menu::is_new_window(a)).map_or_else(|| Item::App(app.clone()), own), true),
        Choice::Action(action) => (own(action), false),
        Choice::Dock(_) | Choice::Pin(_) => return None,
    };
    Some((plan(&item, ""), force))
}

/// What a key does while the menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKey {
    Down,
    Up,
    First,
    Last,
    Run,
    Close,
    /// The search's: the menu closes and the key goes on to it.
    Search,
    Nothing,
}

fn menu_key(k: &Keystroke) -> MenuKey {
    match k.key.as_str() {
        "down" => MenuKey::Down,
        "up" => MenuKey::Up,
        "home" => MenuKey::First,
        "end" => MenuKey::Last,
        "enter" => MenuKey::Run,
        "escape" => MenuKey::Close,
        _ if opens_menu(k) => MenuKey::Close,
        "tab" | "left" | "right" => MenuKey::Nothing,
        "backspace" | "delete" => MenuKey::Search,
        _ if k.modifiers.control || k.key_char.is_some() => MenuKey::Search,
        _ => MenuKey::Nothing,
    }
}

/// The Menu key and Shift+F10.
pub(super) fn opens_menu(k: &Keystroke) -> bool {
    let m = &k.modifiers;
    !m.control && !m.alt && !m.platform && ((k.key == "menu" && !m.shift) || (k.key == "f10" && m.shift))
}

/// The row a key moves the mark to in a menu of `n`, round its ends.
fn step(marked: Option<usize>, n: usize, down: bool) -> usize {
    match marked {
        Some(i) if down => (i + 1) % n,
        Some(i) => (i + n - 1) % n,
        None if down => 0,
        None => n - 1,
    }
}

/// The top left corner of a `w` × `h` menu opened at the pointer: towards
/// the reading end and down, turned round where the screen ends.
fn at_pointer((x, y): (f32, f32), (w, h): (f32, f32), screen: (f32, f32), rtl: bool) -> (f32, f32) {
    let (right, left) = (x, x - w);
    let left_fits = left >= MENU_EDGE;
    let right_fits = right + w + MENU_EDGE <= screen.0;
    let left_first = if rtl { left_fits || !right_fits } else { !right_fits };
    let top = if y + h + MENU_EDGE > screen.1 { y - h } else { y };
    on_screen((if left_first { left } else { right }, top), (w, h), screen)
}

/// The top left corner of a `w` × `h` menu beside `item`: past its reading
/// end, else before it, else over its end; level with its top, or with its
/// bottom near the screen's.
fn beside(item: Rect, (w, h): (f32, f32), screen: (f32, f32), rtl: bool) -> (f32, f32) {
    let right = Some(item.right() + BESIDE_GAP).filter(|x| x + w + MENU_EDGE <= screen.0);
    let left = Some(item.x - BESIDE_GAP - w).filter(|x| *x >= MENU_EDGE);
    let x = if rtl { left.or(right).unwrap_or(item.x) } else { right.or(left).unwrap_or(item.right() - w) };
    let y = if item.y + h + MENU_EDGE > screen.1 { item.bottom() - h } else { item.y };
    on_screen((x, y), (w, h), screen)
}

fn on_screen((x, y): (f32, f32), (w, h): (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    let keep = |at: f32, size: f32, room: f32| at.clamp(MENU_EDGE, (room - size - MENU_EDGE).max(MENU_EDGE));
    (keep(x, w, screen.0), keep(y, h, screen.1))
}

fn contains(card: Rect, at: Point<Pixels>, slack: f32) -> bool {
    crate::dismiss::Rect::new(card.x, card.y, card.w, card.h).contains(at.x.into(), at.y.into(), slack)
}

impl AppMenu {
    fn new(app: DesktopApp, facts: Facts, anchor: Anchor) -> Self {
        let (choices, rows) = entries(&app, facts);
        // A key goes on from the first row; the pointer marks its own.
        let marked = matches!(anchor, Anchor::Item(_)).then_some(0);
        Self {
            app,
            choices,
            rows,
            anchor,
            marked,
            scroll: ScrollHandle::new(),
            card: None,
            waited: 0,
            behind: None,
            leaving: false,
            open: SpringValue::new(0.0, OPEN_SPRING),
            clock: FrameClock::new(),
        }
    }

    fn mark(&mut self, row: usize) {
        self.marked = Some(row);
        self.scroll.scroll_to_item(sheet::menu_child(&self.rows, row));
    }
}

impl LauncherView {
    fn app_menu_facts(&self, app: &DesktopApp, cx: &gpui::App) -> Facts {
        let cfg = config(cx).read(cx).get();
        let dock_on = crate::desktop_plugins::enabled(crate::plugins::dock::ID, cfg, cx);
        Facts {
            focuses: prefers_focus(app, cx) && running_window_for(app, cx).is_some(),
            in_dock: dock_on.then(|| self.dock_pin_of(&app.id, &cfg.dock).is_some()),
            pinned: cfg.launcher.pinned.iter().any(|p| p.eq_ignore_ascii_case(&app.id)),
        }
    }

    fn dock_pin_of<'a>(&self, id: &str, dock: &'a DockConfig) -> Option<&'a str> {
        dock_pin(dock, id, |pin| self.ctx.catalog.apps.iter().any(|a| a.id.eq_ignore_ascii_case(pin)))
    }

    /// A right click on result `index`: its app's menu at the pointer.
    pub(super) fn app_menu_at(&mut self, index: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_app_menu(index, Anchor::Pointer(at.x.into(), at.y.into()), window, cx) {
            cx.stop_propagation();
        }
    }

    /// The Menu key or Shift+F10: the selected app's menu beside it.
    pub(super) fn app_menu_for_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The Beacon bar alone shows no results.
        let shown = self.look.style != mandara_config::workflow::LauncherStyle::Beacon || self.beacon_open_results();
        if shown && self.open_app_menu(self.selected, Anchor::Item(Rc::default()), window, cx) && self.grid_active() {
            self.reveal_selected();
        }
    }

    fn open_app_menu(&mut self, index: usize, anchor: Anchor, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(app) = self.results.get(index).and_then(app_of).filter(|_| !self.closing).cloned() else {
            return false;
        };
        let facts = self.app_menu_facts(&app, cx);
        self.selected = index;
        self.leave_task = None;
        self.focus.focus(window, cx);
        self.app_menu = Some(Box::new(AppMenu::new(app, facts, anchor)));
        cx.notify();
        true
    }

    /// Closes the menu. The rows uncovered under a still pointer don't take
    /// the selection.
    pub(super) fn close_app_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.app_menu.take().is_some();
        if open {
            self.app_menu_hold = true;
            cx.notify();
        }
        open
    }

    /// A press outside the launcher: closes the menu, or without one the
    /// launcher.
    pub(super) fn press_outside(&mut self, cx: &mut Context<Self>) {
        if !self.close_app_menu(cx) {
            self.close(cx);
        }
    }

    /// The pointer came onto result `index` (or left it) while the menu is
    /// open; the selection stays with the menu's app. `false` without one.
    pub(super) fn app_menu_hover(&mut self, index: usize, over: bool) -> bool {
        let Some(menu) = &mut self.app_menu else { return false };
        if over {
            menu.behind = Some(index);
        } else if menu.behind == Some(index) {
            menu.behind = None;
        }
        true
    }

    /// Whether `at` is on the menu, which counts as the launcher.
    pub(super) fn on_app_menu(&self, at: Point<Pixels>, slack: f32) -> bool {
        self.app_menu.as_ref().and_then(|m| m.card).is_some_and(|card| contains(card, at, slack))
    }

    /// The results were listed again: the menu stays with its app, which is
    /// selected, and closes when that app is gone or not what it was.
    pub(super) fn keep_app_menu(&mut self) {
        let Some(menu) = &self.app_menu else { return };
        let same = |app: &DesktopApp| app.id == menu.app.id && app.exec == menu.app.exec && app.terminal == menu.app.terminal && app.actions == menu.app.actions;
        match self.results.iter().take(self.count()).position(|item| app_of(item).is_some_and(same)) {
            Some(index) => self.selected = index,
            None => self.app_menu = None,
        }
    }

    /// Follows the settings (the dock switched on or off, the pins).
    pub(super) fn refresh_app_menu(&mut self, cx: &gpui::App) {
        let Some(mut menu) = self.app_menu.take() else { return };
        (menu.choices, menu.rows) = entries(&menu.app, self.app_menu_facts(&menu.app, cx));
        menu.marked = menu.marked.map(|row| row.min(menu.rows.len() - 1));
        self.app_menu = Some(menu);
    }

    /// A key while the menu is open; `false` leaves it to the search.
    pub(super) fn app_menu_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.app_menu else { return false };
        let n = menu.rows.len();
        match menu_key(k) {
            MenuKey::Down => menu.mark(step(menu.marked, n, true)),
            MenuKey::Up => menu.mark(step(menu.marked, n, false)),
            MenuKey::First => menu.mark(0),
            MenuKey::Last => menu.mark(n - 1),
            MenuKey::Run => {
                if let Some(row) = menu.marked {
                    self.run_app_menu(row, cx);
                }
            }
            MenuKey::Close => {
                self.close_app_menu(cx);
            }
            MenuKey::Search => {
                self.close_app_menu(cx);
                return false;
            }
            MenuKey::Nothing => {}
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn run_app_menu(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.app_menu.take() else { return };
        self.app_menu_hold = true;
        cx.notify();
        let Some(choice) = menu.choices.get(row) else { return };
        let id = &menu.app.id;
        if let Some((effect, force)) = launch_of(&menu.app, choice) {
            // Whatever was chosen counts for the app: the action's own result
            // would come before the app in the next search.
            self.launch(&format!("app:{id}"), effect, force, cx);
            return;
        }
        match *choice {
            Choice::Dock(true) => update_config(cx, |c| {
                c.dock.pin(id);
            }),
            Choice::Dock(false) => {
                let pin = self.dock_pin_of(id, &config(cx).read(cx).get().dock).map(str::to_string);
                if let Some(pin) = pin {
                    update_config(cx, |c| {
                        c.dock.unpin(&pin);
                    });
                    // As in the dock: its icon stays while it runs.
                    if running_window_for(&menu.app, cx).is_some() {
                        crate::plugins::dock::linger(id, cx);
                    }
                }
            }
            Choice::Pin(on) => self.set_pinned(id, on, cx),
            Choice::Open | Choice::NewWindow | Choice::Action(_) => {}
        }
    }

    /// Pins `id` at the top of the launcher, or unpins it.
    pub(super) fn set_pinned(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        update_config(cx, |c| {
            let pinned = &mut c.launcher.pinned;
            pinned.retain(|p| on || !p.eq_ignore_ascii_case(id));
            if on && !pinned.iter().any(|p| p.eq_ignore_ascii_case(id)) {
                pinned.push(id.to_string());
            }
        });
        self.pins_changed(cx);
    }

    /// Shows the apps after the pinned ones or their order changed.
    pub(super) fn pins_changed(&mut self, cx: &mut Context<Self>) {
        self.ctx.pinned = config(cx).read(cx).get().launcher.pinned.clone();
        // The Pinned chip comes with the first pin and goes with the last.
        self.categories = super::launcher_looks::categories(&self.ctx.catalog.apps, &self.ctx.pinned);
        self.category = self.category.filter(|c| self.categories.contains(c));
        // The first pin doesn't turn the page that is open.
        self.first_page &= self.category.is_some();
        let keep = self.selected;
        self.refilter(cx);
        self.selected = keep.min(self.results.len().saturating_sub(1));
        cx.notify();
    }

    /// Reports where the selected result `index` is to a menu opening beside
    /// it (nothing otherwise).
    pub(super) fn app_menu_probe(&self, index: usize) -> Option<AnyElement> {
        let Anchor::Item(at) = &self.app_menu.as_ref().filter(|_| index == self.selected)?.anchor else {
            return None;
        };
        let at = at.clone();
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut gpui::App| {
            if at.replace(Some(bounds)) != Some(bounds) {
                window.request_animation_frame();
            }
        };
        Some(canvas(measure, |_, (), _, _| {}).absolute().inset_0().into_any_element())
    }

    /// The open menu over the launcher, `None` while there is none.
    pub(super) fn app_menu_element(&mut self, palette: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (closing, launcher) = (self.closing, self.rect);
        let menu = self.app_menu.as_mut().filter(|_| !closing)?;
        let viewport = window.viewport_size();
        let screen = (f32::from(viewport.width), f32::from(viewport.height));
        let size = (MENU_W, sheet::menu_height(&menu.rows).min(screen.1 - MENU_EDGE * 2.0));
        let rtl = crate::bidi::rtl();
        let (x, y) = match &menu.anchor {
            Anchor::Pointer(x, y) => at_pointer((*x, *y), size, screen, rtl),
            Anchor::Item(at) => match at.get() {
                Some(item) => beside(Rect::from_bounds(item), size, screen, rtl),
                None if menu.waited < MEASURE_FRAMES => {
                    menu.waited += 1;
                    window.request_animation_frame();
                    return None;
                }
                None => beside(Rect::new(launcher.0, launcher.1, launcher.2, launcher.3), size, screen, rtl),
            },
        };
        menu.open.set_instant(config(cx).read(cx).get().panels.animation == mandara_config::surfaces::PanelAnimation::None);
        menu.open.set_target(1.0);
        let dt = menu.clock.tick(Instant::now());
        if menu.open.step(dt) {
            window.request_animation_frame();
        } else {
            menu.clock.idle();
        }
        let shown = menu.open.value().clamp(0.0, 1.0);
        let card = Rect::new(x, y, size.0, size.1);
        menu.card = Some(card);
        let marks = sheet::MenuMarks {
            row: menu.marked,
            hover: Rc::new(|this: &mut Self, row, over, cx| {
                if let Some(menu) = &mut this.app_menu
                    && over != (menu.marked == Some(row))
                {
                    menu.marked = over.then_some(row);
                    cx.notify();
                }
            }),
            scroll: menu.scroll.clone(),
        };
        let run: sheet::MenuHandler<Self> = Rc::new(|this, row, _, cx| this.run_app_menu(row, cx));
        let rect = (x, y - (1.0 - shown) * DROP_PX, size.0, size.1);
        let view = cx.entity().downgrade();
        let outside = canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let wheel = view.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && !contains(card, e.position, 0.0) {
                        let _ = view.update(cx, |this, cx| this.press_beside_app_menu(e.button, window, cx));
                    }
                });
                window.on_mouse_event(move |e: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !contains(card, e.position, 0.0) && wheel.upgrade().is_some_and(|v| v.read(cx).app_menu.is_some()) {
                        cx.stop_propagation();
                    }
                });
            },
        );
        let behind = crate::glass::behind(self.output.as_deref().unwrap_or_default(), (0.0, 0.0), palette, window, cx);
        let el = sheet::menu_card(&menu.rows, rect, Some(marks), palette, behind.as_ref(), crate::shell::frame_color(palette), run, cx)
            .role(gpui::Role::Menu)
            .opacity(shown)
            // The pointer on it is on the launcher.
            .on_mouse_move(cx.listener(|this, _: &gpui::MouseMoveEvent, _, _| {
                this.entered = true;
                this.leave_task = None;
            }))
            .child(outside.absolute());
        Some(el.into_any_element())
    }

    /// A press beside the open menu, before anything under it hears of it.
    fn press_beside_app_menu(&mut self, button: MouseButton, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.app_menu else { return };
        if button == MouseButton::Right {
            // An app under it opens its own menu in this one's place.
            menu.leaving = true;
            cx.defer_in(window, |this, _, cx| {
                if this.app_menu.as_ref().is_some_and(|m| m.leaving) {
                    this.close_app_menu(cx);
                }
            });
            return;
        }
        cx.stop_propagation();
        let behind = menu.behind.filter(|_| !self.look.ignore_mouse);
        self.close_app_menu(cx);
        if let Some(index) = behind.filter(|i| *i < self.count()) {
            self.selected = index;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlays::describe;
    use crate::overlays::tests::launcher_in_a_window;
    use gpui::{AnyWindowHandle, AppContext as _, Entity, KeyDownEvent, TestAppContext, point, px};

    const SCREEN: (f32, f32) = (1600.0, 900.0);
    const SIZE: (f32, f32) = (MENU_W, 200.0);

    fn action(id: &str, name: &str) -> DesktopAction {
        DesktopAction { id: id.into(), name: name.into(), exec: format!("fox --{id}") }
    }

    fn fox() -> DesktopApp {
        let actions = vec![action("new-window", "Neues Fenster"), action("private", "New Private Window"), action("profiles", "Open Profile Manager")];
        DesktopApp { id: "fox".into(), name: "Fox".into(), exec: "fox %u".into(), actions, ..Default::default() }
    }

    fn app(id: &str) -> DesktopApp {
        DesktopApp { id: id.into(), name: id.into(), exec: id.into(), ..Default::default() }
    }

    fn labels(rows: &[MenuRow]) -> Vec<&str> {
        rows.iter().map(|r| r.label.as_ref()).collect()
    }

    fn key(spec: &'static str) -> Keystroke {
        let mut k = Keystroke::parse(spec).unwrap();
        if k.key.chars().count() == 1 && !k.modifiers.control {
            k.key_char = Some(k.key.clone());
        }
        k
    }

    #[test]
    fn the_menu_lists_the_apps_actions_between_open_and_the_pins() {
        let (choices, rows) = entries(&fox(), Facts { focuses: false, in_dock: Some(false), pinned: false });
        // Nothing here opens a window beside Open, so the app's own does.
        assert_eq!(labels(&rows), ["Open", "Neues Fenster", "New Private Window", "Open Profile Manager", "Keep in Dock", "Pin in Launcher"]);
        assert_eq!(choices[4..], [Choice::Dock(true), Choice::Pin(true)]);
        let hairlines: Vec<bool> = rows.iter().map(|r| r.sep).collect();
        assert_eq!(hairlines, [false, true, false, false, true, false]);

        // Open brings its window forward: New Window is its own row, once.
        let (choices, rows) = entries(&fox(), Facts { focuses: true, in_dock: Some(true), pinned: true });
        assert_eq!(labels(&rows), ["Open", "New Window", "New Private Window", "Open Profile Manager", "Remove from Dock", "Unpin from Launcher"]);
        assert_eq!(choices[4..], [Choice::Dock(false), Choice::Pin(false)]);

        // No dock, no actions.
        let (_, rows) = entries(&app("plain"), Facts::default());
        assert_eq!(labels(&rows), ["Open", "Pin in Launcher"]);
        assert!(rows[1].sep);
    }

    #[test]
    fn rows_launch_as_the_launcher_does() {
        let run = |app: &DesktopApp, choice: Choice| launch_of(app, &choice).map(|(effect, force)| (describe(&effect), force));
        assert_eq!(run(&fox(), Choice::Open), Some(("app: Fox (fox %u)".into(), false)));
        assert_eq!(run(&fox(), Choice::Action(action("private", "Private"))), Some(("app action: Fox — Private (fox --private)".into(), false)));
        // Its own way to open a window, else another instance of it.
        assert_eq!(run(&fox(), Choice::NewWindow), Some(("app action: Fox — Neues Fenster (fox --new-window)".into(), true)));
        assert_eq!(run(&app("plain"), Choice::NewWindow), Some(("app: plain (plain)".into(), true)));
        assert_eq!(run(&fox(), Choice::Dock(true)), None);
        assert_eq!(run(&fox(), Choice::Pin(true)), None);
    }

    #[test]
    fn only_apps_and_their_actions_have_a_menu() {
        let hit = Item::Hit(action_hit(&fox(), &fox().actions[1]));
        assert_eq!(app_of(&hit).map(|a| a.id.as_str()), Some("fox"));
        assert_eq!(app_of(&Item::App(fox())).map(|a| a.id.as_str()), Some("fox"));
        assert!(app_of(&Item::Answer(crate::answers::answer("1+1", false).unwrap())).is_none());
        let emoji = crate::launcher_ext::emoji_hits("smile", 1).remove(0);
        assert!(app_of(&Item::Hit(emoji)).is_none());
    }

    #[test]
    fn the_docks_pin_is_found_however_it_was_saved() {
        let dock = DockConfig { pinned: vec!["Firefox".into(), "org.telegram".into(), "foo.bar.desktop".into()], ..Default::default() };
        assert_eq!(dock_pin(&dock, "firefox", |_| false), Some("Firefox"));
        assert_eq!(dock_pin(&dock, "org.telegram.desktop", |_| false), Some("org.telegram"));
        assert_eq!(dock_pin(&dock, "foo.bar", |_| false), Some("foo.bar.desktop"));
        assert_eq!(dock_pin(&dock, "foo.bar", |_| true), None, "that pin is another app's");
        assert_eq!(dock_pin(&dock, "gimp", |_| false), None);
    }

    #[test]
    fn the_menu_opens_towards_the_reading_end_and_turns_round_at_the_edges() {
        let (w, h) = SIZE;
        assert_eq!(at_pointer((400.0, 300.0), SIZE, SCREEN, false), (400.0, 300.0));
        assert_eq!(at_pointer((400.0, 300.0), SIZE, SCREEN, true), (400.0 - w, 300.0));
        assert_eq!(at_pointer((1590.0, 890.0), SIZE, SCREEN, false), (1590.0 - w, 890.0 - h));
        assert_eq!(at_pointer((10.0, 890.0), SIZE, SCREEN, true), (10.0, 890.0 - h));
        // Taller than the screen, and with no room on either side.
        assert_eq!(at_pointer((100.0, 100.0), (w, 884.0), SCREEN, false), (100.0, MENU_EDGE));
        for rtl in [false, true] {
            let (x, _) = at_pointer((100.0, 20.0), SIZE, (240.0, 900.0), rtl);
            assert_eq!(x, MENU_EDGE);
        }
    }

    #[test]
    fn a_key_opens_the_menu_beside_the_item() {
        let (w, h) = SIZE;
        let row = Rect::new(500.0, 400.0, 600.0, 52.0);
        assert_eq!(beside(row, SIZE, SCREEN, false), (1100.0 + BESIDE_GAP, 400.0));
        assert_eq!(beside(row, SIZE, SCREEN, true), (500.0 - BESIDE_GAP - w, 400.0));
        // No room past its end: before it. None on either side: over its end.
        assert_eq!(beside(Rect::new(1100.0, 400.0, 450.0, 52.0), SIZE, SCREEN, false).0, 1100.0 - BESIDE_GAP - w);
        assert_eq!(beside(Rect::new(20.0, 400.0, 1560.0, 52.0), SIZE, SCREEN, false).0, 1580.0 - w);
        assert_eq!(beside(Rect::new(20.0, 400.0, 1560.0, 52.0), SIZE, SCREEN, true).0, 20.0);
        // Near the bottom it ends with the item.
        assert_eq!(beside(Rect::new(500.0, 830.0, 600.0, 52.0), SIZE, SCREEN, false).1, 882.0 - h);
    }

    #[test]
    fn keys_are_the_menus_or_the_searchs() {
        let of = |spec: &'static str| menu_key(&key(spec));
        assert_eq!([of("down"), of("up"), of("home"), of("end")], [MenuKey::Down, MenuKey::Up, MenuKey::First, MenuKey::Last]);
        assert_eq!([of("enter"), of("escape"), of("menu"), of("shift-f10")], [MenuKey::Run, MenuKey::Close, MenuKey::Close, MenuKey::Close]);
        assert_eq!([of("a"), of("backspace"), of("ctrl-v")], [MenuKey::Search; 3]);
        assert_eq!([of("tab"), of("left"), of("f5")], [MenuKey::Nothing; 3]);
        assert!(opens_menu(&key("menu")) && opens_menu(&key("shift-f10")));
        assert!(!opens_menu(&key("f10")) && !opens_menu(&key("ctrl-shift-f10")) && !opens_menu(&key("m")));
        // Round both ends; from no row, in from either end.
        assert_eq!([step(Some(2), 3, true), step(Some(0), 3, false), step(None, 3, true), step(None, 3, false)], [0, 2, 0, 2]);
    }

    /// A launcher listing `fox`, `gimp` and a calculation, searched with "f".
    fn listed(name: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<LauncherView>) {
        let (window, launcher) = launcher_in_a_window(name, cx);
        launcher.update(cx, |v, _| {
            v.query = "f".into();
            v.caret = 1;
            v.results = vec![Item::App(fox()), Item::App(app("gimp")), Item::Answer(crate::answers::answer("1+1", false).unwrap())];
        });
        (window, launcher)
    }

    fn press(v: &mut LauncherView, spec: &'static str, window: &mut Window, cx: &mut Context<LauncherView>) {
        v.on_key(&KeyDownEvent { keystroke: key(spec), is_held: false, prefer_character_input: false }, window, cx);
    }

    fn menu_app(v: &LauncherView) -> Option<&str> {
        v.app_menu.as_ref().map(|m| m.app.id.as_str())
    }

    #[gpui::test]
    fn the_keyboard_walks_the_menu_and_goes_back_to_the_search(cx: &mut TestAppContext) {
        let (window, launcher) = listed("menu-keys", cx);
        cx.update_window(window, |_, window, cx| {
            launcher.update(cx, |v, cx| {
                v.selected = 1;
                press(v, "shift-f10", window, cx);
                assert_eq!(menu_app(v), Some("gimp"));
                let marked = |v: &LauncherView| v.app_menu.as_ref().and_then(|m| m.marked);
                assert_eq!(marked(v), Some(0));
                let last = v.app_menu.as_ref().unwrap().rows.len() - 1;
                press(v, "up", window, cx);
                assert_eq!(marked(v), Some(last), "round the end");
                press(v, "down", window, cx);
                assert_eq!(marked(v), Some(0));
                press(v, "end", window, cx);
                assert_eq!(marked(v), Some(last));
                // Esc closes the menu alone.
                press(v, "escape", window, cx);
                assert_eq!((menu_app(v), v.closing, v.selected, v.query.as_str()), (None, false, 1, "f"));
                assert!(v.app_menu_hold, "the row under a still pointer doesn't take the selection");
                // A letter goes on with the search.
                press(v, "menu", window, cx);
                assert_eq!(menu_app(v), Some("gimp"));
                press(v, "x", window, cx);
                assert_eq!((menu_app(v), v.query.as_str(), v.caret), (None, "fx", 2));
            });
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_result_that_is_no_app_has_no_menu(cx: &mut TestAppContext) {
        let (window, launcher) = listed("menu-none", cx);
        cx.update_window(window, |_, window, cx| {
            launcher.update(cx, |v, cx| {
                v.selected = 2;
                press(v, "menu", window, cx);
                assert!(v.app_menu.is_none());
                v.app_menu_at(2, point(px(10.0), px(10.0)), window, cx);
                v.app_menu_at(9, point(px(10.0), px(10.0)), window, cx);
                assert!(v.app_menu.is_none());
            });
        })
        .unwrap();
    }

    #[gpui::test]
    fn presses_beside_the_menu_close_it_alone(cx: &mut TestAppContext) {
        let (window, launcher) = listed("menu-press", cx);
        let at = point(px(10.0), px(10.0));
        cx.update_window(window, |_, window, cx| {
            launcher.update(cx, |v, cx| {
                v.app_menu_at(0, at, window, cx);
                assert_eq!((menu_app(v), v.selected), (Some("fox"), 0));
                // The rows behind don't take the selection from it.
                assert!(v.app_menu_hover(1, true));
                assert_eq!(v.selected, 0);
                // A press on the row the pointer is on selects it, no more.
                v.press_beside_app_menu(MouseButton::Left, window, cx);
                assert_eq!((menu_app(v), v.selected, v.closing), (None, 1, false));
                assert!(!v.app_menu_hover(1, false), "hovering is the list's again");
                // Outside the launcher: the menu first, then the launcher.
                v.app_menu_at(0, at, window, cx);
                v.press_outside(cx);
                assert_eq!((menu_app(v), v.closing), (None, false));
                // A right click on another app moves the menu there.
                v.app_menu_at(0, at, window, cx);
                v.press_beside_app_menu(MouseButton::Right, window, cx);
                v.app_menu_at(1, at, window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        launcher.update(cx, |v, _| assert_eq!((menu_app(v), v.selected), (Some("gimp"), 1)));
        // On anything else it only closes the menu.
        cx.update_window(window, |_, window, cx| launcher.update(cx, |v, cx| v.press_beside_app_menu(MouseButton::Right, window, cx))).unwrap();
        cx.run_until_parked();
        launcher.update(cx, |v, _| assert_eq!((menu_app(v), v.closing), (None, false)));
    }

    #[gpui::test]
    fn the_menu_stays_with_its_app_when_the_results_change(cx: &mut TestAppContext) {
        let (window, launcher) = listed("menu-results", cx);
        cx.update_window(window, |_, window, cx| {
            launcher.update(cx, |v, cx| {
                let at = point(px(10.0), px(10.0));
                v.app_menu_at(0, at, window, cx);
                // Another app came in above it.
                v.results.insert(0, Item::App(app("aaa")));
                v.selected = 0;
                v.keep_app_menu();
                assert_eq!((menu_app(v), v.selected), (Some("fox"), 1));
                // It opens in a terminal now, as the menu's Open would not.
                v.results[1] = Item::App(DesktopApp { terminal: true, ..fox() });
                v.keep_app_menu();
                assert!(v.app_menu.is_none());
                v.results[1] = Item::App(fox());
                v.app_menu_at(1, at, window, cx);
                assert_eq!(menu_app(v), Some("fox"));
                // Its actions changed, then it went.
                v.results[1] = Item::App(DesktopApp { actions: Vec::new(), ..fox() });
                v.keep_app_menu();
                assert!(v.app_menu.is_none());
                v.app_menu_at(2, at, window, cx);
                assert_eq!(menu_app(v), Some("gimp"));
                v.results.remove(2);
                v.keep_app_menu();
                assert!(v.app_menu.is_none());
            });
        })
        .unwrap();
    }

    #[gpui::test]
    fn pinning_keeps_the_launcher_open(cx: &mut TestAppContext) {
        let (window, launcher) = listed("menu-pins", cx);
        cx.update(|cx| {
            mandara_core::theme::init_theme(mandara_theme::ThemeSource::default(), true, Default::default(), cx);
            let shell = cx.new(|_| crate::state::ShellState::default());
            cx.set_global(crate::state::GlobalShell(shell));
        });
        cx.update_window(window, |_, window, cx| {
            launcher.update(cx, |v, cx| {
                let mut choose = |v: &mut LauncherView, index: usize, want: Choice, cx: &mut Context<LauncherView>| {
                    v.results = vec![Item::App(fox()), Item::App(app("gimp"))];
                    v.app_menu_at(index, point(px(10.0), px(10.0)), window, cx);
                    let row = v.app_menu.as_ref().unwrap().choices.iter().position(|c| *c == want).unwrap();
                    v.run_app_menu(row, cx);
                    assert!(v.app_menu.is_none() && !v.closing);
                };
                let dock = |cx: &gpui::App| config(cx).read(cx).get().dock.is_pinned("gimp");
                choose(v, 1, Choice::Dock(true), cx);
                assert!(dock(cx));
                choose(v, 1, Choice::Dock(false), cx);
                assert!(!dock(cx));
                let pinned = |cx: &gpui::App| config(cx).read(cx).get().launcher.pinned.clone();
                choose(v, 1, Choice::Pin(true), cx);
                assert_eq!((pinned(cx), v.ctx.pinned.clone()), (vec!["gimp".to_string()], vec!["gimp".to_string()]));
                choose(v, 1, Choice::Pin(false), cx);
                assert!(pinned(cx).is_empty() && v.ctx.pinned.is_empty());
            });
        })
        .unwrap();
    }

    /// The page the grid opened on makes way for every app once something is
    /// typed and comes back with an empty field; a picked chip stays.
    #[gpui::test]
    fn typing_leaves_the_page_the_grid_opened_on(cx: &mut TestAppContext) {
        use crate::overlays::launcher_looks::GridFilter::Pinned;
        let (_, launcher) = launcher_in_a_window("first-page", cx);
        launcher.update(cx, |v, cx| {
            v.category = Some(Pinned);
            assert!(v.first_page);
            assert_eq!(v.page(), Some(Pinned));
            v.query = "f".into();
            assert_eq!(v.page(), None);
            v.query.clear();
            assert_eq!(v.page(), Some(Pinned));
            v.set_category(Some(Pinned), cx);
            v.query = "f".into();
            assert_eq!(v.page(), Some(Pinned), "picked");
        });
    }
}
