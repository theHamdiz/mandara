//! Per-app sandbox grants, with scoped personal overrides and a single reversible change.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

mod panel;
mod rows;
mod actions;
mod commands;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::Duration;

use gpui::{App, Entity, IntoElement as _, px, size};
use mandara_i18n::tk;
use mandara_plugins::{PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::app_permissions::{App as InstalledApp, Backend as _, Capability, Flatpak, Session, Undo};

use super::{integration, model_view, panel_fx::ViewSet};

pub const ID: &str = "app-permissions";
/// Space for an app shelf and a focused permission detail view.
const PANEL_W: f32 = 580.0;
const PANEL_H: f32 = 680.0;
const CHIP_PX: f32 = 16.0;
/// Renders do not rescan; each opening or explicit Refresh starts one read.
const CACHE_SECONDS: u64 = 24 * 60 * 60;
const CACHE_AGE: Duration = Duration::from_secs(CACHE_SECONDS);

type Data<K, V> = Rc<RefCell<integration::Data<K, V>>>;
struct Model {
    apps: Data<(), Vec<rows::Row>>,
    session: Data<InstalledApp, Session>,
    selected: Option<InstalledApp>,
    undo: Option<Undo>,
    active: Option<Arc<AtomicBool>>,
    read_cancel: Arc<AtomicBool>,
    error: Option<String>,
    changed: Option<InstalledApp>,
    search: Option<Entity<crate::text_field::TextField>>,
    query: String,
    page: usize,
    opened: bool,
    details: bool,
    views: ViewSet,
    close_watch: Rc<Cell<bool>>,
    visibility: super::panel_fx::visibility::Visibility,
}
impl Default for Model {
    fn default() -> Self {
        Self { apps: integration::evicting(), session: integration::evicting(), selected: None, undo: None, active: None, read_cancel: Arc::default(), error: None, changed: None, search: None, query: String::new(), page: 0, opened: false, details: false, views: ViewSet::default(), close_watch: Rc::default(), visibility: Default::default() }
    }
}
impl Model {
    fn completion_target(&self) -> Option<Option<InstalledApp>> {
        self.opened.then(|| self.selected.clone())
    }
    fn cancel_reads(&mut self) {
        self.read_cancel.store(true, Ordering::Release);
        self.apps.borrow_mut().invalidate();
        self.session.borrow_mut().invalidate();
    }
    fn renew_reads(&mut self) -> Arc<AtomicBool> {
        self.cancel_reads();
        self.read_cancel = Arc::new(AtomicBool::new(false));
        self.read_cancel.clone()
    }
}
type Shared = Rc<RefCell<Model>>;
thread_local! { static MODEL: RefCell<Option<Shared>> = const { RefCell::new(None) }; }
fn model() -> Shared { MODEL.with(|slot| slot.borrow_mut().get_or_insert_with(Rc::default).clone()) }

pub(super) fn stop() {
    if let Some(model) = MODEL.with(|slot| slot.borrow_mut().take()) {
        let mut model = model.borrow_mut();
        model.read_cancel.store(true, Ordering::Release);
        if let Some(cancel) = model.active.take() { cancel.store(true, Ordering::Release); }
        model.apps.borrow_mut().clear();
        model.session.borrow_mut().clear();
        model.selected = None;
        model.search = None;
        model.query = String::new();
        model.undo = None;
        model.opened = false;
        model.visibility.clear();
        model.views = ViewSet::default();
    }
}

fn refresh(model: &Shared, force: bool, cx: &mut App) {
    let mut state = model.borrow_mut();
    if state.active.is_some() { return; }
    let cancel = state.renew_reads();
    integration::load(&state.apps, (), force, CACHE_AGE, move |_| Flatpak::default().apps(&cancel).map(|apps| apps.into_iter().map(rows::Row::new).collect()).map_err(|error| format!("{error:#}")), cx);
}

fn select(model: &Shared, app: InstalledApp, cx: &mut App) {
    let session = {
        let mut state = model.borrow_mut();
        if state.active.is_some() { return; }
        state.renew_reads();
        if state.selected.as_ref() != Some(&app) { state.error = None; }
        state.selected = Some(app.clone());
        state.details = false;
        state.session.clone()
    };
    let cancel = model.borrow().read_cancel.clone();
    integration::load(&session, app.clone(), true, CACHE_AGE, move |_| Flatpak::default().inspect(&app, &cancel).map_err(|error| format!("{error:#}")), cx);
    model.borrow().views.notify(cx);
}

use actions::{change, undo};

pub fn register(registry: &mut PluginRegistry) {
    registry.register(PluginManifest::builtin(ID, tk("App permissions"), tk("Review Flatpak app access and change personal sandbox grants with Undo"), Some(Zone::Right)).opt_in(), |window, cx, context| {
        let shared = model();
        let bar = model_view(None, |p, _, _| crate::icons::icon("shield", crate::style::bar_icon(CHIP_PX), p.primary).into_any_element(), window, cx);
        let context = context.clone();
        let view = model_view(None, move |p, window, cx| panel::render(&shared, &context, p, window, cx), window, cx);
        PluginInstance { bar: Some(bar), panel: Some(PanelSpec { view, size: Rc::new(Cell::new(size(px(PANEL_W), px(PANEL_H)))) }), ..PluginInstance::empty() }
    });
    commands::register(registry);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn action_completions_refresh_the_reopened_list_without_restoring_hidden_data() {
        let mut model = Model::default();
        let app = InstalledApp { id: "org.example.App".into(), name: "Example".into(), installation: "user".into() };
        model.opened = true;
        model.selected = Some(app.clone());
        assert_eq!(model.completion_target(), Some(Some(app)));
        model.opened = false;
        model.selected = None;
        assert_eq!(model.completion_target(), None);
        model.opened = true;
        assert_eq!(model.completion_target(), Some(None));
    }
    #[test]
    fn refresh_renews_a_cancelled_token_and_invalidates_pending_reads() {
        let mut model = Model::default();
        let previous = model.read_cancel.clone();
        previous.store(true, Ordering::Release);
        let refreshed = model.renew_reads();
        assert!(previous.load(Ordering::Acquire));
        assert!(!refreshed.load(Ordering::Acquire));
        let next = model.renew_reads();
        assert!(refreshed.load(Ordering::Acquire));
        assert!(!next.load(Ordering::Acquire));
        assert!(!model.apps.borrow().busy());
        assert!(!model.session.borrow().busy());
    }
}
