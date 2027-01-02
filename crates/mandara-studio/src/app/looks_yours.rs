//! Studio → Themes → Looks: your own Looks ([`mandara_config::user_looks`]).
//!
//! * Their cards sit in a group of their own before the built-in ones
//!   ([`super::own_group`]) with the same mock and the Look they come from;
//!   each can be applied, renamed, duplicated, exported, hidden and deleted.
//!   Built-in cards export too.
//! * **Save as new Look** keeps what you changed on the active Look under a
//!   name; **Import a Look…** picks a file through the desktop portal.
//! * What you change stays in the Look you are on: Studio notices it
//!   ([`watch`]: one check, [`CHECK_DEBOUNCE`] after the last edit, off the
//!   UI thread, the stale result of an older check dropped) and updates that
//!   Look's file. A built-in Look is never written: the first change to one
//!   makes your own, "‹Look› · Custom", once per Look per Studio session,
//!   and the rest goes into it. Studio
//!   does this while it runs, and on start for changes made meanwhile (the
//!   desktop edit mode, `mandara msg`).
//!
//! The list is read once, in the background, when the Looks gallery first
//! shows ([`looks`]); writes update it in place.

use mandara_ui::components::glass::Lit as _;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, ClickEvent, Context, Global, InteractiveElement as _, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _, Styled, Task, Window, div, prelude::FluentBuilder as _, px};
use mandara_config::looks::{self, LookOptions};
use mandara_config::user_looks::{self as ul, Customized, UserLook};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;

use super::compositor_page::{chip, tip};
use super::own_group::Gallery;
use super::{StudioView, form};
use crate::tokens::*;

/// Quiet time after your last change before Studio checks for one.
pub const CHECK_DEBOUNCE: Duration = Duration::from_millis(1500);
/// How long a delete waits for its confirming second click.
const ARM_WINDOW: Duration = Duration::from_secs(4);
/// The rename field's key.
const RENAME_FIELD: &str = "look-rename";

#[derive(Default)]
pub(crate) struct Yours {
    /// Your Looks, by name (`None` until first read).
    looks: Option<Rc<[UserLook]>>,
    loading: bool,
    /// Bumped by every write, so an older read can't land over it.
    generation: u64,
    pub(super) note: Option<(String, bool)>,
    armed: Option<(String, Instant)>,
    pub(super) renaming: Option<String>,
    /// The name field just opened: the next frame gives it the keyboard.
    type_name: bool,
    /// This session's child of each built-in Look you applied (applied id →
    /// child id), and the names they were given (an untouched name may go again
    /// when the child turns back into its parent).
    session: HashMap<String, String>,
    auto_names: HashMap<String, String>,
    /// The pending check (replaced, so cancelled, by every change).
    pending: Option<Task<()>>,
    check: u64,
    watching: bool,
    saves: Saves,
}

impl Global for Yours {}

/// Puts the saves of what you change in order: the watcher writes in the
/// background and a switch writes at once, both the same file, so an older
/// save must neither land over a newer one nor be remembered after it.
#[derive(Clone, Default)]
struct Saves(Arc<Mutex<Order>>);

#[derive(Default)]
struct Order {
    /// The newest save asked for; an older one no longer writes.
    newest: u64,
    /// The save the file has.
    written: u64,
}

impl Saves {
    fn order(&self) -> MutexGuard<'_, Order> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for a save; those asked for before no longer write.
    fn ask(&self) -> u64 {
        let mut order = self.order();
        order.newest += 1;
        order.newest
    }

    /// Runs `write` unless a newer save was asked for (`None`).
    fn write<T, E>(&self, save: u64, write: impl FnOnce() -> Result<T, E>) -> Result<Option<T>, E> {
        let mut order = self.order();
        if order.newest != save {
            return Ok(None);
        }
        let done = write()?;
        order.written = save;
        Ok(Some(done))
    }

