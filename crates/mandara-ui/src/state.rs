//! Shell-wide shared state and the config/theme plumbing every surface uses.

use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Bounds, Context, Entity, Global, Pixels, Task};
use mandara_config::{ConfigStore, ReloadOutcome, ShellConfig};
use mandara_i18n::{t, tf};
use mandara_theme::{ThemeEngine, ThemeSource};

use crate::floating::dock::{Effect, PanelDock};

/// Live UI state shared by every surface (and driven by IPC commands).
#[derive(Default)]
pub struct ShellState {
    /// Plugin id whose panel is open (`None` = collapsed).
    pub panel: Option<String>,
    /// Horizontal anchor (surface x) for panels opened at the pointer, like
    /// the main menu.
    pub panel_anchor: Option<f32>,
    /// The part of its bar item the open panel belongs to (one app's button
    /// in the taskbar), in the bar surface's coordinates: the panel comes
    /// out of it instead of the whole item.
    panel_item: Option<Bounds<Pixels>>,
    /// The panel was opened by resting the pointer on that part (see
    /// [`crate::peek`]).
    panel_peek: bool,
    /// The open panel is pinned: dismissals leave it open (see
    /// [`crate::floating::dock`]).
    pub panel_pinned: bool,
    /// The panel was closed for a capture: bars drop it at once instead of
    /// folding it back, so it is not in the frame. Reset when one opens.
    pub panel_close_at_once: bool,
    /// The output whose bar shows the open panel (`None`: every bar).
    panel_output: Option<String>,
    /// The open panel was asked for with the keyboard (a shortcut), so it is
    /// typed into without a click ([`Self::panel_types_on`]).
    panel_keys: bool,
    /// The output the sidebar was revealed on (`None`: every output).
    sidebar_output: Option<String>,
    /// The output whose click opened the launcher, session menu or
    /// wallpaper picker (`None`: opened without one).
    overlay_output: Option<String>,
    /// The output being clicked right now (see [`on_bar`]).
    click_output: Option<String>,
    /// Outputs with a bar, one entry per live bar.
    bars: Vec<String>,
    /// `(plugin, output)`: a floating card just docked into the bar there,
    /// so that output's panel opens already expanded where the card landed.
    pub snap_open: Option<(String, String)>,
    /// Sidebar explicitly opened (command / click).
    pub sidebar_open: bool,
    /// Sidebar revealed by pointer hover at the left edge.
    pub sidebar_hover: bool,
    pub launcher_open: bool,
    pub session_open: bool,
    pub wallpaper_open: bool,
    flush_task: Option<Task<()>>,
}

