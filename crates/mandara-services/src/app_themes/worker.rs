//! One theme writer, with one coalesced request waiting behind it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use mandara_config::IntegrationsConfig;
use mandara_config::app_themes::AppThemesConfig;
use mandara_theme::templates::{AppTargets, Ledger, Targets};
use mandara_theme::{MandaraPalette, PaletteAdjustments, ThemeSource};
use parking_lot::Mutex;

use super::{
    apply::{self, Report, Theme},
    paths::Locations,
};

/// Everything an export reads, compared before cloning on the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Inputs {
    pub palette: MandaraPalette,
    pub source: ThemeSource,
    pub adjustments: PaletteAdjustments,
    pub integrations: IntegrationsConfig,
    pub font_family: String,
    pub image: PathBuf,
    /// Asked for by hand: templates with nothing changed run again too.
    pub refresh: bool,
    /// Only undo these templates (`source:app`, as `theme apps disable`
    /// takes them) if they are switched off ([`apply::retire_disabled`]),
    /// and write nothing else. [`Worker::stop_exports`] never stops it.
    pub undo_only: Option<Vec<String>>,
    /// Templates `theme apps disable` switched off while App templates was
    /// on: this full export undoes them as it syncs. If a switch-off stops
    /// it first, [`Worker::stop_exports`] undoes them alone instead (as
    /// [`Inputs::undo_only`]), and that undo answers this export's callers.
    pub retire: Vec<String>,
}

impl Inputs {
    /// An undo of the templates this export was to retire, and nothing else.
    fn retiring(&self) -> Self {
        Self { undo_only: Some(self.retire.clone()), refresh: false, retire: Vec::new(), ..self.clone() }
    }

    /// `self` as it may run once submitted: an export while App templates
    /// is on; with it off, an undo of the templates it was to retire (the
    /// handler admitted it while the plugin was on), or nothing. Checked at
    /// submission, so work a command deferred never exports after a
    /// switch-off. An undo always runs.
    pub fn admitted(mut self, plugin_on: bool) -> Option<Self> {
        if plugin_on || self.undo_only.is_some() {
            return Some(self);
        }
        if self.retire.is_empty() {
            return None;
        }
        self.undo_only = Some(std::mem::take(&mut self.retire));
        Some(self)
    }

    /// Whether `self` writes what `other` writes, whatever templates each
    /// retires: the debounced export a `theme apps disable` triggers joins
    /// the disable's own. One that refreshes does a plain one's work, not
    /// the other way round.
    fn same_export(&self, other: &Self) -> bool {
        let Self { palette, source, adjustments, integrations, font_family, image, refresh, undo_only, retire: _ } = self;
        *palette == other.palette && *source == other.source && *adjustments == other.adjustments && *integrations == other.integrations && *font_family == other.font_family && *image == other.image && (*refresh || !other.refresh) && *undo_only == other.undo_only
    }

    /// Whether running `self` does all `other` asks: the same export, and
    /// every template `other` retires among `self`'s.
    fn covers(&self, other: &Self) -> bool {
        self.same_export(other) && other.retire.iter().all(|template| self.retire.contains(template))
    }

    /// Adds the templates `other` was to retire (or undo) to this request,
    /// which replaces it: it undoes them as an undo, else retires them. (An
    /// undo takes an earlier undo's templates in [`Worker::queue`].)
    fn take_over(&mut self, other: &Self) {
        let export = self.undo_only.is_none();
        let templates = other.retire.iter().chain(other.undo_only.iter().flatten().filter(|_| export));
        let into = self.undo_only.as_mut().unwrap_or(&mut self.retire);
        for template in templates {
            if !into.contains(template) {
                into.push(template.clone());
            }
        }
    }
}

pub fn targets(i: &IntegrationsConfig) -> (Targets, AppTargets) {
    (
        Targets {
            ghostty: i.ghostty,
            con: i.con,
            gtk: i.gtk4,
            qt6: i.qt6,
            zed: i.zed,
            fuzzel: i.fuzzel,
            btop: i.btop,
            kvantum: i.kvantum,
            kvantum_apply: i.kvantum_apply,
        },
        AppTargets {
            cava: i.cava,
            tmux: i.tmux,
            zellij: i.zellij,
            spicetify: i.spicetify,
            kitty: i.kitty,
            foot: i.foot,
            alacritty: i.alacritty,
            wezterm: i.wezterm,
            helix: i.helix,
            neovim: i.neovim,
            firefox: i.firefox,
            vesktop: i.vesktop,
            kde: i.kde,
        },
    )
}

/// Callers waiting for the same export share its result; repeated commands
/// cannot retain an unbounded number of reply channels.
const MAX_WAITERS: usize = 8;

/// Templates the requests waiting or under way may carry, together, before
/// another `theme apps disable` hears the worker is busy instead of being
/// merged: merging stays cheap, and none is dropped without a word.
const MAX_TEMPLATES: usize = 128;

const BUSY: &str = "app themes are busy; try again in a moment";
const REPLACED: &str = "a newer app-theme request replaced this one";
/// An export App templates' switch-off stopped (translated where it is
/// shown, see `mandara_i18n::t`).
pub const STOPPED: &str = mandara_i18n::tk("App templates was switched off");

/// Whether `report` answers an export that never got to its end: refused,
/// replaced or stopped. One that failed did.
pub fn dropped(report: &Report) -> bool {
    report.errors.get("export").is_some_and(|error| [BUSY, REPLACED, STOPPED].contains(&error.as_str()))
}

struct Request {
    inputs: Arc<Inputs>,
    generation: u64,
    force: bool,
    replies: Vec<async_channel::Sender<Arc<Report>>>,
}

#[derive(Default)]
struct Requests {
    pending: Option<Request>,
    active: Option<Request>,
    completed: Option<Arc<Inputs>>,
    status: Arc<Report>,
}

trait Exporter: Send + Sync + 'static {
    fn export(
        &self,
        inputs: &Inputs,
        cancel: &AtomicBool,
        superseded: &dyn Fn() -> bool,
    ) -> anyhow::Result<Report>;
}
/// The app-theme settings as they are now ([`Worker::settings`]), which an
/// undo reads as it starts.
type Live = Arc<Mutex<Option<Arc<AppThemesConfig>>>>;

struct Native(Live);
impl Exporter for Native {
    fn export(
        &self,
        inputs: &Inputs,
        cancel: &AtomicBool,
        superseded: &dyn Fn() -> bool,
    ) -> anyhow::Result<Report> {
        export_with(inputs, &Locations::current()?, cancel, superseded, &|| self.0.lock().clone())
    }
}

pub struct Worker {
    wake: async_channel::Sender<()>,
    requests: Arc<Mutex<Requests>>,
    generation: Arc<AtomicU64>,
    /// Exports (not undos) up to this generation were stopped by
    /// [`Worker::stop_exports`].
    stopped: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    live: Live,
}

/// Whether [`Worker::stop_exports`] stopped this request: every export
/// submitted before it, never an undo.
fn stopped(inputs: &Inputs, generation: u64, stopped: &AtomicU64) -> bool {
    inputs.undo_only.is_none() && generation <= stopped.load(Ordering::Acquire)
}

fn failed(error: impl Into<String>) -> Arc<Report> {
    Arc::new(Report {
        errors: [("export".into(), error.into())].into(),
        ..Default::default()
    })
}

impl Default for Worker {
    fn default() -> Self {
        let live = Live::default();
        Self::with(Native(live.clone()), live)
    }
}

impl Worker {
    #[cfg(test)]
    fn new(exporter: impl Exporter) -> Self {
        Self::with(exporter, Live::default())
    }