    /// Saves at once in place of any save still waiting. `write` returns
    /// `None` when there was nothing to save.
    fn write_now<T, E>(&self, write: impl FnOnce() -> Result<Option<T>, E>) -> Result<Option<T>, E> {
        let mut order = self.order();
        order.newest += 1;
        let done = write()?;
        if done.is_some() {
            order.written = order.newest;
        }
        Ok(done)
    }

    /// Whether the file still has what `save` wrote.
    fn is_last(&self, save: u64) -> bool {
        self.order().written == save
    }
}

fn st(cx: &mut App) -> &mut Yours {
    cx.default_global::<Yours>()
}

/// Your Looks, reading them in the background the first time.
pub(super) fn looks(cx: &mut App) -> Option<Rc<[UserLook]>> {
    let s = st(cx);
    if s.looks.is_none() && !s.loading {
        reload(cx);
    }
    st(cx).looks.clone()
}

fn reload(cx: &mut App) {
    let s = st(cx);
    s.loading = true;
    let generation = s.generation;
    let task = cx.background_executor().spawn(async move { ul::list() });
    cx.spawn(async move |cx| {
        let list = task.await;
        cx.update(|cx| {
            let s = st(cx);
            s.loading = false;
            if s.generation == generation {
                s.looks = Some(list.into());
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

/// `name`, or with a number when one of your Looks has it.
pub(super) fn free_name(name: &str, cx: &mut App) -> String {
    ul::free_name(name, &names(cx))
}

/// What your Looks are called.
pub(super) fn names(cx: &mut App) -> Vec<String> {
    looks(cx).map(|l| l.iter().map(|x| x.name.clone()).collect()).unwrap_or_default()
}

/// What your Look `id` is called now; `None` when it is gone.
pub(super) fn name_of(id: &str, cx: &mut App) -> Option<String> {
    looks(cx)?.iter().find(|l| l.id == id).map(|l| l.name.clone())
}

/// Says `text` over the Looks (an error, or how it went).
pub(super) fn say(text: String, error: bool, cx: &mut App) {
    st(cx).note = Some((text, error));
}

/// Takes back what was last said there.
pub(super) fn hush(cx: &mut App) {
    st(cx).note = None;
}

/// What was last said over the Looks, and whether it was an error.
pub(super) fn said(cx: &mut App) -> Option<(String, bool)> {
    st(cx).note.clone()
}

/// Puts `look` into the cached list (replacing the one with its id).
fn remember(look: UserLook, cx: &mut App) {
    let s = st(cx);
    s.generation += 1;
    let mut list: Vec<UserLook> = s.looks.as_deref().map(<[UserLook]>::to_vec).unwrap_or_default();
    list.retain(|l| l.id != look.id);
    list.push(look);
    list.sort_by_key(|a| a.name.to_lowercase());
    s.looks = Some(list.into());
    cx.refresh_windows();
}

fn forget(id: &str, cx: &mut App) {
    let s = st(cx);
    s.generation += 1;
    if let Some(list) = &s.looks {
        s.looks = Some(list.iter().filter(|l| l.id != id).cloned().collect::<Vec<_>>().into());
    }
    s.session.retain(|_, child| child != id);
    cx.refresh_windows();
}

pub(super) fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

// ── Noticing customizations ─────────────────────────────────────────────

/// Starts following the config for customizations (once per Studio).
pub fn watch(cx: &mut App) {
    if std::mem::replace(&mut st(cx).watching, true) {
        return;
    }
    let config = mandara_ui::state::config(cx);
    cx.observe(&config, |_, cx| schedule(cx)).detach();
    // Changes made while Studio was closed.
    schedule(cx);
}

fn schedule(cx: &mut App) {
    if mandara_ui::state::config(cx).read(cx).get().looks.active.is_empty() {
        st(cx).pending = None;
        return;
    }
    let s = st(cx);
    s.check += 1;
    let check = s.check;
    let timer = cx.background_executor().timer(CHECK_DEBOUNCE);
    let task = cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| run_check(check, cx));
    });
    st(cx).pending = Some(task);
}

/// Compares the config with its Look off the UI thread, then saves or
/// updates the child.
fn run_check(check: u64, cx: &mut App) {
    let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
    let active = cfg.looks.active.clone();
    if active.is_empty() {
        return;
    }
    // The Look of yours the change goes into: the one you are on, or the one
    // this session made of the built-in one.
    let own = if looks::find(&active).is_some() { st(cx).session.get(&active).cloned() } else { Some(active) };
    let work = cx.background_executor().spawn({
        let cfg = cfg.clone();
        async move {
            // Its file, not the list read earlier: it may have been renamed
            // or deleted from the command line since.
            let own = own.and_then(|id| ul::find(&id));
            let on = own.as_ref().filter(|look| look.id == cfg.looks.active);
            let outcome = customized_of(&cfg, on);
            (own, outcome, ul::owned_print(&cfg))
        }
    });
    cx.spawn(async move |cx| {
        let (own, outcome, print) = work.await;
        cx.update(|cx| {
            if st(cx).check != check {
                return; // a newer check is on its way
            }
            settle(&cfg, own, outcome, print, cx);
        });
    })
    .detach();
}

fn customized_of(cfg: &ShellConfig, user: Option<&UserLook>) -> Customized {
    // A Look of yours that's gone (deleted elsewhere): nothing to compare.
    if user.is_none() && looks::find(&cfg.looks.active).is_none() {
        return Customized::No;
    }
    ul::customized(cfg, user)
}

fn settle(cfg: &ShellConfig, own: Option<UserLook>, outcome: Customized, print: String, cx: &mut App) {
    let active = cfg.looks.active.clone();
    match outcome {
        Customized::No => {}
        Customized::Restamp(print) => update_config(cx, move |c| {
            if c.looks.active == active {
                c.looks.print = print;
            }
        }),
        Customized::Changed { parent, delta } => {
            let s = st(cx);
            let names: Vec<String> = s.looks.as_deref().map(|l| l.iter().map(|x| x.name.clone()).collect()).unwrap_or_default();
            let mut ids: Vec<String> = s.looks.as_deref().map(|l| l.iter().map(|x| x.id.clone()).collect()).unwrap_or_default();
            let (look, reverted) = match own {
                Some(mut look) => {
                    let reverted = delta.is_empty() && st(cx).auto_names.get(&look.id) == Some(&look.name);
                    look.take(delta, cfg);
                    (look, reverted)
                }
                None if delta.is_empty() => return,
                None => {
                    let mut look = UserLook::child(parent, ul::Delta::default(), &names, &today());
                    look.take(delta, cfg);
                    ids.extend(ul::taken_ids());
                    look.id = ul::unique_id(&look.name, &ids);
                    let s = st(cx);
                    s.session.insert(active.clone(), look.id.clone());
                    s.auto_names.insert(look.id.clone(), look.name.clone());
                    (look, false)
                }
            };
            let saves = st(cx).saves.clone();
            let save = saves.ask();
            let write = cx.background_executor().spawn({
                let (look, saves) = (look.clone(), saves.clone());
                async move { saves.write(save, || if reverted { ul::delete(&look.id) } else { ul::save(&look).map(|_| ()) }) }
            });
            let parent_id = parent.id.to_string();
            cx.spawn(async move |cx| {
                let saved = write.await;
                cx.update(|cx| match saved {
                    // A newer save has it.
                    Ok(None) => {}
                    Ok(Some(())) if !saves.is_last(save) => {}
                    Ok(Some(())) if reverted => {
                        forget(&look.id, cx);
                        // Back to the Look itself.
                        update_config(cx, move |c| {
                            if c.looks.active == look.id {
                                c.looks.active = parent_id;
                                c.looks.print = print;
                            }
                        });
                    }
                    Ok(Some(())) => {
                        let id = look.id.clone();
                        remember(look, cx);
                        update_config(cx, move |c| {
                            if c.looks.active == active || c.looks.active == id {
                                c.looks.active = id;
                                c.looks.print = print;
                            }
                        });
                    }
                    Err(err) => tracing::warn!("looks: saving your look failed: {err:#}"),
                });
            })
            .detach();
        }
    }
}

// ── Actions ─────────────────────────────────────────────────────────────

/// What became of the changes you made while a Look was on.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kept {
    /// There were none.
    Nothing,
    /// They are in this Look of yours.
    As(String),
    /// They couldn't be saved (the note says why): the desktop stays as it
    /// is.
    Failed,
}

/// Keeps what you changed while the active Look was on as a Look of your
/// own now, not after the watcher's pause, before a switch or a restore
/// replaces it.
pub(super) fn keep_changes(cfg: &ShellConfig, cx: &mut App) -> Kept {
    let active = cfg.looks.active.clone();
    // A check still waiting would compare against the switched config.
    st(cx).check += 1;
    let saves = st(cx).saves.clone();
    match saves.write_now(|| ul::keep_changes(cfg, &today())) {
        Ok(Some(look)) => {
            let s = st(cx);
            if look.id != active {
                s.session.insert(active, look.id.clone());
                s.auto_names.insert(look.id.clone(), look.name.clone());
            }
            let id = look.id.clone();
            remember(look, cx);
            Kept::As(id)
        }
        Ok(None) => Kept::Nothing,
        Err(err) => {
            tracing::warn!("looks: keeping your changes failed: {err:#}");
            st(cx).note = Some((format!("{err:#}"), true));
            Kept::Failed
        }
    }
}

/// Applies one of your Looks (your setup saved first, as for a built-in).
pub(super) fn apply(look: &UserLook, cx: &mut App) {
    let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
    if keep_changes(&cfg, cx) == Kept::Failed {
        return;
    }
    if let Some(before) = looks::before_snapshot(&cfg, &chrono::Local::now().format("%Y-%m-%d %H:%M").to_string())
        && let Err(err) = mandara_config::profiles::save(&before)
    {
        tracing::warn!("looks: saving your setup failed: {err:#}");
        return;
    }
    // What was just kept may be this very Look: the card's copy is older.
    let now = ul::find(&look.id);
    match now.as_ref().unwrap_or(look).apply(&cfg, LookOptions { wallpaper_colors: cfg.looks.wallpaper_colors }) {
        Ok(next) => update_config(cx, move |c| *c = next),
        Err(err) => st(cx).note = Some((format!("{err:#}"), true)),
    }
}

/// Whether the desktop still wears what was saved while `then` was its
/// `[looks]`: another Look may have been put on, or the one tried on taken
/// off, before its file was written. `print`: of what was saved.
fn still_on(now: &ShellConfig, then: &looks::LooksState, print: &str) -> bool {
    now.looks.active == then.active && now.looks.trial == then.trial && (then.trial.is_none() || ul::owned_print(now) == print)
}

fn arm(key: &str, cx: &mut App) -> bool {
    let s = st(cx);
    if s.armed.as_ref().is_some_and(|(k, at)| k == key && at.elapsed() < ARM_WINDOW) {
        s.armed = None;
        true
    } else {
        s.armed = Some((key.to_string(), Instant::now()));
        false
    }
}

fn armed(key: &str, cx: &mut App) -> bool {
    st(cx).armed.as_ref().is_some_and(|(k, at)| k == key && at.elapsed() < ARM_WINDOW)
}

impl StudioView {
    /// Saves what you changed on the active Look as a new Look of yours.
    /// `made`: the name to give it and the maker's number of this save.
    /// Without them it gets two words, and its card opens the name field to
    /// change them.
    pub(super) fn looks_save_new(made: Option<(String, u64)>, cx: &mut Context<Self>) {
        let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
        let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
        let (name, save) = made.unzip();
        let suggested = name.is_none();
        let saved_of = cfg.looks.clone();
        form::job(
            cx,
            move || mandara_ui::plugins::core_commands::save_current_look(&cfg, name.as_deref(), &palette).map(|l| (l, ul::owned_print(&cfg))).map_err(|e| format!("{e:#}")),
            move |this, result, cx| match result {
                Ok((look, print)) => {
                    let id = look.id.clone();
                    if let Some(save) = save {
                        this.look_maker.kept_as(save, &id);
                    }
                    let s = st(cx);
                    s.note = Some((tf("Saved as {name}", &[("name", &look.name)]), false));
                    if suggested {
                        Self::looks_start_rename(&look, cx);
                    }
                    remember(look, cx);
                    if still_on(mandara_ui::state::config(cx).read(cx).get(), &saved_of, &print) {
                        update_config(cx, move |c| mandara_ui::plugins::core_commands::wear_look(c, id, print));
                    }
                }
                Err(e) => st(cx).note = Some((e, true)),
            },
        );
    }

    /// Saves `look`, which isn't on, among yours; it gets an id of its own.
    /// `save`: the maker's number of this save.
    pub(super) fn looks_save_made(mut look: UserLook, save: u64, cx: &mut Context<Self>) {
        form::job(
            cx,
            move || {
                ul::save_new(&mut look).map(|_| look).map_err(|e| format!("{e:#}"))
            },
            move |this, result, cx| match result {
                Ok(look) => {
                    this.look_maker.kept_as(save, &look.id);
                    st(cx).note = Some((tf("Saved as {name}", &[("name", &look.name)]), false));
                    remember(look, cx);
                }
                Err(e) => st(cx).note = Some((e, true)),
            },
        );
    }

    /// Picks a Look file through the portal and imports it.
    pub(super) fn looks_import(cx: &mut Context<Self>) {
        form::job(
            cx,
            || {
                let start = dirs::download_dir().filter(|d| d.is_dir());
                let picked = mandara_services::file_chooser::open_files(t("Import a Look"), t("Mandara Looks"), &[], &["*.toml"], start)?;
                let Some(path) = picked.into_iter().next() else { return Ok(None) };
                let text = mandara_ui::plugins::core_commands::read_look_file(&path)?;
                ul::import_in(&ul::looks_dir(), &text).map(Some).map_err(|e| format!("{e:#}"))
            },
            |_, result, cx| match result {
                Ok(Some(look)) => {
                    st(cx).note = Some((tf("Imported {name}", &[("name", &look.name)]), false));
                    remember(look, cx);
                }
                Ok(None) => {}
                Err(e) => st(cx).note = Some((tf("Couldn't import the look: {error}", &[("error", &e)]), true)),
            },
        );
    }

    fn looks_export(id: String, cx: &mut Context<Self>) {
        form::job(
            cx,
            move || {
                let text = ul::export_text_in(&ul::looks_dir(), &id, &today()).map_err(|e| format!("{e:#}"))?;
                let path = mandara_ui::plugins::core_commands::look_export_path(&id);
                mandara_config::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{e:#}"))?;
                Ok(path)
            },
            |_, result, cx| {
                st(cx).note = Some(match result {
                    Ok(path) => (tf("Exported to {file}", &[("file", &super::apps_page::tilde(&path))]), false),
                    Err(e) => (e, true),
                });
            },
        );
    }

    fn looks_duplicate(id: String, cx: &mut Context<Self>) {
        form::job(cx, move || ul::duplicate_in(&ul::looks_dir(), &id).map_err(|e| format!("{e:#}")), |_, result, cx| match result {
            Ok(look) => remember(look, cx),
            Err(e) => st(cx).note = Some((e, true)),
        });
    }

    fn looks_delete(id: String, cx: &mut Context<Self>) {
        form::job(cx, { let id = id.clone(); move || ul::delete(&id).map_err(|e| format!("{e:#}")) }, move |_, result, cx| match result {
            Ok(()) => {
                forget(&id, cx);
                update_config(cx, move |c| mandara_config::looks::aside::forget(c, &id));
            }
            Err(e) => st(cx).note = Some((e, true)),
        });
    }

    /// Opens the name field on `look`'s card.
    fn looks_start_rename(look: &UserLook, cx: &mut Context<Self>) {
        st(cx).renaming = Some(look.id.clone());
        st(cx).type_name = true;
        // The field exists before it is filled.
        form::input(RENAME_FIELD, tk("Name"), false, cx);
        form::fill(RENAME_FIELD, &look.name, cx);
        cx.notify();
    }

    /// Gives a name field that just opened the keyboard, its text selected.
    pub(super) fn looks_type_name(window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut st(cx).type_name) {
            form::type_over(RENAME_FIELD, window, cx);
        }
    }

    fn looks_rename(id: String, cx: &mut Context<Self>) {
        let name = form::value(RENAME_FIELD, cx);
        if !name.is_empty() {
            Self::looks_rename_to(id, name, cx);
        }
    }

    /// Calls your Look `id` `name`.
    pub(super) fn looks_rename_to(id: String, name: String, cx: &mut Context<Self>) {
        form::job(cx, move || ul::rename_in(&ul::looks_dir(), &id, &name).map_err(|e| format!("{e:#}")), |_, result, cx| {
            match result {
                Ok(look) => {
                    let s = st(cx);
                    s.renaming = None;
                    s.note = Some((tf("Saved as {name}", &[("name", &look.name)]), false));
                    remember(look, cx);
                }
                Err(e) => st(cx).note = Some((e, true)),
            }
        });
    }

    /// The Looks heading's buttons of your own: Save as new Look (`save`) and
    /// Import.
    pub(super) fn looks_yours_options(save: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::with_capacity(2);
        if save {
            out.push(chip("looks-save-new", t("Save as new Look"), false, p).child(icon("plus", ICON_12_PX, p.primary)).on_click(cx.listener(|_, _: &ClickEvent, _, cx| Self::looks_save_new(None, cx))).into_any_element());
        }
        out.push(chip("looks-import", t("Import a Look…"), false, p).child(icon("arrow-up", ICON_12_PX, p.primary)).on_click(cx.listener(|_, _: &ClickEvent, _, cx| Self::looks_import(cx))).into_any_element());
        out
    }

    /// The last action's note, if any.
    pub(super) fn looks_note(p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        st(cx).note.clone().map(|(text, error)| form::note(&text, error, p))
    }

    /// A card's small action buttons: export (every Look); rename,
    /// duplicate, hide and delete (yours).
    pub(super) fn look_actions(id: &str, yours: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = div().row().items_center().gap(px(SPACE_3_PX));
        let button = |key: String, glyph: &'static str, hint: &'static str, danger: bool| {
            let hover = if danger { p.urgent_coral.with_alpha(ALPHA_14) } else { p.on_surface.with_alpha(ALPHA_8) };
            div()
                .id(SharedString::from(key))
                .size(px(DIM_26_PX))
                .flex_none()
                .rounded_full()
                .row()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover.hsla()))
                .lit_button(DIM_26_PX)
                .child(icon(glyph, ICON_12_PX, if danger { p.urgent_coral } else { p.on_surface_variant }))
                .tooltip(tip(hint, p))
        };
        if yours {
            let rid = id.to_string();
            row = row.child(button(format!("look-rename-{id}"), "pencil", t("Rename"), false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(look) = st(cx).looks.as_deref().and_then(|l| l.iter().find(|x| x.id == rid)).cloned() {
                    Self::looks_start_rename(&look, cx);
                }
            })));
            let did = id.to_string();
            row = row.child(button(format!("look-duplicate-{id}"), "copy", t("Duplicate"), false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                Self::looks_duplicate(did.clone(), cx);
            })));
        }
        if yours {
            let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
            row = row.child(Gallery::Looks.hide_button(&cfg, id, p));
        }
        let eid = id.to_string();
        row = row.child(button(format!("look-export-{id}"), "download", t("Export"), false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            Self::looks_export(eid.clone(), cx);
        })));
        if yours {
            let key = format!("look-delete-{id}");
            let sure = armed(&key, cx);
            let xid = id.to_string();
            let del = button(key.clone(), "trash", if sure { t("Click again to delete") } else { t("Delete") }, true).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if arm(&key, cx) {
                    Self::looks_delete(xid.clone(), cx);
                }
                cx.notify();
            }));
            row = row.child(if sure { del.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()) } else { del });
        }
        row.into_any_element()
    }

    /// The rename field and its buttons, while `id` is being renamed.
    pub(super) fn look_rename_row(&mut self, id: &str, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if st(cx).renaming.as_deref() != Some(id) {
            return None;
        }
        let field = form::input(RENAME_FIELD, tk("Name"), false, cx);
        let (save_id, enter_id) = (id.to_string(), id.to_string());
        Some(
            div()
                .id(SharedString::from(format!("look-rename-row-{id}")))
                .row()
                .flex_col()
                .gap(px(SPACE_6_PX))
                .on_click(|_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(move |_, e: &gpui::KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        "enter" => Self::looks_rename(enter_id.clone(), cx),
                        "escape" => {
                            st(cx).renaming = None;
                            window.blur(cx);
                            cx.notify();
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(div().w_full().child(field))
                .child(div().row().justify_end().gap(px(SPACE_6_PX)).child(chip(SharedString::from(format!("look-rename-save-{id}")), t("Save"), true, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    Self::looks_rename(save_id.clone(), cx);
                })))
                .child(chip(SharedString::from(format!("look-rename-cancel-{id}")), t("Cancel"), false, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    st(cx).renaming = None;
                    cx.notify();
                }))))
                .into_any_element(),
        )
    }
}