impl ShellState {
    /// Runs `f` on the bar's panel slot, then carries out its effect
    /// (floating a displaced pinned panel, raising or closing a card).
    fn dock<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PanelDock) -> (R, Effect)) -> R {
        let mut d = PanelDock { open: self.panel.take(), pinned: self.panel_pinned };
        let before = d.clone();
        let (out, effect) = f(&mut d);
        if d.open.is_some() && d.open != before.open {
            self.panel_output = self.opening_output(cx);
            // Known only while the command runs, before the bars redraw.
            self.panel_keys = crate::dismiss::origin(cx) == crate::dismiss::Origin::External;
            self.panel_close_at_once = false;
            self.panel_item = None;
            self.panel_peek = false;
        }
        if d.pinned {
            self.panel_peek = false;
            self.panel_keys = false;
        }
        if d != before {
            self.snap_open = None;
            cx.notify();
        }
        self.panel = d.open;
        self.panel_pinned = d.pinned;
        if effect != Effect::None {
            cx.defer(move |cx| crate::floating::apply(effect, cx));
        }
        out
    }

    /// The chip / `panel toggle`: closes the open panel (pinned or not) or
    /// the plugin's floating card; opens anything else.
    pub fn toggle_panel(&mut self, id: &str, cx: &mut Context<Self>) {
        let floating = crate::floating::is_floating(id, cx);
        self.dock(cx, |d| ((), d.toggle(id, floating)));
    }

    /// Opens (or, with `None`, closes) the bar's panel on purpose: a
    /// command, a click, the plugin itself. Closing ignores the pin; a
    /// pinned panel displaced by another one floats.
    pub fn set_panel(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        match id {
            None => self.dock(cx, |d| {
                d.close();
                ((), Effect::None)
            }),
            Some(id) => {
                let floating = crate::floating::is_floating(&id, cx);
                self.dock(cx, |d| ((), d.open(&id, floating)))
            }
        }
    }

    /// Opens `id`'s panel at `item`, one part of its bar item, or moves the
    /// open one there. `peek`: the pointer resting on the part opened it, so
    /// it closes once the pointer has left both (one already open stays as
    /// it is).
    pub fn open_panel_at(&mut self, id: &str, item: Bounds<Pixels>, peek: bool, cx: &mut Context<Self>) {
        let was_open = self.panel.as_deref() == Some(id);
        self.set_panel(Some(id.to_string()), cx);
        if self.panel.as_deref() != Some(id) {
            return;
        }
        // Open on another display: it moves to the part's own.
        let output = self.opening_output(cx);
        if was_open && self.panel_output != output {
            self.panel_output = output;
            cx.notify();
        }
        if !was_open {
            self.panel_peek = peek;
        } else if !peek {
            self.keep_peek(cx);
        }
        if self.panel_item != Some(item) {
            self.panel_item = Some(item);
            cx.notify();
        }
    }

    /// The part of its bar item the open panel comes out of.
    pub fn panel_item(&self) -> Option<Bounds<Pixels>> {
        self.panel.as_ref().and(self.panel_item)
    }

    /// The open panel is a peek: it leaves with the pointer and never keeps
    /// a click from the window under it.
    pub fn panel_peeks(&self) -> bool {
        self.panel.is_some() && self.panel_peek && !self.panel_pinned
    }

    /// Something in a peek was pressed: it stays now, like a panel opened by
    /// a click.
    pub fn keep_peek(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.panel_peek) {
            cx.notify();
        }
    }

    /// Closes the bar's panel with no closing animation (a screenshot is
    /// about to be taken). Returns whether one was open.
    pub fn close_panel_now(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.panel.is_some();
        if open {
            self.panel_close_at_once = true;
            self.set_panel(None, cx);
        }
        open
    }

    /// Whether a panel is open only for now: a pinned one is part of the
    /// desktop, so tools don't step aside for it.
    pub fn passing_panel(&self) -> bool {
        self.panel.is_some() && !self.panel_pinned
    }

    /// Clears the way for a screenshot: closes the open panel at once, but a
    /// pinned one stays and is in the picture. `tool` is the screenshot
    /// tool's own panel, which always goes. Returns whether one closed.
    pub fn close_panel_for_shot(&mut self, tool: &str, cx: &mut Context<Self>) -> bool {
        let stays = self.panel_pinned && self.panel.as_deref() != Some(tool);
        !stays && self.close_panel_now(cx)
    }

    /// Closes the open panel unless it is pinned (outside clicks, focus
    /// changes, the pointer leaving, an overlay opening). Returns whether
    /// it closed.
    pub fn dismiss_panel(&mut self, cx: &mut Context<Self>) -> bool {
        self.dock(cx, |d| (d.dismiss(), Effect::None))
    }

    /// Pins `id` in the bar's slot (opening it there if needed).
    pub fn pin_panel(&mut self, id: &str, cx: &mut Context<Self>) {
        self.dock(cx, |d| ((), d.pin(id)));
    }

    /// Unpins `id`; it stays open until the next dismissal. Returns whether
    /// it was pinned.
    pub fn unpin_panel(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.dock(cx, |d| (d.unpin(id), Effect::None))
    }

    /// Whether `id` is the pinned panel.
    pub fn is_pinned(&self, id: &str) -> bool {
        self.panel_pinned && self.panel.as_deref() == Some(id)
    }

    /// The output a panel or the sidebar opens on: the bar you clicked,
    /// else the monitor you're on. `None` (every bar) when that output has
    /// no bar.
    fn opening_output(&self, cx: &App) -> Option<String> {
        let name = self.click_output.clone().or_else(|| crate::outputs::focused_monitor(cx))?;
        self.bars.iter().any(|b| b.eq_ignore_ascii_case(&name)).then_some(name)
    }

    /// The output whose click opened the launcher, session menu or
    /// wallpaper picker that is open now. A click on a bar or the dock does
    /// not move the compositor's focus everywhere (KWin, labwc).
    pub fn overlay_clicked_on(&self) -> Option<&str> {
        self.overlay_output.as_deref().filter(|_| self.launcher_open || self.session_open || self.wallpaper_open)
    }

    /// Whether a surface on `output` shows what was opened on `opened`.
    fn shows_on(opened: Option<&str>, output: &str) -> bool {
        opened.is_none_or(|o| o.eq_ignore_ascii_case(output))
    }

    /// The plugin whose panel `output`'s bar shows: the open panel, on the
    /// output it was opened on only.
    pub fn panel_on(&self, output: &str) -> Option<&str> {
        self.panel.as_deref().filter(|_| Self::shows_on(self.panel_output.as_deref(), output))
    }

    /// A shortcut has no pointer press to focus the bar. Only one bar may
    /// take the keyboard, even when an unknown output mirrors the panel.
    /// Pinned panels let the user keep working in another window.
    pub(crate) fn panel_types_on(&self, output: &str) -> bool {
        self.panel_keys
            && !self.panel_pinned
            && self.panel.is_some()
            && self.panel_output.as_ref()
                .or_else(|| self.bars.first())
                // (Two displays may both have no name yet.)
                .is_some_and(|owner| !owner.is_empty() && owner.eq_ignore_ascii_case(output))
    }

    /// A command asked for the open panel, which may have been open already:
    /// it is typed into from now on. (After a click the compositor gives the
    /// bar the keyboard by itself.)
    pub fn type_into_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel.is_some() && !self.panel_pinned && self.click_output.is_none() {
            // One that was a peek stays: the pointer may be anywhere.
            let peeked = std::mem::take(&mut self.panel_peek);
            if !std::mem::replace(&mut self.panel_keys, true) || peeked {
                cx.notify();
            }
        }
    }

    /// Whether the sidebar shows on `output` (a pinned one, which config
    /// decides, shows on every output).
    pub fn sidebar_visible_on(&self, output: &str) -> bool {
        self.sidebar_visible() && Self::shows_on(self.sidebar_output.as_deref(), output)
    }

    /// A bar came up on `output`.
    pub fn bar_added(&mut self, output: &str) {
        self.bars.push(output.to_string());
    }

    /// A bar on `output` closed.
    pub fn bar_gone(&mut self, output: &str) {
        if let Some(i) = self.bars.iter().position(|b| b == output) {
            self.bars.swap_remove(i);
        }
    }

    /// Open by command, hover, or pin (pin lives in config).
    pub fn sidebar_visible(&self) -> bool {
        self.sidebar_open || self.sidebar_hover
    }

    /// Where the open panel is, and the sidebar with whether only the pointer
    /// holds it open: for what puts them back there.
    pub(crate) fn places(&self) -> (Option<String>, Option<String>, bool) {
        (self.panel_output.clone(), self.sidebar_output.clone(), !self.sidebar_open)
    }

    /// The display to put something back on, unless its bar is gone.
    fn same_place(&self, output: Option<&str>) -> Option<String> {
        output.filter(|o| self.bars.iter().any(|b| b.eq_ignore_ascii_case(o))).map(str::to_string)
    }

    /// The panel just opened belongs on `output`, where it was before.
    pub(crate) fn panel_back_on(&mut self, output: Option<&str>, cx: &mut Context<Self>) {
        if let Some(output) = self.same_place(output) {
            self.panel_output = Some(output);
            cx.notify();
        }
    }

    /// Shows the sidebar on `output` again, held open by the pointer only if
    /// it was (`hover`).
    pub(crate) fn sidebar_back_on(&mut self, output: Option<&str>, hover: bool, cx: &mut Context<Self>) {
        self.sidebar_output = self.same_place(output).or_else(|| self.opening_output(cx));
        (self.sidebar_open, self.sidebar_hover) = (!hover, hover);
        cx.notify();
    }

    pub fn set_sidebar(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !self.sidebar_visible() {
            self.sidebar_output = self.opening_output(cx);
        }
        self.sidebar_open = open;
        if !open {
            self.sidebar_hover = false;
        }
        cx.notify();
    }

    /// The pointer reached the sidebar's edge on `output`'s bar.
    pub fn hover_sidebar(&mut self, output: &str, cx: &mut Context<Self>) {
        if !self.sidebar_visible() {
            self.sidebar_output = Some(output.to_string());
        }
        self.set_sidebar_hover(true, cx);
    }

    pub fn set_sidebar_hover(&mut self, hover: bool, cx: &mut Context<Self>) {
        if self.sidebar_hover != hover {
            self.sidebar_hover = hover;
            cx.notify();
        }
    }

    pub fn set_launcher(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !config(cx).read(cx).get().launcher.enabled {
            return;
        }
        if self.launcher_open != open {
            self.launcher_open = open;
            if open {
                self.overlay_output = self.click_output.clone();
                self.session_open = false;
                self.wallpaper_open = false;
                // A pinned panel stays open over the overlay.
                if !self.panel_pinned {
                    self.panel = None;
                }
            }
            cx.notify();
        }
    }

    pub fn set_session(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.session_open != open {
            self.session_open = open;
            if open {
                self.overlay_output = self.click_output.clone();
                self.launcher_open = false;
                self.wallpaper_open = false;
                // A pinned panel stays open over the overlay.
                if !self.panel_pinned {
                    self.panel = None;
                }
            }
            cx.notify();
        }
    }

    pub fn set_wallpaper_picker(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && !config(cx).read(cx).get().wallpaper.picker {
            return;
        }
        if self.wallpaper_open != open {
            self.wallpaper_open = open;
            if open {
                self.overlay_output = self.click_output.clone();
                self.launcher_open = false;
                self.session_open = false;
                // A pinned panel stays open over the overlay.
                if !self.panel_pinned {
                    self.panel = None;
                }
            }
            cx.notify();
        }
    }
}

/// Runs `f` as a click on `output` (its bar, dock or desktop): a panel, the
/// sidebar or a full-screen overlay it opens shows on that output, whichever
/// one has the focus.
pub fn on_bar<R>(output: &str, cx: &mut App, f: impl FnOnce(&mut App) -> R) -> R {
    let state = shell(cx);
    state.update(cx, |s, _| s.click_output = Some(output.to_string()));
    let out = f(cx);
    state.update(cx, |s, _| s.click_output = None);
    out
}

/// Opens Mandara Studio (installed by the app, which owns the Studio crate).
#[derive(Clone)]
pub struct StudioHook(pub std::rc::Rc<dyn Fn(Option<String>, &mut App)>);
impl Global for StudioHook {}

pub fn open_studio(cx: &mut App) {
    open_studio_at(None, cx);
}

/// Opens Studio on a named section (e.g. `themes`, `bar`).
pub fn open_studio_at(section: Option<String>, cx: &mut App) {
    if let Some(hook) = cx.try_global::<StudioHook>().cloned() {
        (hook.0)(section, cx);
    } else {
        tracing::warn!("Mandara Studio is not available in this build");
    }
}