    fn with(exporter: impl Exporter, live: Live) -> Self {
        let (wake, receiver) = async_channel::bounded(1);
        let requests = Arc::new(Mutex::new(Requests::default()));
        let generation = Arc::new(AtomicU64::new(0));
        let stop_mark = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (queue, latest, shutdown, stop) = (requests.clone(), generation.clone(), cancel.clone(), stop_mark.clone());
        let exporter = Arc::new(exporter);
        crate::runtime::spawn("app-themes", async move {
            while receiver.recv().await.is_ok() {
                loop {
                    let next = {
                        let mut requests = queue.lock();
                        requests.pending.take().map(|request| {
                            let next = (request.inputs.clone(), request.generation, request.force);
                            requests.active = Some(request);
                            next
                        })
                    };
                    let Some((inputs, generation, force)) = next else {
                        break;
                    };
                    if shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    let previous = {
                        let requests = queue.lock();
                        (!force && requests.completed.as_deref().is_some_and(|completed| completed.covers(&inputs)))
                            .then(|| requests.status.clone())
                    };
                    let (report, finished) = if let Some(previous) = previous {
                        (previous, true)
                    } else {
                        let (job, latest, shutdown, stop, exporter) = (
                            inputs.clone(),
                            latest.clone(),
                            shutdown.clone(),
                            stop.clone(),
                            exporter.clone(),
                        );
                        crate::runtime::unblock(move || {
                            // A switch-off stops an export like a newer
                            // request does: after the lock, between apps and
                            // templates, before the next setup command.
                            let switched_off = || stopped(&job, generation, &stop);
                            let superseded = || latest.load(Ordering::Acquire) != generation || switched_off();
                            let ended = || {
                                (superseded() || shutdown.load(Ordering::Acquire))
                                    .then(|| (failed(if switched_off() { STOPPED } else { REPLACED }), false))
                            };
                            if let Some(ended) = ended() {
                                return ended;
                            }
                            let result = exporter.export(&job, &shutdown, &superseded);
                            if let Some(ended) = ended() {
                                return ended;
                            }
                            let report = result
                                .map(Arc::new)
                                .unwrap_or_else(|error| failed(format!("{error:#}")));
                            let finished = report.errors.is_empty();
                            (report, finished)
                        })
                        .await
                    };
                    let active = {
                        let mut requests = queue.lock();
                        // An export stopped as it finished isn't reused once
                        // App templates is back on.
                        // Nor is an undo kept: it is never joined.
                        let finished = finished && !stopped(&inputs, generation, &stop) && inputs.undo_only.is_none();
                        requests.completed = finished.then_some(inputs);
                        requests.status = report.clone();
                        requests.active.take()
                    };
                    if let Some(request) = active {
                        for reply in request.replies {
                            let _ = reply.try_send(report.clone());
                        }
                    }
                }
            }
        });
        Self {
            wake,
            requests,
            generation,
            stopped: stop_mark,
            cancel,
            live,
        }
    }

    /// The app-theme settings are now `now`: an undo waiting or about to
    /// start reads them, not the ones it was submitted with, so a template
    /// switched back on, or setup commands switched off, meanwhile count.
    /// Copied only when they changed.
    pub fn settings(&self, now: &AppThemesConfig) {
        let mut live = self.live.lock();
        if live.as_deref() != Some(now) {
            *live = Some(Arc::new(now.clone()));
        }
    }

    /// Nothing waiting or under way.
    pub fn idle(&self) -> bool {
        let requests = self.requests.lock();
        requests.pending.is_none() && requests.active.is_none()
    }

    pub fn submit(&self, inputs: Inputs, force: bool) -> async_channel::Receiver<Arc<Report>> {
        let (reply, receiver) = async_channel::bounded(1);
        if self.full(&inputs) {
            let _ = reply.try_send(failed(BUSY));
        } else {
            self.queue(inputs, force, vec![reply]);
        }
        receiver
    }

    /// Whether the templates `inputs` names would take those waiting and
    /// under way past [`MAX_TEMPLATES`]. Each counts once: one the waiting
    /// request took over from the one under way, or one asked again, adds
    /// nothing; a stopped export carries none on.
    fn full(&self, inputs: &Inputs) -> bool {
        fn named(inputs: &Inputs) -> impl Iterator<Item = &str> {
            inputs.retire.iter().chain(inputs.undo_only.iter().flatten()).map(String::as_str)
        }
        if named(inputs).next().is_none() {
            return false;
        }
        let requests = self.requests.lock();
        let running = requests.active.iter().filter(|request| !stopped(&request.inputs, request.generation, &self.stopped));
        let mut held: std::collections::HashSet<&str> = requests.pending.iter().chain(running).flat_map(|request| named(&request.inputs)).collect();
        held.extend(named(inputs));
        held.len() > MAX_TEMPLATES
    }

    /// Queues `inputs` for the callers waiting on `replies` (several when a
    /// stopped export hands its callers over).
    fn queue(&self, mut inputs: Inputs, force: bool, mut replies: Vec<async_channel::Sender<Arc<Report>>>) {
        let mut requests = self.requests.lock();
        if !force {
            // A waiting request takes on what this one retires; one under
            // way is joined only when it already retires all of it.
            let matching_pending = requests
                .pending
                .as_ref()
                .is_some_and(|request| request.inputs.same_export(&inputs));
            // A stopped export is never joined: it writes nothing more.
            let matching_active = requests.pending.is_none()
                && requests.active.as_ref().is_some_and(|request| {
                    request.inputs.covers(&inputs) && !stopped(&request.inputs, request.generation, &self.stopped)
                });
            let matching = if matching_pending {
                requests.pending.as_mut()
            } else if matching_active {
                requests.active.as_mut()
            } else {
                None
            };
            if let Some(request) = matching {
                if !request.inputs.covers(&inputs) {
                    Arc::make_mut(&mut request.inputs).take_over(&inputs);
                }
                if request.replies.len() + replies.len() <= MAX_WAITERS {
                    request.replies.append(&mut replies);
                } else {
                    let busy = failed(BUSY);
                    for reply in replies {
                        let _ = reply.try_send(busy.clone());
                    }
                }
                return;
            }
        }
        if let Some(undo) = inputs.undo_only.as_mut() {
            // An undo replacing another (a second `theme apps disable` before
            // the first finished) takes the first one's templates with it, so
            // every template asked for is undone, and its callers while they
            // fit (the rest hear that this newer request replaced theirs).
            let Requests { pending, active, .. } = &mut *requests;
            let earlier = pending.as_mut().into_iter().chain(active.as_mut());
            for request in earlier.filter(|request| request.inputs.undo_only.is_some()) {
                for template in request.inputs.undo_only.iter().flatten() {
                    if !undo.contains(template) {
                        undo.push(template.clone());
                    }
                }
                if replies.len() + request.replies.len() <= MAX_WAITERS {
                    replies.append(&mut request.replies);
                }
            }
        }
        // This request replaces the one waiting and supersedes the one under
        // way (a stopped export already left its undo): the templates they
        // were to retire or undo are this one's to retire or undo instead.
        // Callers who asked for templates to be undone wait for this one,
        // which undoes them; those of a plain export hear it was replaced.
        let Requests { pending, active, .. } = &mut *requests;
        let superseded = active.as_mut().filter(|request| !stopped(&request.inputs, request.generation, &self.stopped));
        for request in pending.iter_mut().chain(superseded) {
            inputs.take_over(&request.inputs);
            let carries = request.inputs.undo_only.is_some() || !request.inputs.retire.is_empty();
            if carries && replies.len() + request.replies.len() <= MAX_WAITERS {
                replies.append(&mut request.replies);
            }
        }
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(old) = requests.pending.take() {
            let report = failed(REPLACED);
            for reply in old.replies {
                let _ = reply.try_send(report.clone());
            }
        }
        requests.pending = Some(Request {
            inputs: Arc::new(inputs),
            generation,
            force,
            replies,
        });
        let _ = self.wake.force_send(());
    }