/// The Look one of yours comes from.
pub(super) fn origin(look: &UserLook, p: &MandaraPalette) -> AnyElement {
    let parent = look.parent().map_or("", |l| l.name);
    div()
        .row()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_4_PX))
        .when(!parent.is_empty(), |el| el.child(div().text_size(px(TEXT_11_PX)).text_color(p.on_surface_variant.hsla()).child(tf("From {look}", &[("look", &parent)]))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(file: &Mutex<&'static str>, text: &'static str) -> Result<(), String> {
        *file.lock().unwrap() = text;
        Ok(())
    }

    #[test]
    fn an_older_save_never_lands_over_a_newer_one() {
        let (saves, file) = (Saves::default(), Mutex::new(""));
        // The watcher's save waits while a switch keeps the newest change.
        let older = saves.ask();
        assert_eq!(saves.write_now(|| put(&file, "newer").map(Some)), Ok(Some(())));
        assert_eq!(saves.write(older, || put(&file, "older")), Ok(None));
        assert_eq!(*file.lock().unwrap(), "newer");
        // It wrote first, but the page hears of it last.
        let older = saves.ask();
        assert_eq!(saves.write(older, || put(&file, "older")), Ok(Some(())));
        assert!(saves.is_last(older));
        assert_eq!(saves.write_now(|| put(&file, "newer").map(Some)), Ok(Some(())));
        assert!(!saves.is_last(older), "the page keeps the newer one");
        // Two of the watcher's.
        let (first, second) = (saves.ask(), saves.ask());
        assert_eq!(saves.write(second, || put(&file, "second")), Ok(Some(())));
        assert_eq!(saves.write(first, || put(&file, "first")), Ok(None));
        assert!(saves.is_last(second) && *file.lock().unwrap() == "second");
    }

    #[test]
    fn a_switch_with_nothing_to_keep_leaves_the_last_save_known() {
        let saves = Saves::default();
        let save = saves.ask();
        assert_eq!(saves.write(save, || Ok::<_, String>(())), Ok(Some(())));
        assert_eq!(saves.write_now(|| Ok::<Option<()>, String>(None)), Ok(None));
        assert!(saves.is_last(save));
        // A save that failed is not what the file has.
        let failed = saves.ask();
        assert!(saves.write(failed, || Err::<(), _>("full")).is_err());
        assert!(!saves.is_last(failed));
    }
}