/// Forwards every config change to another process (Studio → shell).
/// Acknowledges actual delivery; a failed or closed reply falls back to a
/// local save. `None` means nothing forwards changes any more.
#[derive(Clone)]
pub struct ConfigMirror(pub std::rc::Rc<dyn Fn(
            std::sync::Arc<ShellConfig>,
            std::sync::Arc<ShellConfig>,
        ) -> Option<Queued>,
    >);
impl Global for ConfigMirror {}

/// A change handed to [`ConfigMirror`].
pub struct Queued {
    /// How the other process took it.
    pub reply: async_channel::Receiver<Delivery>,
    /// The other process is known to be offline: the change is saved here
    /// at once, and the reply (when it answers after all) still says what
    /// it applied and what it left out.
    pub offline: bool,
}

/// How the other process took a forwarded change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Applied whole (these settings, as dotted paths); that process saves it.
    Applied(Vec<String>),
    /// Applied `applied` but not `declined`, which it can't read (a shell
    /// older than this Studio). Those keep their current value there, so this
    /// process saves the change itself.
    Partial { applied: Vec<String>, declined: Vec<String> },
    /// Not delivered: this process saves the change itself.
    Failed,
}

impl Delivery {
    /// The other process has all of the change.
    fn whole(&self) -> bool {
        matches!(self, Self::Applied(_))
    }
}

/// Changes on their way to the other process, and who waits for them.
#[derive(Default)]
struct Delivering {
    pending: usize,
    /// It turned one down, or part of one. It reads that from the file at
    /// some point after it is saved here, or never (a shell older than this
    /// Studio), and tells nobody: this stays for the session.
    refused: bool,
    waiting: Vec<async_channel::Sender<()>>,
}
impl Global for Delivering {}

impl Delivering {
    fn answered(&mut self, taken: bool) {
        self.pending = self.pending.saturating_sub(1);
        self.refused |= !taken;
        if self.pending == 0 {
            // Closed channels wake their receivers.
            self.waiting.clear();
        }
    }
}

/// Resolves once every change handed to [`ConfigMirror`] was answered, with
/// whether a command sent now is sure to find them in the other process.
/// `false`: it turned one down, so only this process surely has the
/// settings as they are.
pub fn edits_delivered(cx: &mut App) -> gpui::Task<bool> {
    let delivering = cx.default_global::<Delivering>();
    if delivering.pending == 0 {
        return gpui::Task::ready(!delivering.refused);
    }
    let (waiting, delivered) = async_channel::bounded(1);
    delivering.waiting.push(waiting);
    cx.spawn(async move |cx| {
        let _ = delivered.recv().await;
        cx.update(|cx| !cx.default_global::<Delivering>().refused)
    })
}

/// Settings the running shell couldn't apply this session (see
/// [`Delivery::Partial`]), until it restarts from Studio or later applies
/// them (a newer shell, or a value it knows). Studio shows them.
#[derive(Clone, Default)]
pub struct ShellDeclined(pub std::rc::Rc<[String]>);
impl Global for ShellDeclined {}

/// Adds `settings` to [`ShellDeclined`] (each once).
fn shell_declined(settings: Vec<String>, cx: &mut App) {
    let known = cx.try_global::<ShellDeclined>().map(|declined| declined.0.clone()).unwrap_or_default();
    if settings.iter().all(|setting| known.contains(setting)) {
        return;
    }
    let mut all = known.to_vec();
    for setting in settings {
        if !all.contains(&setting) {
            tracing::warn!("the running shell couldn't apply {setting}; Studio saves it instead");
            all.push(setting);
        }
    }
    cx.set_global(ShellDeclined(all.into()));
}

/// Settings the shell declined that no save has written yet, by ticket.
/// The notice shows them once a save that started after they were held
/// succeeds (Studio's own, or a retry), and a reply to a later change that
/// applied them clears them meanwhile, as it would on the notice.
#[derive(Default)]
struct DeclinedWaiting {
    next: u64,
    waiting: Vec<(u64, Vec<String>)>,
    /// Advances with every report of declined settings, repeats included,
    /// so a restart can tell whether a shell declined anything since.
    generation: u64,
}
impl Global for DeclinedWaiting {}

impl DeclinedWaiting {
    /// Holds `settings` until a save written after this releases them.
    fn hold(&mut self, settings: Vec<String>) {
        self.waiting.push((self.next, settings));
        self.next += 1;
        self.generation += 1;
    }

    /// The tickets held now: a save queued after this has their edits.
    fn tickets(&self) -> Vec<u64> {
        self.waiting.iter().map(|(ticket, _)| *ticket).collect()
    }

    /// Forgets what `applied` covers (see [`still_declined`]), and a
    /// ticket with nothing left, which no save need wait for.
    fn applied(&mut self, applied: &[String]) {
        self.waiting.retain_mut(|(_, settings)| {
            if let Some(left) = still_declined(settings, applied) {
                *settings = left;
            }
            !settings.is_empty()
        });
    }

    /// What is left of the settings held with `tickets`, now saved.
    fn release(&mut self, tickets: &[u64]) -> Vec<String> {
        let mut released = Vec::new();
        self.waiting.retain_mut(|(ticket, settings)| {
            let saved = tickets.contains(ticket);
            if saved {
                released.append(settings);
            }
            !saved
        });
        released
    }
}

/// [`DeclinedWaiting::tickets`] of this process.
fn waiting_tickets(cx: &App) -> Vec<u64> {
    cx.try_global::<DeclinedWaiting>().map(DeclinedWaiting::tickets).unwrap_or_default()
}

/// A save queued when `tickets` were held is on disk: what they declined
/// goes on the notice, and a later failing save is news again.
fn on_saved(tickets: &[u64], cx: &mut App) {
    SAVE_FAILING.store(false, std::sync::atomic::Ordering::Relaxed);
    if tickets.is_empty() {
        return;
    }
    let declined = cx.default_global::<DeclinedWaiting>().release(tickets);
    shell_declined(declined, cx);
}

/// Whether a shell declined settings that no save has written yet: a
/// restart then has to wait for Studio's save.
pub fn declined_waiting(cx: &App) -> bool {
    cx.try_global::<DeclinedWaiting>().is_some_and(|waiting| !waiting.waiting.is_empty())
}

/// Whether the notice names settings the running shell declined.
pub fn declined_shown(cx: &App) -> bool {
    cx.try_global::<ShellDeclined>().is_some_and(|declined| !declined.0.is_empty())
}

/// Counts reports of declined settings; see [`clear_shell_declined`].
pub fn declined_generation(cx: &App) -> u64 {
    cx.try_global::<DeclinedWaiting>().map_or(0, |waiting| waiting.generation)
}

/// Forgets the declined settings the shell has now applied: it read the
/// setting itself, or a whole list or section around it.
fn shell_applied(applied: &[String], cx: &mut App) {
    if declined_waiting(cx) {
        cx.global_mut::<DeclinedWaiting>().applied(applied);
    }
    let Some(declined) = cx.try_global::<ShellDeclined>().filter(|declined| !declined.0.is_empty()) else {
        return;
    };
    if let Some(left) = still_declined(&declined.0, applied) {
        cx.set_global(ShellDeclined(left.into()));
    }
}