    /// App templates was switched off: every export queued or running
    /// stops writing. One waiting is dropped; one under way stops after the
    /// lock, between apps and templates and before the next setup command
    /// (an app, template or setup command already under way finishes). Undo
    /// requests carry on, and the next export after this one starts fresh.
    /// The templates the stopped exports were to undo (`theme apps disable`
    /// switched them off, [`Inputs::retire`]) are undone alone in their
    /// place, by `now`, the integrations as they are at the switch-off (what
    /// is switched off, and whether setup commands may run), never a queued
    /// snapshot; that undo answers their callers. An export an earlier
    /// switch-off already stopped handed its templates to that switch-off's
    /// undo and adds nothing more.
    pub fn stop_exports(&self, now: &IntegrationsConfig) {
        let retire = {
            let mut requests = self.requests.lock();
            let active_running = requests.active.as_ref().is_some_and(|request| !stopped(&request.inputs, request.generation, &self.stopped));
            self.stopped.fetch_max(self.generation.load(Ordering::Acquire), Ordering::AcqRel);
            requests.completed = None;
            let Requests { pending, active, .. } = &mut *requests;
            // The pending request is the newest; the active one's callers
            // join it. A stopped export that retires nothing just ends.
            let pending = pending.take_if(|request| request.inputs.undo_only.is_none());
            let active = active.as_mut().filter(|request| active_running && request.inputs.undo_only.is_none() && !request.inputs.retire.is_empty());
            let mut undo: Option<(Inputs, Vec<async_channel::Sender<Arc<Report>>>)> = None;
            for (inputs, replies) in pending.map(|request| (request.inputs, request.replies)).into_iter().chain(active.map(|request| (request.inputs.clone(), std::mem::take(&mut request.replies)))) {
                if inputs.retire.is_empty() {
                    let report = failed(STOPPED);
                    for reply in replies {
                        let _ = reply.try_send(report.clone());
                    }
                    continue;
                }
                match &mut undo {
                    // The newest configuration decides; older requests add
                    // only their templates and callers.
                    Some((newest, waiting)) => {
                        newest.take_over(&inputs);
                        waiting.extend(replies);
                    }
                    None => undo = Some((inputs.retiring(), replies)),
                }
            }
            undo
        };
        if let Some((mut undo, replies)) = retire {
            undo.integrations = now.clone();
            self.queue(undo, true, replies);
        }
    }

    pub fn status(&self) -> Arc<Report> {
        self.requests.lock().status.clone()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let mut requests = self.requests.lock();
        requests.pending = None;
        requests.completed = None;
    }
}

#[cfg(test)]
fn export_at(
    inputs: &Inputs,
    locations: &Locations,
    cancel: &AtomicBool,
    superseded: &dyn Fn() -> bool,
) -> anyhow::Result<Report> {
    export_with(inputs, locations, cancel, superseded, &|| None)
}

/// Takes every app's colours back, as if each were switched off (an
/// uninstall): files go back to what they were and setup commands undo
/// themselves, unless `hooks` is off.
pub fn take_back(locations: &Locations, hooks: bool) -> anyhow::Result<Report> {
    let mut integrations = IntegrationsConfig::default();
    integrations.app_themes.run_hooks = hooks;
    let inputs = Inputs {
        palette: mandara_theme::engine::default_palette(true),
        source: ThemeSource::default(),
        adjustments: Default::default(),
        integrations,
        font_family: String::new(),
        image: PathBuf::new(),
        refresh: false,
        undo_only: None,
        retire: Vec::new(),
    };
    export_with(&inputs, locations, &AtomicBool::new(false), &|| false, &|| None)
}

/// Runs `inputs`; an undo goes by `latest`, the settings as they are when
/// it starts (its own when none were given).
fn export_with(
    inputs: &Inputs,
    locations: &Locations,
    cancel: &AtomicBool,
    superseded: &dyn Fn() -> bool,
    latest: &dyn Fn() -> Option<Arc<AppThemesConfig>>,
) -> anyhow::Result<Report> {
    if let Some(templates) = &inputs.undo_only {
        let now = latest();
        // No apply ever took the lock here (it creates this folder first):
        // nothing to undo, and nothing created. Otherwise wait for an apply
        // under way (Studio's or the shell's) before reading its record, so
        // the first apply's record is never missed.
        // A template switched back on since is reported in both cases.
        if !super::file_io::present(&locations.config.join("mandara/generated"))? {
            let report = apply::still_on(now.as_deref().unwrap_or(&inputs.integrations.app_themes), templates);
            forget_solved(&mut LOGGED.lock(), templates, &report.errors);
            return Ok(report);
        }
        let _lock = locations.lock()?;
        if superseded() || cancel.load(Ordering::Acquire) {
            return Ok(Report::default());
        }
        // Read again once the lock is ours: whatever changed while it
        // waited (a template back on, setup commands off) decides.
        let now = latest().or(now);
        let report = apply::retire_disabled(now.as_deref().unwrap_or(&inputs.integrations.app_themes), templates, locations, cancel, superseded)?;
        forget_solved(&mut LOGGED.lock(), templates, &report.errors);
        return Ok(report);
    }
    let generated = locations.config.join("mandara/generated");
    let ledger_path = locations.ledger();
    let (targets, apps) = targets(&inputs.integrations);
    if !inputs.integrations.any_app()
        && !super::file_io::present(&ledger_path)?
        && !super::file_io::present(&locations.applied())?
    {
        return Ok(Report::default());
    }
    std::fs::create_dir_all(&generated)?;
    let _lock = locations.lock()?;
    if superseded() || cancel.load(Ordering::Acquire) {
        return Ok(Report::default());
    }
    let cache = locations.cache.join("mandara/themes");
    let mut ledger = Ledger::read(&ledger_path)?;
    // Checked before each built-in app, Flatpak folder and post-action: the
    // one under way finishes and records what it owns.
    let ended = || superseded() || cancel.load(Ordering::Acquire);
    let mut native = mandara_theme::templates::sync_checked(
        &inputs.palette,
        targets,
        &cache,
        &locations.config,
        &mut ledger,
        &ended,
    );
    if ended() {
        ledger.store(&ledger_path)?;
        return Ok(Report { files: native.files, errors: native.errors, ..Default::default() });
    }
    if targets.gtk {
        use mandara_theme::templates::{gtk, gtk_flatpak_directories, install_gtk_stylesheet};
        match gtk_flatpak_directories(&locations.home, "gtk-4.0") {
            Ok(directories) => {
                let body = gtk(&inputs.palette);
                for directory in directories {
                    if ended() {
                        break;
                    }
                    match install_gtk_stylesheet(&mut ledger, "gtk", &directory, "mandara-colors.css", &body) {
                        Ok(paths) => native.files.extend(paths),
                        Err(error) => { native.errors.insert(directory.display().to_string(), error.to_string()); }
                    }
                }
            }
            Err(error) => { native.errors.insert("gtk".into(), error.to_string()); }
        }
    }
    native.append(mandara_theme::templates::sync_apps_checked(
        &inputs.palette,
        apps,
        &cache,
        &locations.config,
        &locations.data,
        &mut ledger,
        &ended,
    ));
    ledger.store(&ledger_path)?;
    if ended() {
        return Ok(Report { files: native.files, errors: native.errors, ..Default::default() });
    }
    // Built-in KDE / Qt switches write the scheme files above; apply them so
    // Dolphin and other Qt apps actually read Mandara's palette (not a stale
    // qt6ct path or an unselected .colors file). Turning a switch off puts
    // back only the preference keys Mandara owns.
    if apps.kde {
        let scheme = locations.data.join("color-schemes/Mandara.colors");
        // Only select a scheme Mandara just wrote (or confirmed unchanged).
        // A rejected destination must not pull another template's colours
        // into kdeglobals.
        if native.files.iter().any(|path| path == &scheme)
            && let Err(error) = super::post_action::run("kde-color-scheme", "kde", &[scheme], locations)
        {
            native.errors.insert("kde".into(), error.to_string());
        }
    } else if let Err(error) = super::post_action::undo("kde", locations) {
        native.errors.insert("kde".into(), error.to_string());
    }
    if ended() {
        return Ok(Report { files: native.files, errors: native.errors, ..Default::default() });
    }
    if targets.qt6 {
        for toolkit in ["qt6ct", "qt5ct"] {
            let scheme = locations.config.join(toolkit).join("colors/mandara.conf");
            if !native.files.iter().any(|path| path == &scheme) {
                continue;
            }
            if ended() {
                break;
            }
            if let Err(error) = super::post_action::run("qt-color-scheme", "qt", &[scheme], locations) {
                native.errors.insert(toolkit.into(), error.to_string());
            }
        }
    } else if let Err(error) = super::post_action::undo("qt", locations) {
        native.errors.insert("qt".into(), error.to_string());
    }
    if ended() {
        return Ok(Report { files: native.files, errors: native.errors, ..Default::default() });
    }
    // btop shows a theme only once its config names it.
    if targets.btop {
        let theme = locations.config.join("btop/themes/mandara.theme");
        if native.files.contains(&theme)
            && let Err(error) = super::post_action::run("btop-theme", "btop", &[theme], locations)
        {
            native.errors.insert("btop".into(), error.to_string());
        }
    } else if let Err(error) = super::post_action::undo("btop", locations) {
        native.errors.insert("btop".into(), error.to_string());
    }
    if superseded() {
        return Ok(Report {
            files: native.files,
            errors: native.errors,
            ..Default::default()
        });
    }
    let custom = &inputs.integrations.app_themes;
    // Resolving wallpaper colors is unnecessary when no custom entry is on.
    let other = if custom.any_enabled() {
        inputs
            .source
            .resolve(!inputs.palette.is_dark)?
            .palette
            .adjusted(&inputs.adjustments)
    } else {
        inputs.palette.clone()
    };
    let theme = Theme {
        palette: inputs.palette.clone(),
        other,
        font_family: inputs.font_family.clone(),
        image: inputs.image.clone(),
        refresh: inputs.refresh,
    };
    let mut report = apply::sync(custom, &theme, locations, cancel, superseded)?;
    report.files.extend(native.files);
    report.errors.extend(native.errors);
    for (entry, error) in newly_failing(&mut LOGGED.lock(), &report.errors) {
        tracing::warn!("app theme {entry}: {error}");
    }
    Ok(report)
}