/// `declined` without the settings `applied` covers, or `None` when it
/// covers none of them.
fn still_declined(declined: &[String], applied: &[String]) -> Option<Vec<String>> {
    let covers = |setting: &str| {
        applied.iter().any(|done| {
            setting
                .strip_prefix(done.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
        })
    };
    declined
        .iter()
        .any(|setting| covers(setting))
        .then(|| declined.iter().filter(|setting| !covers(setting)).cloned().collect())
}

/// Forgets [`ShellDeclined`]: a shell restarted into this version, which
/// reads them from the saved file. Unless a shell declined something since
/// `generation` ([`declined_generation`], taken before the restart): the
/// new one may have, and still runs with its previous value.
pub fn clear_shell_declined(generation: u64, cx: &mut App) {
    if declined_generation(cx) == generation && declined_shown(cx) {
        cx.set_global(ShellDeclined::default());
    }
}

#[derive(Clone)]
pub struct GlobalShell(pub Entity<ShellState>);
impl Global for GlobalShell {}

#[derive(Clone)]
pub struct GlobalConfig(pub Entity<ConfigStore>);
impl Global for GlobalConfig {}

pub fn shell(cx: &App) -> Entity<ShellState> {
    cx.global::<GlobalShell>().0.clone()
}

pub fn config(cx: &App) -> Entity<ConfigStore> {
    cx.global::<GlobalConfig>().0.clone()
}

/// Debounce for persisting in-memory config edits to disk.
const FLUSH_DEBOUNCE: Duration = Duration::from_millis(400);

struct ConfigWriter(mandara_services::config_save::Writer);
impl Global for ConfigWriter {}

fn queue_save(
    cx: &mut App,
) -> Option<async_channel::Receiver<Result<mandara_config::store::Saved, String>>> {
    let save = config(cx).read(cx).save_request()?;
    if cx.try_global::<ConfigWriter>().is_none() {
        cx.set_global(ConfigWriter(Default::default()));
    }
    Some(cx.global::<ConfigWriter>().0.submit(save))
}

fn finish_save(saved: mandara_config::store::Saved, cx: &mut App) -> Result<(), String> {
    let changed = config(cx).update(cx, |store, cx| {
        let changed = store
            .finish_save(saved)
            .map_err(|error| format!("merging saved configuration: {error:#}"))?;
        if changed {
            cx.notify();
        }
        Ok::<_, String>(changed)
    })?;
    if changed {
        sync_theme_from_config(cx);
    }
    Ok(())
}

/// How many times [`save_now`] asks again when a newer save took its place.
const SAVE_NOW_TRIES: usize = 3;

/// Saves the pending preferences now, off the UI thread: resolves once
/// they are on disk, or with why they aren't.
pub fn save_now(cx: &mut App) -> gpui::Task<Result<(), String>> {
    cx.spawn(async move |cx| {
        for _ in 0..SAVE_NOW_TRIES {
            match save_once(cx).await {
                Saving::Done => return Ok(()),
                Saving::Failed(error) => return Err(error),
                // A newer save took its place: this one ends once that's written.
                Saving::Superseded => {}
            }
        }
        Err("other saves kept replacing this one".to_string())
    })
}

/// Saves pending preferences before handing over to another shell process.
pub fn flush_config(cx: &mut App) -> Result<(), String> {
    let tickets = waiting_tickets(cx);
    if let Some(reply) = queue_save(cx) {
        let saved = reply.recv_blocking().map_err(|error| error.to_string())??;
        finish_save(saved, cx)?;
    }
    on_saved(&tickets, cx);
    Ok(())
}

/// Mutates the shared config in memory (instantly visible to every surface)
/// and schedules a debounced atomic flush to disk. Theme-affecting changes
/// are forwarded to the theme engine immediately.
pub fn update_config(cx: &mut App, f: impl FnOnce(&mut ShellConfig)) {
    let config = config(cx);
    let before = config.read(cx).snapshot();
    let changed = config.update(cx, |store, cx| {
        let changed = store.update(f);
        if changed {
            cx.notify();
        }
        changed
    });
    if !changed {
        return;
    }
    let after = config.read(cx).snapshot();
    crate::plugins::external::config_changed(&before, &after, cx);
    sync_theme_from_config(cx);
    let queued = cx.try_global::<ConfigMirror>().cloned().and_then(|mirror| (mirror.0)(before, config.read(cx).snapshot()));
    if let Some(Queued { reply, offline }) = queued {
        if offline {
            schedule_flush(cx);
        }
        // Delivery is independent of the save debounce. A later successful
        // edit must not discard an earlier failed delivery's local save.
        // The mirror closes superseded pending replies, keeping at most
        // one in-flight and one pending delivery waiter.
        cx.default_global::<Delivering>().pending += 1;
        cx.spawn(async move |cx| {
            let delivery = reply.recv().await;
            // (A closed reply: a newer change took this one along.)
            let taken = delivery.as_ref().map_or(true, Delivery::whole);
            cx.update(|cx| cx.default_global::<Delivering>().answered(taken));
            match delivery {
                Ok(Delivery::Applied(applied)) => cx.update(|cx| shell_applied(&applied, cx)),
                Err(_) => {}
                Ok(Delivery::Failed) => cx.update(schedule_flush),
                // The shell kept its own values for these: save the change
                // here, so the file has it for the shell's next start. Studio
                // says so once the file has it.
                Ok(Delivery::Partial { applied, declined }) => {
                    cx.update(|cx| {
                        shell_applied(&applied, cx);
                        cx.default_global::<DeclinedWaiting>().hold(declined);
                    });
                    // The notice names them once a save has them: this one, or
                    // a retry, and you hear if saving keeps failing.
                    if let Err(error) = cx.update(save_now).await {
                        tracing::warn!("saving what the running shell couldn't apply: {error}");
                        cx.update(schedule_flush);
                    }
                }
            }
        })
        .detach();
    } else {
        schedule_flush(cx);
    }
}

/// Pauses before each retry of a save that failed (a lock another process
/// held, a file edited while the save ran, a full disk someone then cleared).
/// Any newer edit schedules its own save and replaces the pending retries.
const SAVE_RETRY_DELAYS: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(10), Duration::from_secs(60)];

/// Set while saves keep failing, so the person hears about a streak once.
static SAVE_FAILING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How one try to save the pending edits ended.
enum Saving {
    /// Saved, or nothing was waiting to be saved.
    Done,
    /// A newer save replaced this one, and answers for the edits.
    Superseded,
    Failed(String),
}

async fn save_once(cx: &mut gpui::AsyncApp) -> Saving {
    // Held before this save is queued: their edits are in it.
    let (tickets, reply) = cx.update(|cx| (waiting_tickets(cx), queue_save(cx)));
    let Some(reply) = reply else {
        cx.update(|cx| on_saved(&tickets, cx));
        return Saving::Done;
    };
    match reply.recv().await {
        Ok(Ok(saved)) => match cx.update(|cx| finish_save(saved, cx).map(|()| on_saved(&tickets, cx))) {
            Ok(()) => Saving::Done,
            Err(error) => Saving::Failed(error),
        },
        Ok(Err(error)) => Saving::Failed(error),
        Err(_) => Saving::Superseded,
    }
}

fn schedule_flush(cx: &mut App) {
    let shell = shell(cx);
    shell.update(cx, |state, cx| {
        state.flush_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(FLUSH_DEBOUNCE).await;
            let mut last_error = String::new();
            for delay in std::iter::once(Duration::ZERO).chain(SAVE_RETRY_DELAYS) {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                match save_once(cx).await {
                    Saving::Done => return,
                    Saving::Superseded => return,
                    Saving::Failed(error) => {
                        tracing::error!("failed to persist config: {error}");
                        last_error = error;
                    }
                }
            }
            if !SAVE_FAILING.swap(true, std::sync::atomic::Ordering::Relaxed) {
                cx.update(|cx| {
                    notify_with_studio(
                        t("Your settings couldn't be saved"),
                        &tf("Your latest changes are not saved yet ({error}).", &[("error", &last_error)]),
                        cx,
                    );
                });
            }
        }));
    });
}

/// Tells the person about a problem with their settings file in a
/// notification; a click opens Studio's Maintenance page, where the config
/// check and its repair are.
/// Returns whether the notification server took it (see
/// [`mandara_services::desktop_notify::Posted::accepted`]).
fn notify_with_studio(summary: &str, body: &str, cx: &mut App) -> async_channel::Receiver<bool> {
    let mandara_services::desktop_notify::Posted { accepted, clicked } =
        mandara_services::desktop_notify::post_with_action_confirmed(t("Mandara Shell"), "dialog-warning", summary, body, t("Open Studio"));
    cx.spawn(async move |cx| {
        if clicked.recv().await == Ok(true) {
            cx.update(|cx| open_studio_at(Some("maintenance".into()), cx));
        }
    })
    .detach();
    accepted
}

/// Says that opening the config file reset some of its settings
/// (`ConfigStore::repaired`), and where the original file is kept.
pub fn announce_repaired_config(repaired: &mandara_config::Repaired, cx: &mut App) {
    let file = repaired.backup.display().to_string();
    let accepted = notify_with_studio(
        t("Some of your settings were reset"),
        &tf("{settings} use their defaults for now and stay in your file as written. A copy of the file is kept as {file}.", &[("settings", &repaired.dropped.join(", ")), ("file", &file)]),
        cx,
    );
    // Told once: a setup check or Studio may have made the copy first. Only
    // once the notification was posted: without a notification server the
    // next start tells you instead.
    let repaired = repaired.clone();
    cx.background_executor()
        .spawn(once_posted(accepted, move || {
            if let Err(error) = repaired.mark_announced() {
                tracing::warn!("{}: {error}", repaired.backup.display());
            }
        }))
        .detach();
}

/// Runs `then` once the notification server accepted a notification, and
/// never when it couldn't be posted.
async fn once_posted(accepted: async_channel::Receiver<bool>, then: impl FnOnce()) {
    if accepted.recv().await == Ok(true) {
        then();
    }
}

/// Re-reads the config file after an external edit and applies it.
pub fn reload_config_from_disk(cx: &mut App) -> gpui::Task<Result<bool, String>> {
    let request = config(cx).read(cx).reload_request();
    cx.spawn(async move |cx| {
        let result = mandara_services::runtime::unblock(move || request.read()).await;
    let outcome = result.and_then(|loaded| {
            cx.update(|cx| {
                config(cx).update(cx, |store, cx| {
        let result = store.finish_reload(loaded);
        if matches!(result, Ok(ReloadOutcome::Changed)) {
            cx.notify();
        }
                    result
                })
            })
        });
    match outcome {
        Ok(ReloadOutcome::Changed) => {
            tracing::info!("config reloaded from disk");
                cx.update(sync_theme_from_config);
            Ok(true)
        }
        Ok(ReloadOutcome::Unchanged) => Ok(false),
        Err(error) => {
            tracing::warn!("ignoring invalid config edit: {error:#}");
            Err(format!("{error:#}"))
        }
    }
    })
}

/// How long a palette change crossfades: `theme.transition_ms`, or
/// instantly with reduced motion.
pub fn theme_transition(cfg: &ShellConfig) -> Duration {
    if cfg.motion.reduced(mandara_core::spring::system_reduced_motion()) { Duration::ZERO } else { Duration::from_millis(cfg.theme.transition_ms) }
}