/// The errors last logged, by template.
static LOGGED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// After `templates` were switched off: an error one of them no longer has
/// is said again should it come back.
fn forget_solved(logged: &mut BTreeMap<String, String>, templates: &[String], errors: &BTreeMap<String, String>) {
    for template in templates.iter().filter(|template| !errors.contains_key(*template)) {
        logged.remove(template);
    }
}

/// The errors that are not the ones already logged, which `logged` then
/// holds: a wallpaper slideshow exports every few minutes, and a template
/// waiting for its owner says so once, not at every change.
fn newly_failing<'a>(logged: &mut BTreeMap<String, String>, errors: &'a BTreeMap<String, String>) -> Vec<(&'a str, &'a str)> {
    if logged == errors {
        return Vec::new();
    }
    let new = errors.iter().filter(|(entry, error)| logged.get(*entry) != Some(*error)).map(|(entry, error)| (entry.as_str(), error.as_str())).collect();
    logged.clone_from(errors);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mock {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        started: std::sync::mpsc::Sender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        /// What each export was asked to undo.
        undos: Arc<std::sync::Mutex<Vec<Option<Vec<String>>>>>,
        /// What each export was asked to retire.
        retires: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        /// Whether the first export, once released, would stop before its
        /// next app or template.
        first_stopped: Arc<AtomicBool>,
        /// Every request it ran, whole.
        seen: Arc<std::sync::Mutex<Vec<Inputs>>>,
    }
    impl Exporter for Mock {
        fn export(
            &self,
            inputs: &Inputs,
            _: &AtomicBool,
            superseded: &dyn Fn() -> bool,
        ) -> anyhow::Result<Report> {
            let number = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.undos.lock().unwrap().push(inputs.undo_only.clone());
            self.retires.lock().unwrap().push(inputs.retire.clone());
            self.seen.lock().unwrap().push(inputs.clone());
            if number == 1 {
                self.started.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                self.first_stopped.store(superseded(), Ordering::SeqCst);
            }
            Ok(Report {
                files: vec![number.to_string().into()],
                ..Default::default()
            })
        }
    }
    fn inputs() -> Inputs {
        Inputs {
            palette: mandara_theme::engine::default_palette(true),
            source: ThemeSource::default(),
            adjustments: Default::default(),
            integrations: Default::default(),
            font_family: "Inter".into(),
            image: "wallpaper.webp".into(),
            refresh: false,
            undo_only: None,
            retire: Vec::new(),
        }
    }

    /// An uninstall: the app's own file is what it was before Mandara.
    #[test]
    fn taking_everything_back_leaves_your_files_as_they_were() {
        let root = tempfile::tempdir().unwrap();
        let at = locations(root.path());
        let css = at.config.join("gtk-4.0/gtk.css");
        std::fs::create_dir_all(css.parent().unwrap()).unwrap();
        std::fs::write(&css, "/* mine */\n").unwrap();
        // Nothing was ever exported: nothing is created.
        assert_eq!(take_back(&at, true).unwrap().errors, BTreeMap::new());
        assert!(!at.config.join("mandara").exists());
        let mut on = inputs();
        on.integrations.gtk4 = true;
        on.integrations.ghostty = true;
        export_at(&on, &at, &AtomicBool::new(false), &|| false).unwrap();
        assert_ne!(std::fs::read_to_string(&css).unwrap(), "/* mine */\n");
        assert_eq!(take_back(&at, true).unwrap().errors, BTreeMap::new());
        assert_eq!(std::fs::read_to_string(&css).unwrap(), "/* mine */\n");
        assert!(!at.config.join("gtk-4.0/mandara-colors.css").exists());
    }

    #[test]
    fn an_error_is_logged_once_until_it_changes() {
        let errors = |list: &[(&str, &str)]| list.iter().map(|(entry, error)| (entry.to_string(), error.to_string())).collect::<BTreeMap<_, _>>();
        let mut logged = BTreeMap::new();
        let first = errors(&[("a", "missing"), ("b", "broken")]);
        assert_eq!(newly_failing(&mut logged, &first), [("a", "missing"), ("b", "broken")]);
        assert!(newly_failing(&mut logged, &first).is_empty(), "the same export again");
        assert_eq!(newly_failing(&mut logged, &errors(&[("a", "refused"), ("b", "broken")])), [("a", "refused")]);
        assert!(newly_failing(&mut logged, &errors(&[])).is_empty(), "fixed");
        assert_eq!(newly_failing(&mut logged, &first), [("a", "missing"), ("b", "broken")], "back after it was fixed");
    }

    #[test]
    fn a_switched_off_templates_error_is_said_again_if_it_returns() {
        let errors = BTreeMap::from([("a".to_string(), "missing".to_string()), ("b".to_string(), "broken".to_string())]);
        let mut logged = errors.clone();
        forget_solved(&mut logged, &["a".into()], &BTreeMap::new());
        assert_eq!(newly_failing(&mut logged, &errors), [("a", "missing")], "and only that one");
        forget_solved(&mut logged, &["a".into()], &errors);
        assert!(newly_failing(&mut logged, &errors).is_empty(), "it could not be undone: still the same error");
    }

    #[test]
    fn undo_only_writes_no_app_theme() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let mut job = inputs();
        job.integrations.ghostty = true;
        job.undo_only = Some(vec!["user:gone".into()]);
        let report = export_at(&job, &locations, &AtomicBool::new(false), &|| false).unwrap();
        assert!(report.files.is_empty() && report.errors.is_empty());
        assert!(!locations.config.join("mandara/generated").exists() && !locations.cache.join("mandara/themes").exists(), "no theme is written");
        job.undo_only = None;
        assert!(!export_at(&job, &locations, &AtomicBool::new(false), &|| false).unwrap().files.is_empty(), "a normal export does write");
    }

    fn locations(root: &std::path::Path) -> Locations {
        Locations {
            home: root.into(),
            config: root.join("config"),
            cache: root.join("cache"),
            data: root.join("data"),
            state: root.join("state"),
        }
    }

    #[test]
    fn built_in_imports_and_custom_whole_files_share_one_ownership_record() {
        use mandara_theme::templates::custom::{Paths, Template};
        for custom_first in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let locations = locations(root.path());
            let css = locations.config.join("gtk-4.0/gtk.css");
            std::fs::create_dir_all(css.parent().unwrap()).unwrap();
            std::fs::write(&css, "/* personal */\n").unwrap();
            let mut inputs = inputs();
            let custom = Template { enabled: true, content: Some("/* custom */\n".into()), output_path: Paths::One(css.clone()), ..Default::default() };
            if custom_first { inputs.integrations.app_themes.user.insert("gtk-file".into(), custom.clone()); }
            else { inputs.integrations.gtk4 = true; }
            let cancel = AtomicBool::new(false);
            assert!(export_at(&inputs, &locations, &cancel, &||false).unwrap().errors.is_empty());
            if custom_first { inputs.integrations.gtk4 = true; }
            else { inputs.integrations.app_themes.user.insert("gtk-file".into(), custom); }
            assert!(!export_at(&inputs, &locations, &cancel, &||false).unwrap().errors.is_empty());
            inputs.integrations.gtk4 = false;
            inputs.integrations.app_themes.user.clear();
            assert!(export_at(&inputs, &locations, &cancel, &||false).unwrap().errors.is_empty());
            assert_eq!(std::fs::read_to_string(css).unwrap(), "/* personal */\n");
        }
    }

    #[test]
    fn gtk_exports_reach_flatpak_namespaces_and_restore_personal_styles() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let css = locations.home.join(".var/app/io.github.screwys.Rufin/config/gtk-4.0/gtk.css");
        std::fs::create_dir_all(css.parent().unwrap()).unwrap();
        std::fs::write(&css, "/* personal */\n").unwrap();
        let mut inputs = inputs();
        inputs.integrations.gtk4 = true;
        let cancel = AtomicBool::new(false);
        for dark in [true, false] {
            inputs.palette = mandara_theme::engine::default_palette(dark);
            let report = export_at(&inputs, &locations, &cancel, &||false).unwrap();
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            assert!(report.files.contains(&css));
            assert_eq!(std::fs::read_to_string(css.with_file_name("mandara-colors.css")).unwrap(), mandara_theme::templates::gtk(&inputs.palette));
        }
        inputs.integrations.gtk4 = false;
        assert!(export_at(&inputs, &locations, &cancel, &||false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&css).unwrap(), "/* personal */\n");
        assert!(!css.with_file_name("mandara-colors.css").exists());
        assert!(!locations.home.join(".var/app/io.github.celluloid_player.Celluloid").exists());
    }

    #[test]
    fn disabled_exports_do_not_create_folders_or_ownership_records() {
        let root = tempfile::tempdir().unwrap();
        let report = export_at(&inputs(), &locations(root.path()), &AtomicBool::new(false), &||false).unwrap();
        assert!(report.files.is_empty() && report.errors.is_empty());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn native_write_and_restore_failures_are_returned_to_the_caller() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        std::fs::create_dir_all(&locations.config).unwrap();
        std::fs::write(locations.config.join("ghostty"), "a file blocks the theme directory").unwrap();
        let mut inputs = inputs();
        inputs.integrations.ghostty = true;
        let report = export_at(&inputs, &locations, &AtomicBool::new(false), &||false).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors.keys().next().unwrap().ends_with("ghostty/themes/mandara"));

        std::fs::remove_file(locations.config.join("ghostty")).unwrap();
        let target = locations.config.join("ghostty/themes/mandara");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "original").unwrap();
        assert!(export_at(&inputs, &locations, &AtomicBool::new(false), &||false).unwrap().errors.is_empty());
        let ledger_path = locations.config.join("mandara/generated/app-themes.toml");
        let ledger = Ledger::read(&ledger_path).unwrap();
        let entry = ledger.files.values().next().unwrap();
        std::fs::remove_file(entry.backup.as_ref().unwrap()).unwrap();
        inputs.integrations.ghostty = false;
        let report = export_at(&inputs, &locations, &AtomicBool::new(false), &||false).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors.values().next().unwrap().contains("backup is missing"));
        assert!(target.exists());
        assert_eq!(Ledger::read(&ledger_path).unwrap().files.len(), 1);
    }

    #[test]
    fn automatic_exports_join_a_forced_update_and_do_not_cancel_it_or_repeat_hooks() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (started, waiting) = std::sync::mpsc::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let worker = Worker::new(Mock {
            calls: calls.clone(),
            started,
            release: std::sync::Mutex::new(blocked),
            undos: Default::default(),
            retires: Default::default(),
            first_stopped: Default::default(),
            seen: Default::default(),
        });
        let first = worker.submit(inputs(), true);
        waiting.recv().unwrap();
        let update = worker.submit(inputs(), true);
        let automatic = worker.submit(inputs(), false);
        release.send(()).unwrap();
        assert!(!first.recv_blocking().unwrap().errors.is_empty());
        let updated = update.recv_blocking().unwrap();
        let joined = automatic.recv_blocking().unwrap();
        assert!(Arc::ptr_eq(&updated, &joined));
        assert_eq!(updated.files, vec![PathBuf::from("2")]);
        let cached = worker.submit(inputs(), false).recv_blocking().unwrap();
        assert!(Arc::ptr_eq(&updated, &cached));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// A worker whose first export waits for `release`, with what its
    /// exports saw.
    struct Blocked {
        worker: Worker,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        undos: Arc<std::sync::Mutex<Vec<Option<Vec<String>>>>>,
        retires: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        first_stopped: Arc<AtomicBool>,
        seen: Arc<std::sync::Mutex<Vec<Inputs>>>,
        started: std::sync::mpsc::Receiver<()>,
        release: std::sync::mpsc::Sender<()>,
    }
    fn blocked() -> Blocked {
        let (calls, undos, retires, first_stopped, seen) = (Arc::new(std::sync::atomic::AtomicUsize::new(0)), Arc::default(), Arc::default(), Arc::new(AtomicBool::new(false)), Arc::default());
        let (started, waiting) = std::sync::mpsc::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let worker = Worker::new(Mock { calls: calls.clone(), started, release: std::sync::Mutex::new(blocked), undos: Arc::clone(&undos), retires: Arc::clone(&retires), first_stopped: first_stopped.clone(), seen: Arc::clone(&seen) });
        Blocked { worker, calls, undos, retires, first_stopped, seen, started: waiting, release }
    }
    fn stopped_report(report: &Report) -> bool {
        report.errors.values().any(|error| error == STOPPED)
    }
    fn undo(templates: &[&str]) -> Inputs {
        Inputs { undo_only: Some(templates.iter().map(|t| (*t).to_owned()).collect()), ..inputs() }
    }

    #[test]
    fn switching_app_templates_off_stops_queued_and_running_exports() {
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let mut other = inputs();
        other.font_family = "Other".into();
        let queued = b.worker.submit(other, false);
        b.worker.stop_exports(&inputs().integrations);
        // The export waiting behind it never starts.
        assert!(stopped_report(&queued.recv_blocking().unwrap()));
        b.release.send(()).unwrap();
        // The one under way stops before its next app or template: no newer
        // request exists, only the switch-off.
        assert!(stopped_report(&running.recv_blocking().unwrap()));
        assert!(b.first_stopped.load(Ordering::SeqCst));
        assert_eq!(b.calls.load(Ordering::SeqCst), 1);
        // Back on: the same export runs afresh instead of reusing anything.
        let fresh = b.worker.submit(inputs(), false).recv_blocking().unwrap();
        assert!(fresh.errors.is_empty(), "{:?}", fresh.errors);
        assert_eq!(fresh.files, vec![PathBuf::from("2")]);
        assert_eq!(b.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn switching_back_on_never_joins_a_stopped_export() {
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        b.worker.stop_exports(&inputs().integrations);
        // Back on before the stopped export finished, with the same inputs.
        let fresh = b.worker.submit(inputs(), false);
        b.release.send(()).unwrap();
        assert!(!running.recv_blocking().unwrap().errors.is_empty());
        let fresh = fresh.recv_blocking().unwrap();
        assert!(fresh.errors.is_empty(), "{:?}", fresh.errors);
        assert_eq!(b.calls.load(Ordering::SeqCst), 2);
        // And an export finished before the switch-off isn't reused after it.
        b.worker.stop_exports(&inputs().integrations);
        assert!(b.worker.submit(inputs(), false).recv_blocking().unwrap().errors.is_empty());
        assert_eq!(b.calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn undos_carry_on_through_a_switch_off() {
        // An undo under way finishes.
        let b = blocked();
        let running = b.worker.submit(undo(&["user:a"]), true);
        b.started.recv().unwrap();
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        assert!(running.recv_blocking().unwrap().errors.is_empty());
        assert!(!b.first_stopped.load(Ordering::SeqCst));
        // An undo waiting behind a stopped export still runs.
        let b = blocked();
        let export = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let waiting = b.worker.submit(undo(&["user:a"]), true);
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        assert!(!export.recv_blocking().unwrap().errors.is_empty());
        assert!(waiting.recv_blocking().unwrap().errors.is_empty());
        assert_eq!(*b.undos.lock().unwrap(), vec![None, Some(vec!["user:a".to_owned()])]);
    }

    #[test]
    fn a_second_undo_takes_the_first_ones_templates_and_callers_along() {
        let b = blocked();
        let first = b.worker.submit(undo(&["user:a"]), true);
        b.started.recv().unwrap();
        let second = b.worker.submit(undo(&["community:b"]), true);
        let again = b.worker.submit(undo(&["user:a"]), true);
        b.release.send(()).unwrap();
        let (first, second, again) = (first.recv_blocking().unwrap(), second.recv_blocking().unwrap(), again.recv_blocking().unwrap());
        assert!(first.errors.is_empty() && second.errors.is_empty(), "{:?} {:?}", first.errors, second.errors);
        assert!(Arc::ptr_eq(&first, &second) && Arc::ptr_eq(&second, &again), "one undo answers every caller");
        let undos = b.undos.lock().unwrap();
        assert_eq!(undos.len(), 2);
        assert_eq!(undos[1], Some(vec!["user:a".to_owned(), "community:b".to_owned()]), "each template once");
    }

    /// More undos than callers fit: every template is still undone (the
    /// callers that don't fit hear a newer request replaced theirs).
    #[test]
    fn an_undo_takes_every_earlier_template_even_past_the_callers_it_can_hold() {
        let b = blocked();
        let first = b.worker.submit(undo(&["user:t0"]), true);
        b.started.recv().unwrap();
        let callers: Vec<_> = (1..=MAX_WAITERS + 2).map(|i| b.worker.submit(undo(&[&format!("user:t{i}")]), true)).collect();
        b.release.send(()).unwrap();
        assert!(first.recv_blocking().is_ok());
        for caller in callers {
            assert!(caller.recv_blocking().is_ok());
        }
        let undos = b.undos.lock().unwrap();
        let last = undos.last().unwrap().as_ref().unwrap();
        for i in 0..=MAX_WAITERS + 2 {
            assert!(last.contains(&format!("user:t{i}")), "t{i} undone: {last:?}");
        }
    }

    /// `theme apps disable` with App templates on rides a full export; a
    /// switch-off stopping that export still undoes the template.
    #[test]
    fn a_disable_whose_export_is_stopped_still_undoes_its_template() {
        // Running when App templates goes off.
        let b = blocked();
        let running = b.worker.submit(disable("community:bat"), true);
        b.started.recv().unwrap();
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        let report = running.recv_blocking().unwrap();
        assert!(report.errors.is_empty(), "the undo answers: {:?}", report.errors);
        assert_eq!(b.undos.lock().unwrap().last(), Some(&Some(vec!["community:bat".to_owned()])));
        // Waiting behind another export when App templates goes off.
        let b = blocked();
        let export = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let waiting = b.worker.submit(disable("user:own"), true);
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        assert!(stopped_report(&export.recv_blocking().unwrap()));
        assert!(waiting.recv_blocking().unwrap().errors.is_empty());
        assert_eq!(*b.undos.lock().unwrap(), vec![None, Some(vec!["user:own".to_owned()])]);
    }

    fn disable(template: &str) -> Inputs {
        Inputs { retire: vec![template.to_owned()], ..inputs() }
    }

    /// The automatic export `theme apps disable` sets off joins the
    /// disable's own export, queued or running: nobody hears it was
    /// replaced, and a switch-off still undoes the template.
    #[test]
    fn the_export_a_disable_sets_off_joins_it() {
        let b = blocked();
        let running = b.worker.submit(disable("community:bat"), true);
        b.started.recv().unwrap();
        let automatic = b.worker.submit(inputs(), false);
        b.release.send(()).unwrap();
        let (disabled, joined) = (running.recv_blocking().unwrap(), automatic.recv_blocking().unwrap());
        assert!(disabled.errors.is_empty(), "{:?}", disabled.errors);
        assert!(Arc::ptr_eq(&disabled, &joined));
        // It did all an automatic export would: reused.
        assert!(Arc::ptr_eq(&disabled, &b.worker.submit(inputs(), false).recv_blocking().unwrap()));
        assert_eq!(b.calls.load(Ordering::SeqCst), 1);
        // Queued behind another export when App templates goes off.
        let b = blocked();
        let mut other = inputs();
        other.font_family = "Other".into();
        let export = b.worker.submit(other, true);
        b.started.recv().unwrap();
        let waiting = b.worker.submit(disable("community:bat"), true);
        let automatic = b.worker.submit(inputs(), false);
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        assert!(stopped_report(&export.recv_blocking().unwrap()));
        for caller in [waiting, automatic] {
            assert!(caller.recv_blocking().unwrap().errors.is_empty());
        }
        assert_eq!(b.undos.lock().unwrap().last(), Some(&Some(vec!["community:bat".to_owned()])));
    }

    /// A newer export replacing a disable's export, waiting or running,
    /// retires its template in its place.
    #[test]
    fn a_newer_export_retires_what_the_one_it_replaces_was_to() {
        let mut newer = inputs();
        newer.font_family = "Newer".into();
        // Waiting.
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let replaced = b.worker.submit(disable("community:bat"), true);
        let last = b.worker.submit(newer.clone(), true);
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        // Its callers hear how the export that retired it went.
        let (replaced, last) = (replaced.recv_blocking().unwrap(), last.recv_blocking().unwrap());
        assert!(last.errors.is_empty());
        assert!(Arc::ptr_eq(&replaced, &last));
        assert_eq!(b.retires.lock().unwrap().last(), Some(&vec!["community:bat".to_owned()]));
        // Running.
        let b = blocked();
        let running = b.worker.submit(disable("user:own"), true);
        b.started.recv().unwrap();
        let last = b.worker.submit(newer, true);
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        assert!(last.recv_blocking().unwrap().errors.is_empty());
        assert_eq!(b.retires.lock().unwrap().last(), Some(&vec!["user:own".to_owned()]));
    }

    #[test]
    fn an_export_stopped_after_its_built_in_apps_keeps_their_ownership_record() {
        use mandara_theme::templates::custom::{Paths, Template};
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let own = locations.home.join("own.css");
        let mut job = inputs();
        job.integrations.ghostty = true;
        job.integrations.app_themes.user.insert("own".into(), Template { enabled: true, content: Some("themed".into()), output_path: Paths::One(own.clone()), ..Default::default() });
        // Switched off while Ghostty, the one built-in app, is written.
        let ghostty = locations.config.join("ghostty/themes/mandara");
        let stopped = || ghostty.exists();
        let report = export_at(&job, &locations, &AtomicBool::new(false), &stopped).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(locations.config.join("ghostty/themes/mandara").exists());
        assert_eq!(Ledger::read(&locations.ledger()).unwrap().files.len(), 1, "what was written stays owned, so it can be undone");
        assert!(!own.exists(), "no template is applied after the switch-off");
        assert!(!locations.applied().exists());
    }

    /// At a switch-off the undo is built from the integrations as they are
    /// then, never a queued or running export's snapshot: what is switched
    /// off now and whether setup commands may run. The newest request is
    /// the rest of its base; the older adds only its templates and callers.
    #[test]
    fn a_switch_off_undoes_by_the_newest_configuration() {
        let b = blocked();
        let mut older = disable("community:a");
        older.integrations.app_themes.run_hooks = true;
        let running = b.worker.submit(older, true);
        b.started.recv().unwrap();
        let mut newer = disable("community:b");
        newer.font_family = "Newer".into();
        newer.integrations.app_themes.run_hooks = true;
        let waiting = b.worker.submit(newer, true);
        let mut now = inputs().integrations;
        now.app_themes.run_hooks = false;
        b.worker.stop_exports(&now);
        b.release.send(()).unwrap();
        for caller in [running, waiting] {
            assert!(caller.recv_blocking().unwrap().errors.is_empty());
        }
        let seen = b.seen.lock().unwrap();
        let undo = seen.last().unwrap();
        let mut templates = undo.undo_only.clone().unwrap();
        templates.sort();
        assert_eq!(templates, ["community:a", "community:b"], "both disables are undone");
        assert!(!undo.integrations.app_themes.run_hooks, "the permission at the switch-off holds");
        assert_eq!(undo.font_family, "Newer");
        assert_eq!(seen.len(), 2, "one undo for both");
    }

    /// With only the running export to stop (nothing newer queued), the
    /// undo still takes the setup-command permission as it is at the
    /// switch-off, not the export's own snapshot.
    /// An undo waiting when App templates comes back on is replaced by the
    /// export, which retires its templates: its callers hear the export's
    /// outcome, not that it was replaced. A plain export an undo replaces
    /// still hears so.
    #[test]
    fn a_replaced_undo_answers_with_the_export_that_took_its_templates() {
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let waiting = b.worker.submit(undo(&["user:own"]), true);
        let mut newer = inputs();
        newer.font_family = "Newer".into();
        let export = b.worker.submit(newer, false);
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        let (undone, exported) = (waiting.recv_blocking().unwrap(), export.recv_blocking().unwrap());
        assert!(exported.errors.is_empty(), "{:?}", exported.errors);
        assert!(Arc::ptr_eq(&undone, &exported));
        assert_eq!(b.retires.lock().unwrap().last(), Some(&vec!["user:own".to_owned()]));
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let mut plain = inputs();
        plain.font_family = "Plain".into();
        let plain = b.worker.submit(plain, true);
        let undo = b.worker.submit(undo(&["user:own"]), true);
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        let replaced = plain.recv_blocking().unwrap();
        assert!(replaced.errors.values().any(|e| e == REPLACED) && dropped(&replaced));
        assert!(dropped(&failed(BUSY)) && dropped(&failed(STOPPED)) && !dropped(&failed("disk full")) && !dropped(&Report::default()));
        assert!(undo.recv_blocking().unwrap().errors.is_empty());
    }

    /// While the requests waiting and under way already carry
    /// [`MAX_TEMPLATES`] templates, another one hears the worker is busy at
    /// once instead of being merged; repeating one already carried costs
    /// nothing and is still taken.
    #[test]
    fn templates_past_the_cap_hear_busy_and_none_is_dropped_quietly() {
        let b = blocked();
        let running = b.worker.submit(inputs(), true);
        b.started.recv().unwrap();
        let names: Vec<String> = (0..MAX_TEMPLATES).map(|n| format!("user:t{n}")).collect();
        let first = b.worker.submit(Inputs { undo_only: Some(names.clone()), ..inputs() }, true);
        let over = b.worker.submit(undo(&["user:more"]), true);
        assert_eq!(over.try_recv().expect("answered at once").errors.get("export").map(String::as_str), Some(BUSY));
        assert!(!b.worker.full(&inputs()), "an export carrying no template is never refused");
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        assert!(first.recv_blocking().unwrap().errors.is_empty());
        assert_eq!(b.undos.lock().unwrap().last(), Some(&Some(names)));
        // Room again once they ran.
        assert!(b.worker.submit(undo(&["user:more"]), true).recv_blocking().unwrap().errors.is_empty());
    }

    /// A finished undo isn't kept for reuse, and leaves the worker idle
    /// (the shell may then let it go).
    #[test]
    fn a_finished_undo_is_not_kept() {
        let b = blocked();
        let first = b.worker.submit(undo(&["user:a"]), true);
        b.started.recv().unwrap();
        assert!(!b.worker.idle(), "under way");
        b.release.send(()).unwrap();
        assert!(first.recv_blocking().unwrap().errors.is_empty());
        assert!(b.worker.idle());
        assert!(b.worker.requests.lock().completed.is_none());
        assert!(b.worker.submit(inputs(), true).recv_blocking().unwrap().errors.is_empty());
        assert!(b.worker.requests.lock().completed.is_some(), "an export is kept");
    }

    /// The cap counts each template once: those the waiting undo took over
    /// from the one under way, and one asked again, add nothing.
    #[test]
    fn a_template_already_carried_is_accepted_at_the_cap() {
        let b = blocked();
        let names: Vec<String> = (0..MAX_TEMPLATES).map(|n| format!("user:t{n}")).collect();
        let running = b.worker.submit(Inputs { undo_only: Some(names.clone()), ..inputs() }, true);
        b.started.recv().unwrap();
        // Takes over the running undo's templates: still 128, not 130.
        let again = b.worker.submit(undo(&["user:t0", "user:t1"]), true);
        assert!(again.try_recv().is_err(), "accepted: waits for its undo");
        let repeat = b.worker.submit(undo(&["user:t5"]), true);
        assert!(repeat.try_recv().is_err(), "asked again at the cap, accepted");
        assert!(b.worker.full(&undo(&["user:t5", "user:more"])), "a new one is past it");
        b.release.send(()).unwrap();
        let _ = running.recv_blocking();
        assert!(repeat.recv_blocking().unwrap().errors.is_empty());
        let mut undone = b.undos.lock().unwrap().last().cloned().flatten().unwrap();
        undone.sort();
        let mut all = names;
        all.sort();
        assert_eq!(undone, all, "every template undone once");
    }

    /// An undo goes by the settings as they are when it starts, read again
    /// once the lock is its own: a template switched back on meanwhile
    /// stays, and its caller hears so. The settings are copied only when
    /// they change.
    #[test]
    fn an_undo_goes_by_the_settings_when_it_starts() {
        use mandara_theme::templates::custom::{Paths, Template};
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let own = Template { enabled: true, content: Some("themed".into()), output_path: Paths::One(locations.home.join("own.css")), ..Default::default() };
        let mut on = AppThemesConfig::default();
        on.user.insert("own".into(), own.clone());
        let cancel = AtomicBool::new(false);
        assert!(apply::sync(&on, &apply::tests::theme(), &locations, &cancel, &|| false).unwrap().errors.is_empty());
        let mut off = on.clone();
        off.user.get_mut("own").unwrap().enabled = false;
        let mut asked = undo(&["user:own"]);
        asked.integrations.app_themes = off.clone();
        // Switched back on before it started, where nothing was ever applied.
        let bare = tempfile::tempdir().unwrap();
        let report = export_with(&asked, &super::tests::locations(bare.path()), &cancel, &|| false, &|| Some(Arc::new(on.clone()))).unwrap();
        assert_eq!(report.errors.get("user:own").map(String::as_str), Some(apply::STILL_ON));
        // Switched back on while it waited for the lock.
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let fresh = Arc::new(on.clone());
        let latest = || (reads.fetch_add(1, Ordering::SeqCst) > 0).then(|| fresh.clone());
        let report = export_with(&asked, &locations, &cancel, &|| false, &latest).unwrap();
        assert_eq!(report.errors.get("user:own").map(String::as_str), Some(apply::STILL_ON));
        assert_eq!(std::fs::read_to_string(locations.home.join("own.css")).unwrap(), "themed", "left applied");
        // Still off: undone.
        let report = export_with(&asked, &locations, &cancel, &|| false, &|| Some(Arc::new(off.clone()))).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(!locations.home.join("own.css").exists());
        let worker = Worker::default();
        worker.settings(&on);
        let first = worker.live.lock().clone().unwrap();
        worker.settings(&on);
        assert!(Arc::ptr_eq(&first, &worker.live.lock().clone().unwrap()), "unchanged: not copied");
        worker.settings(&off);
        assert_eq!(worker.live.lock().as_deref(), Some(&off));
    }

    #[test]
    fn a_switch_off_undo_never_runs_setup_commands_turned_off_since() {
        let b = blocked();
        let mut running = disable("community:bat");
        running.integrations.app_themes.run_hooks = true;
        let caller = b.worker.submit(running, true);
        b.started.recv().unwrap();
        let mut now = inputs().integrations;
        now.app_themes.run_hooks = false;
        b.worker.stop_exports(&now);
        b.release.send(()).unwrap();
        assert!(caller.recv_blocking().unwrap().errors.is_empty());
        let seen = b.seen.lock().unwrap();
        let undo = seen.last().unwrap();
        assert_eq!(undo.undo_only.as_deref(), Some(&["community:bat".to_owned()][..]));
        assert!(!undo.integrations.app_themes.run_hooks);
    }

    /// A second switch-off (off, on and off again while an export is still
    /// stuck) adds nothing from that export: the first switch-off's undo
    /// already took its templates, and its old snapshot never replaces the
    /// newer undo waiting.
    #[test]
    fn a_second_switch_off_leaves_the_newer_undo_alone() {
        let b = blocked();
        let mut stuck = disable("community:a");
        stuck.font_family = "Stale".into();
        let first = b.worker.submit(stuck, true);
        b.started.recv().unwrap();
        b.worker.stop_exports(&inputs().integrations);
        // Off: the next disable is an undo, and takes the first undo along.
        let mut later = undo(&["community:b"]);
        later.font_family = "Fresh".into();
        let second = b.worker.submit(later, true);
        b.worker.stop_exports(&inputs().integrations);
        b.release.send(()).unwrap();
        for caller in [first, second] {
            assert!(caller.recv_blocking().unwrap().errors.is_empty());
        }
        let seen = b.seen.lock().unwrap();
        let undo = seen.last().unwrap();
        let mut templates = undo.undo_only.clone().unwrap();
        templates.sort();
        assert_eq!(templates, ["community:a", "community:b"]);
        assert_eq!(undo.font_family, "Fresh", "the newer undo stands");
        assert_eq!(seen.len(), 2, "the stuck export, then one undo");
    }

    /// A template named for undoing but switched back on since is left
    /// applied, and its caller hears it wasn't undone.
    #[test]
    fn an_undo_reports_a_template_switched_back_on() {
        use mandara_theme::templates::custom::{Paths, Template};
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let mut config = mandara_config::app_themes::AppThemesConfig::default();
        let own = Template { enabled: true, content: Some("themed".into()), output_path: Paths::One(locations.home.join("own.css")), ..Default::default() };
        config.user.insert("on".into(), own.clone());
        config.user.insert("off".into(), Template { enabled: false, ..own });
        let report = apply::retire_disabled(&config, &["user:on".into(), "user:off".into()], &locations, &AtomicBool::new(false), &|| false).unwrap();
        assert_eq!(report.errors.get("user:on").map(String::as_str), Some(apply::STILL_ON));
        assert!(!report.errors.contains_key("user:off"), "a template switched off is no error");
        // Through the undo itself, before any apply made its folder or
        // record: the caller still hears it.
        let mut asked = undo(&["user:on", "user:off"]);
        asked.integrations.app_themes = config;
        let cancel = AtomicBool::new(false);
        let report = export_at(&asked, &locations, &cancel, &|| false).unwrap();
        assert_eq!(report.errors.get("user:on").map(String::as_str), Some(apply::STILL_ON), "no folder yet");
        std::fs::create_dir_all(locations.config.join("mandara/generated")).unwrap();
        let report = export_at(&asked, &locations, &cancel, &|| false).unwrap();
        assert_eq!(report.errors.get("user:on").map(String::as_str), Some(apply::STILL_ON), "no record yet");
        assert_eq!(report.errors.len(), 1);
    }

    /// Work a command deferred is gated as it is submitted: with App
    /// templates off, an export never runs, a disable's export becomes an
    /// undo of its template alone, and an undo runs as it is.
    #[test]
    fn a_submission_with_app_templates_off_exports_nothing() {
        assert_eq!(inputs().admitted(true), Some(inputs()));
        assert_eq!(inputs().admitted(false), None);
        let undone = disable("community:bat").admitted(false).unwrap();
        assert_eq!(undone.undo_only.as_deref(), Some(&["community:bat".to_owned()][..]));
        assert!(undone.retire.is_empty());
        assert_eq!(disable("community:bat").admitted(true), Some(disable("community:bat")));
        assert_eq!(undo(&["user:a"]).admitted(false), Some(undo(&["user:a"])));
    }

    /// An undo waits for an apply holding the lock (Studio's first one
    /// included) before it reads the record, so it never answers before
    /// that apply's record exists.
    #[test]
    fn an_undo_waits_for_an_apply_under_way() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        std::fs::create_dir_all(locations.config.join("mandara/generated")).unwrap();
        let apply = locations.lock().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let report = export_at(&undo(&["user:gone"]), &locations, &AtomicBool::new(false), &|| false);
                done.send(report.is_ok()).unwrap();
            });
            assert!(finished.recv_timeout(std::time::Duration::from_millis(200)).is_err(), "it waited for the apply");
            drop(apply);
            assert_eq!(finished.recv_timeout(std::time::Duration::from_secs(10)), Ok(true));
        });
    }

    #[test]
    fn a_refresh_does_the_work_of_a_plain_export_and_not_the_other_way_round() {
        let refresh = Inputs { refresh: true, ..inputs() };
        assert!(refresh.covers(&inputs()) && refresh.covers(&refresh) && inputs().covers(&inputs()));
        assert!(!inputs().covers(&refresh));
    }

    #[test]
    fn every_palette_role_and_template_context_participates_in_invalidation() {
        let original = Inputs {
            palette: mandara_theme::engine::default_palette(true),
            source: ThemeSource::default(),
            adjustments: Default::default(),
            integrations: Default::default(),
            font_family: "Inter".into(),
            image: "wallpaper.webp".into(),
            refresh: false,
            undo_only: None,
            retire: Vec::new(),
        };
        let mut changed = original.clone();
        changed.palette.on_surface = mandara_theme::Color::hex("#ffcc00");
        assert_ne!(original, changed);
        changed = original.clone();
        changed.font_family.push_str(" New");
        assert_ne!(original, changed);
        changed = original.clone();
        changed.image = "another.webp".into();
        assert_ne!(original, changed);
        changed = original.clone();
        changed.integrations.app_themes.run_hooks = false;
        assert_ne!(original, changed);
    }
}