/// Pushes the config's theme section into the theme engine, crossfading in
/// OKLCH. Wallpaper sources are decoded on the background executor.
pub fn sync_theme_from_config(cx: &mut App) {
    let cfg = config(cx).read(cx).snapshot();
    let theme: Entity<ThemeEngine> = mandara_core::theme_entity(cx);
    let now = Instant::now();
    let dark = cfg.theme.mode.is_dark();

    theme.update(cx, |engine, cx| {
        let adjustments = cfg.palette_adjustments();
        mandara_core::material::set_flat_colors(adjustments.flat_colors || adjustments.material);
        engine.set_duration(theme_transition(&cfg));
        if *engine.adjustments() != adjustments {
            // Live slider edits track the pointer without tween lag.
            engine.set_adjustments(adjustments, false, now);
            cx.notify();
        }
    });

    let source = cfg.theme.source.clone();
    // Shown already, or being read: an unrelated edit restarts nothing, but
    // going back to a wallpaper still being read after picking another asks
    // for it again.
    if theme.read(cx).is_heading_for(&source, dark) {
        return;
    }
    match &source {
        ThemeSource::Wallpaper { .. } => {
            let ticket = theme.update(cx, |engine, _| engine.begin_resolve(&source, dark));
            let task = cx.background_executor().spawn({
                let source = source.clone();
                async move { source.resolve(dark) }
            });
            cx.spawn(async move |cx| match task.await {
                Ok(resolved) => {
                    // Unless a newer theme was asked for while this ran.
                    theme.update(cx, |engine, cx| {
                        if engine.apply_resolved_for(ticket, resolved, Instant::now()) {
                            cx.notify();
                        }
                    });
                }
                Err(err) => {
                    tracing::error!("wallpaper theme failed: {err:#}");
                    // A shell that started on a wallpaper which never resolved
                    // keeps the fallback it shows, unless a newer wallpaper
                    // is being read meanwhile.
                    theme.update(cx, |engine, cx| {
                        if engine.keep_fallback(ticket) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        _ => theme.update(cx, |engine, cx| {
            if let Err(err) = engine.set_source(source, dark, now) {
                tracing::error!("theme source failed: {err:#}");
            }
            cx.notify();
        }),
    }
}

/// Installs the shared entities as globals.
pub fn init_state(config_store: ConfigStore, cx: &mut App) -> (Entity<ConfigStore>, Entity<ShellState>) {
    crate::font_library::begin();
    let cfg = config_store.snapshot();
    let config = cx.new(|_| config_store);
    cx.set_global(GlobalConfig(config.clone()));
    let shell = cx.new(|_| ShellState::default());
    cx.set_global(GlobalShell(shell.clone()));
    let adjustments = cfg.palette_adjustments();
    mandara_core::material::set_flat_colors(adjustments.flat_colors || adjustments.material);
    let theme = mandara_core::init_theme(cfg.theme.source.clone(), cfg.theme.mode.is_dark(), adjustments, cx);
    theme.update(cx, |engine, _| engine.set_duration(theme_transition(&cfg)));
    crate::bar_buttons::init(&config, cx);
    (config, shell)
}

mod app_themes;
pub use app_themes::{
    app_theme_status, app_theme_targets, export_app_themes, export_app_themes_report,
    export_app_themes_disabling, init_app_theme_sync, palette_exports, refresh_app_themes, stop_app_theme_exports,
    PaletteExports,
    };
mod desktop_colors;
pub use desktop_colors::init_desktop_colors;

#[cfg(test)]
fn app_theme_key(palette: &mandara_theme::MandaraPalette, integrations: &mandara_config::IntegrationsConfig) -> (
    mandara_theme::MandaraPalette, mandara_config::IntegrationsConfig) {
    (palette.clone(), integrations.clone())
}

/// The language translations use ([`mandara_i18n::language`]) as language
/// packs last left it: it changes when the chosen language's pack loads
/// after it was chosen (until then lookups fall back to English). Views keyed
/// by that language observe it to re-key; the launcher's app catalog does,
/// for its translated names and synonyms. A `general.locale` edit reaches
/// views through the config instead.
pub(crate) struct InterfaceLanguage(mandara_i18n::Lang);
impl gpui::Global for InterfaceLanguage {}

/// Keeps the interface language in step with `general.locale` (shell and
/// Studio). Views re-render on config changes, so text follows at once.
///
/// Translations come from language packs: one used without its pack (the
/// shell's language, a plugin's or a widget's own) downloads in the
/// background and the windows re-render once it's in; a language just
/// chosen is also checked against the published pack
/// (`mandara_services::self_update::langpacks`).
pub fn init_language(cx: &mut App) {
    init_language_with_font(cx, |config| &config.typography);
}

/// The interface language stays shared; Studio's font fallback uses its own recipe.
pub fn init_studio_language(cx: &mut App) {
    init_language_with_font(cx, |config| config.studio_typography());
}

fn init_language_with_font(cx: &mut App, typography: fn(&ShellConfig) -> &mandara_config::TypographyConfig) {
    use mandara_services::self_update::langpacks;
    langpacks::install_hooks();
    let store = config(cx);
    let mut last = store.read(cx).get().general.locale;
    let initial_typo = typography(store.read(cx).get());
    let mut last_arabic = initial_typo.arabic_font.clone();
    let mut last_fallbacks = initial_typo.fallback_fonts.clone();
    let mut last_settings = store.read(cx).get().plugins.settings.clone();
    let mut in_use = langpacks::plugin_languages(store.read(cx).get());
    mandara_i18n::set_language(last.lang());
    // The font fallback chain follows the language (Urdu's Nastaliq, the
    // CJK / Bengali / Devanagari / Telugu faces) and user fallback fonts.
    crate::fonts::sync_fallbacks(&last_arabic, &last_fallbacks, cx);
    cx.set_global(InterfaceLanguage(mandara_i18n::language()));
    let packs = langpacks::subscribe();
    cx.spawn(async move |cx| {
        while packs.recv().await.is_ok() {
            cx.update(|cx| {
                // Nudges coalesce, so whichever arrives reads the language
                // translations use now; observers hear only a real change.
                let now = mandara_i18n::language();
                if cx.try_global::<InterfaceLanguage>().is_none_or(|known| known.0 != now) {
                    cx.set_global(InterfaceLanguage(now));
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
    cx.observe(&store, move |store, cx| {
        let current = store.read(cx).get();
        let locale = current.general.locale;
        let current_typo = typography(current);
        let current_arabic = current_typo.arabic_font.as_str();
        let current_fallbacks = current_typo.fallback_fonts.as_slice();
        // Plugin languages only depend on plugin settings; skip the scan (and
        // its allocation/sort) on unrelated slider steps.
        if current.plugins.settings != last_settings {
            last_settings = current.plugins.settings.clone();
            let now = langpacks::plugin_languages(current);
            for lang in now.iter().filter(|l| !in_use.contains(l)) {
                langpacks::selected(*lang);
            }
            in_use = now;
        }
        if locale != last || current_arabic != last_arabic || current_fallbacks != last_fallbacks.as_slice() {
            if locale != last {
                last = locale;
                mandara_i18n::set_language(locale.lang());
                langpacks::selected(locale.lang());
            }
            last_arabic.clear();
            last_arabic.push_str(current_arabic);
            last_fallbacks.clear();
            last_fallbacks.extend(current_fallbacks.iter().cloned());
            crate::fonts::sync_fallbacks(&last_arabic, &last_fallbacks, cx);
            cx.refresh_windows();
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part of the bar at `x`.
    fn part(x: f32) -> Bounds<Pixels> {
        Bounds { origin: gpui::point(gpui::px(x), gpui::px(0.0)), size: gpui::size(gpui::px(30.0), gpui::px(30.0)) }
    }

    /// A screenshot closes the open panel, unless it was pinned to stay.
    #[gpui::test]
    fn a_pinned_panel_stays_for_a_screenshot(cx: &mut gpui::TestAppContext) {
        let shell = cx.new(|_| ShellState { bars: vec!["DP-1".into()], ..ShellState::default() });
        shell.update(cx, |s, cx| {
            assert!(!s.close_panel_for_shot("screenshot", cx), "nothing is open");
            s.set_panel(Some("weather".into()), cx);
            assert!(s.passing_panel());
            assert!(s.close_panel_for_shot("screenshot", cx));
            assert_eq!(s.panel, None);
            assert!(!s.passing_panel());
            s.pin_panel("weather", cx);
            assert!(!s.passing_panel(), "the capture toolbar stays beside a pinned panel");
            assert!(!s.close_panel_for_shot("screenshot", cx));
            assert!(s.is_pinned("weather"));
            s.panel = Some("screenshot".into());
            assert!(s.close_panel_for_shot("screenshot", cx), "its own panel is never in the picture");
            assert_eq!(s.panel, None);
        });
    }

    /// A panel opened by a command holds the keyboard on its own display
    /// until it closes or is pinned; one the pointer opened never does.
    #[gpui::test]
    fn a_panel_opened_by_shortcut_is_typed_into(cx: &mut gpui::TestAppContext) {
        let shell = cx.new(|_| ShellState { bars: vec!["DP-1".into(), "DP-2".into()], ..ShellState::default() });
        shell.update(cx, |s, cx| {
            s.type_into_panel(cx);
            assert!(!s.panel_types_on("DP-1"), "nothing is open");
            s.click_output = Some("DP-1".into());
            s.set_panel(Some("clipboard".into()), cx);
            s.type_into_panel(cx);
            assert!(!s.panel_types_on("DP-1"), "the click gives it the keyboard");
            s.click_output = None;
            s.type_into_panel(cx);
            assert!(s.panel_types_on("DP-1") && !s.panel_types_on("DP-2"));
            s.set_panel(None, cx);
            assert!(!s.panel_types_on("DP-1"));
            s.click_output = Some("DP-2".into());
            s.set_panel(Some("clipboard".into()), cx);
            s.click_output = None;
            assert!(!s.panel_types_on("DP-2"), "each opening asks again");
            s.type_into_panel(cx);
            s.pin_panel("clipboard", cx);
            assert!(!s.panel_types_on("DP-2"), "pinned, your windows have it");
        });
    }

    /// A panel at a part of the bar goes where the pointer rests, on that
    /// part's display; pressed, a peek stays.
    #[gpui::test]
    fn a_peek_follows_the_pointer_between_displays(cx: &mut gpui::TestAppContext) {
        let shell = cx.new(|_| ShellState { bars: vec!["DP-1".into(), "DP-2".into()], ..ShellState::default() });
        shell.update(cx, |s, cx| {
            s.click_output = Some("DP-1".into());
            s.open_panel_at("taskbar", part(10.0), true, cx);
            assert!(s.panel_peeks() && s.panel_on("DP-1").is_some());
            s.click_output = Some("DP-2".into());
            s.open_panel_at("taskbar", part(40.0), true, cx);
            assert_eq!((s.panel_on("DP-1"), s.panel_on("DP-2")), (None, Some("taskbar")));
            assert_eq!(s.panel_item(), Some(part(40.0)));
            assert!(s.panel_peeks());
            s.keep_peek(cx);
            assert!(!s.panel_peeks());
            s.open_panel_at("taskbar", part(10.0), true, cx);
            assert!(!s.panel_peeks(), "resting on another part does not make it leave again");
            s.set_panel(None, cx);
            s.click_output = None;
            s.open_panel_at("taskbar", part(10.0), true, cx);
            assert!(s.panel_peeks());
            s.type_into_panel(cx);
            assert!(!s.panel_peeks(), "typed into, it stays");
        });
    }

    /// Pressing the part a peek came out of makes it stay, and everyone
    /// drawing it hears of it: a click outside closes it from then on.
    #[gpui::test]
    fn pressing_the_part_of_a_peek_tells_the_bar(cx: &mut gpui::TestAppContext) {
        let shell = cx.new(|_| ShellState { bars: vec!["DP-1".into()], ..ShellState::default() });
        shell.update(cx, |s, cx| s.open_panel_at("taskbar", part(10.0), true, cx));
        cx.run_until_parked();
        let told = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = told.clone();
        let _watch = cx.update(|cx| cx.observe(&shell, move |_, _| count.set(count.get() + 1)));
        shell.update(cx, |s, cx| {
            s.open_panel_at("taskbar", part(10.0), false, cx);
            assert!(!s.panel_peeks());
        });
        cx.run_until_parked();
        assert_eq!(told.get(), 1);
    }

    /// The notice forgets a setting once the shell applies it (a restarted,
    /// newer shell, or a value the old one knows), or applies the whole list
    /// or section around it; a neighbouring setting doesn't count.
    #[test]
    fn a_setting_the_shell_applies_later_is_no_longer_declined() {
        let declined = ["bars.main.layout".to_string(), "desktop.widgets.items[clock-1].face".to_string()];
        let still = |applied: &[&str]| still_declined(&declined, &applied.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(still(&[]), None);
        assert_eq!(still(&["bars.main.height", "bars.main.layout_gap", "bars.mai"]), None, "only that setting or what holds it");
        assert_eq!(still(&["bars.main.layout"]), Some(vec![declined[1].clone()]));
        assert_eq!(still(&["bars.main"]), Some(vec![declined[1].clone()]));
        assert_eq!(still(&["desktop.widgets.items[clock-1]"]), Some(vec![declined[0].clone()]));
        assert_eq!(still(&["bars", "desktop.widgets"]), Some(Vec::new()));
    }

    /// A change the shell declined and a later one it applied, in that
    /// order: the later reply clears the setting while the first save is
    /// still running, so the notice never shows it.
    #[test]
    fn a_later_reply_clears_a_setting_whose_save_is_still_running() {
        let mut waiting = DeclinedWaiting::default();
        waiting.hold(vec!["bars.main.layout".into(), "studio".into()]);
        let first = waiting.tickets();
        waiting.hold(vec!["studio".into()]);
        waiting.applied(&["bars.main.layout".into()]);
        assert_eq!(waiting.release(&first), ["studio"]);
        assert!(waiting.release(&first).is_empty(), "released once");
        let second = waiting.tickets();
        waiting.hold(vec!["bars.main.layout".into()]);
        waiting.applied(&["bars".into()]);
        assert_eq!(waiting.tickets(), second, "nothing left to wait for on the third");
        assert_eq!(waiting.release(&waiting.tickets()), ["studio"]);
        assert!(waiting.tickets().is_empty());
        assert_eq!(second.len(), 1);
        // Everything it held applied: no restart waits for a save.
        waiting.hold(vec!["bars.main.layout".into()]);
        waiting.applied(&["bars".into()]);
        assert!(waiting.waiting.is_empty());
    }

    /// The repair notice counts as told only once it was posted.
    #[test]
    fn a_notice_that_couldnt_be_posted_is_not_told() {
        let told = std::cell::Cell::new(0);
        let (tx, accepted) = async_channel::bounded(1);
        drop(tx);
        mandara_services::runtime::block_on(once_posted(accepted, || told.set(told.get() + 1)));
        assert_eq!(told.get(), 0, "no notification server");
        let (tx, accepted) = async_channel::bounded(1);
        tx.try_send(true).unwrap();
        mandara_services::runtime::block_on(once_posted(accepted, || told.set(told.get() + 1)));
        assert_eq!(told.get(), 1);
    }

    /// A save releases only what was held when it was queued: a setting
    /// declined meanwhile waits for a save that has it, through retries.
    #[test]
    fn a_save_announces_only_what_it_wrote() {
        let mut waiting = DeclinedWaiting::default();
        waiting.hold(vec!["bars.main.layout".into()]);
        let queued = waiting.tickets();
        waiting.hold(vec!["studio".into()]);
        assert_eq!(waiting.release(&queued), ["bars.main.layout"]);
        // The save for `studio` failed: it waits for the retry.
        assert_eq!(waiting.tickets().len(), 1);
        let retry = waiting.tickets();
        assert_eq!(waiting.release(&retry), ["studio"]);
    }

    /// Every report advances the count, a repeat of the same setting too:
    /// a restart clears the notice only when nothing came in since.
    #[test]
    fn every_decline_counts_for_a_restart() {
        let mut waiting = DeclinedWaiting::default();
        waiting.hold(vec!["studio".into()]);
        let before = waiting.generation;
        waiting.hold(vec!["studio".into()]);
        assert_ne!(waiting.generation, before);
    }

    #[test]
    fn app_themes_are_rewritten_when_an_app_is_switched_on_or_off() {
        let palette = mandara_theme::engine::default_palette(true);
        let mut integrations = mandara_config::IntegrationsConfig::default();
        let before = app_theme_key(&palette, &integrations);
        assert_eq!(before, app_theme_key(&palette, &integrations), "an unrelated config change writes nothing");
        integrations.kitty = !integrations.kitty;
        assert_ne!(before, app_theme_key(&palette, &integrations), "a toggled app is written (or taken back) at once");
        let light = mandara_theme::engine::default_palette(false);
        assert_ne!(app_theme_key(&palette, &integrations), app_theme_key(&light, &integrations), "a new palette rewrites them");
    }

    #[test]
    fn every_integration_maps_to_its_target() {
        let all_off = mandara_config::IntegrationsConfig {
            cava: false, tmux: false, zellij: false, spicetify: false,
            version: mandara_config::upgrade::INTEGRATIONS_VERSION,
            ghostty: false,
            con: false,
            gtk4: false,
            qt6: false,
            zed: false,
            fuzzel: false,
            btop: false,
            compositor_borders: false,
            kvantum: false,
            kvantum_apply: false,
            kitty: false,
            foot: false,
            alacritty: false,
            wezterm: false,
            helix: false,
            neovim: false,
            firefox: false,
            vesktop: false,
            kde: false,
            app_themes: Default::default(),
        };
        let (t, a) = app_theme_targets(&all_off);
        assert_eq!(a, mandara_theme::templates::AppTargets::default());
        assert!(!(t.ghostty || t.con || t.gtk || t.qt6 || t.zed || t.fuzzel || t.btop || t.kvantum || t.kvantum_apply));
        let gtk = app_theme_targets(&mandara_config::IntegrationsConfig { gtk4: true, ..all_off.clone() }).0;
        assert!(gtk.gtk && !gtk.qt6);
        let con = app_theme_targets(&mandara_config::IntegrationsConfig { con: true, ..all_off.clone() }).0;
        assert!(con.con && !con.ghostty);
        let kde = app_theme_targets(&mandara_config::IntegrationsConfig { kde: true, ..all_off }).1;
        assert!(kde.kde && !kde.kitty);
    }

    #[test]
    fn default_integrations_write_nothing_outside_mandaras_folders() {
        let dir = std::env::temp_dir().join(format!("mandara-defaults-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (cache, config, data) = (dir.join("cache/mandara/themes"), dir.join("config"), dir.join("data"));
        // A user's own configs, as they might have them.
        let user: &[(&str, &str)] = &[
            ("gtk-4.0/gtk.css", "@import 'colors.css';\nbutton { color: red; }\n"),
            ("gtk-3.0/gtk.css", "window { padding: 0; }\n"),
            ("fuzzel/fuzzel.ini", "[main]\nfont=Inter\n"),
            ("ghostty/config", "theme = catppuccin\n"),
            ("kitty/kitty.conf", "font_size 11\n"),
            ("Kvantum/kvantum.kvconfig", "[General]\ntheme=KvArc\n"),
        ];
        for (rel, body) in user {
            let f = config.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, body).unwrap();
        }
        let listing = |root: &std::path::Path| -> Vec<std::path::PathBuf> {
            fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
                for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                    let p = e.path();
                    out.push(p.clone());
                    if p.is_dir() {
                        walk(&p, out);
                    }
                }
            }
            let mut out = Vec::new();
            walk(root, &mut out);
            out.sort();
            out
        };
        let before = listing(&dir);
        let (targets, apps) = app_theme_targets(&mandara_config::IntegrationsConfig::default());
        let ledger_path = config.join("mandara/generated/app-themes.toml");
        let mut ledger = mandara_theme::templates::Ledger::load(&ledger_path);
        for p in [mandara_theme::engine::default_palette(true), mandara_theme::engine::default_palette(false)] {
            let mut files = mandara_theme::templates::sync(&p, targets, &cache, &config, &mut ledger);
            files.extend(mandara_theme::templates::sync_apps(&p, apps, &cache, &config, &data, &mut ledger));
            assert!(files.is_empty(), "defaults theme no app: {files:?}");
        }
        ledger.store(&ledger_path).unwrap();
        assert_eq!(listing(&dir), before, "no file or folder appeared anywhere");
        for (rel, body) in user {
            assert_eq!(std::fs::read_to_string(config.join(rel)).unwrap(), *body, "{rel} changed");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reduced_motion_makes_theme_changes_instant() {
        let mut cfg = ShellConfig::default();
        cfg.theme.transition_ms = 700;
        assert_eq!(theme_transition(&cfg), Duration::from_millis(700));
        cfg.motion.reduce_motion = true;
        assert_eq!(theme_transition(&cfg), Duration::ZERO);
    }

    #[gpui::test]
    fn a_panel_opened_by_a_shortcut_takes_focus_on_only_one_output(cx: &mut gpui::TestAppContext) {
        use crate::dismiss::{Origin, with_origin};
        use crate::plugins::clipboard::ID;

        cx.update(|cx| {
            let shell = cx.new(|_| ShellState::default());
            shell.update(cx, |s, _| {
                s.bar_added("eDP-1");
                s.bar_added("DP-1");
            });
            with_origin(Origin::External, cx, |cx| {
                shell.update(cx, |s, cx| s.toggle_panel(ID, cx));
            });
            assert!(shell.read(cx).panel_types_on("eDP-1"));
            assert!(!shell.read(cx).panel_types_on("DP-1"));
            shell.update(cx, |s, cx| s.toggle_panel(ID, cx));
            assert!(!shell.read(cx).panel_types_on("eDP-1"));

            shell.update(cx, |s, cx| s.toggle_panel(ID, cx));
            assert!(!shell.read(cx).panel_types_on("eDP-1"), "mouse opens stay on demand");
            shell.update(cx, |s, cx| s.set_panel(None, cx));
            with_origin(Origin::External, cx, |cx| {
                shell.update(cx, |s, cx| {
                    s.click_output = Some("DP-1".into());
                    s.set_panel(Some(ID.into()), cx);
                    s.click_output = None;
                });
            });
            assert!(shell.read(cx).panel_types_on("dp-1"));
            assert!(!shell.read(cx).panel_types_on("eDP-1"));
            shell.update(cx, |s, cx| s.pin_panel(ID, cx));
            assert!(!shell.read(cx).panel_types_on("DP-1"));
            shell.update(cx, |s, cx| s.set_panel(None, cx));
            with_origin(Origin::External, cx, |cx| {
                shell.update(cx, |s, cx| s.toggle_panel("media", cx));
            });
            assert!(shell.read(cx).panel_types_on("eDP-1"), "every panel, not only the clipboard");
            shell.update(cx, |s, cx| s.set_panel(None, cx));
            shell.update(cx, |s, cx| s.toggle_panel(ID, cx));
            assert!(!shell.read(cx).panel_types_on("eDP-1"));
            shell.update(cx, |s, cx| s.type_into_panel(cx));
            assert!(shell.read(cx).panel_types_on("eDP-1"), "asked for again, now with the keyboard");
            shell.update(cx, |s, _| s.bars = vec![String::new()]);
            assert!(!shell.read(cx).panel_types_on(""), "displays without a name can't be told apart");
        });
    }

    /// Studio's Apply asks the shell to export: the edit made just before it
    /// has to be there.
    #[gpui::test]
    fn a_command_can_wait_for_the_edits_before_it(cx: &mut gpui::TestAppContext) {
        let arrived = std::rc::Rc::new(std::cell::Cell::new(false));
        let wait = |cx: &mut gpui::TestAppContext| {
            arrived.set(false);
            let arrived = arrived.clone();
            cx.update(|cx| {
                let delivered = edits_delivered(cx);
                cx.spawn(async move |_| {
                    delivered.await;
                    arrived.set(true);
                })
                .detach();
            });
            cx.run_until_parked();
        };
        wait(cx);
        assert!(arrived.get(), "nothing is on its way");
        cx.update(|cx| cx.default_global::<Delivering>().pending = 2);
        wait(cx);
        cx.update(|cx| cx.default_global::<Delivering>().answered(true));
        cx.run_until_parked();
        assert!(!arrived.get(), "one edit is still on its way");
        cx.update(|cx| cx.default_global::<Delivering>().answered(true));
        cx.run_until_parked();
        assert!(arrived.get());
    }

    /// The running shell turned an edit down: a command sent there may work
    /// with the settings from before it, also once it is saved here, as the
    /// shell reads the file a moment later.
    #[gpui::test]
    async fn after_a_refused_edit_the_shell_is_not_sure_to_be_up_to_date(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("mandara-refused-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = ConfigStore::open(dir.join("config.toml")).unwrap();
        let answers = std::cell::RefCell::new(vec![Delivery::Applied(Vec::new()), Delivery::Failed, Delivery::Applied(Vec::new())]);
        cx.update(|cx| {
            init_state(store, cx);
            cx.set_global(ConfigMirror(std::rc::Rc::new(move |_, _| {
                let (answer, reply) = async_channel::bounded(1);
                answer.try_send(answers.borrow_mut().pop()?).ok()?;
                Some(Queued { reply, offline: false })
            })));
        });
        let edit = |ms: u64, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                update_config(cx, |config| config.theme.transition_ms = ms);
                edits_delivered(cx)
            })
        };
        assert!(edit(301, cx).await, "taken");
        assert!(!edit(302, cx).await, "turned down");
        cx.update(|cx| flush_config(cx).unwrap());
        assert!(!cx.update(edits_delivered).await, "saved, but perhaps not read there yet");
        assert!(!edit(303, cx).await, "a later one says nothing about it");
        std::fs::remove_dir_all(dir).unwrap();
        // Turning a part of it down is no different.
        assert!(!Delivery::Partial { applied: vec!["bar".into()], declined: vec!["theme".into()] }.whole());
    }

    /// #22: a panel or the sidebar opened on one monitor shows on that
    /// monitor's bar only; with no output known, every bar shows it.
    #[test]
    fn panels_and_the_sidebar_show_on_their_own_output() {
        let mut s = ShellState { panel: Some("weather".into()), panel_output: Some("DP-1".into()), ..Default::default() };
        assert_eq!(s.panel_on("DP-1"), Some("weather"));
        assert_eq!(s.panel_on("dp-1"), Some("weather"));
        assert_eq!(s.panel_on("HDMI-A-1"), None);
        s.panel_output = None;
        assert_eq!(s.panel_on("HDMI-A-1"), Some("weather"));

        s.sidebar_open = true;
        s.sidebar_output = Some("HDMI-A-1".into());
        assert!(s.sidebar_visible_on("HDMI-A-1"));
        assert!(!s.sidebar_visible_on("DP-1"));

        // Overlays stay on it while they are open, not after.
        s.overlay_output = Some("HDMI-A-1".into());
        assert_eq!(s.overlay_clicked_on(), None);
        s.launcher_open = true;
        assert_eq!(s.overlay_clicked_on(), Some("HDMI-A-1"));

        s.bar_added("DP-1");
        s.bar_added("HDMI-A-1");
        s.bar_gone("DP-1");
        assert_eq!(s.bars, vec!["HDMI-A-1".to_string()]);
    }
}
