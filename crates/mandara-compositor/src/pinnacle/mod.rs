//! Pinnacle (<https://github.com/pinnacle-comp/pinnacle>): per-output tags
//! over its gRPC socket, `$PINNACLE_GRPC_SOCKET`.
//!
//! * One owned thread (`pinnacle-tags`) holds one connection with a
//!   single-threaded runtime of its own. Thirteen signal streams tell it what
//!   changed; the bar only hears of real differences.
//! * A signal that carries the new value (a tag switched, a title, the
//!   focus) is applied as it is. The rest is asked for once things settle,
//!   so a burst costs one round of small requests.
//! * Pinnacle sends no signal when a window moves to another tag or is
//!   dragged, nor when a tag moves to another output. All of these are read
//!   again after every signal and every action of Mandara's, and whenever
//!   the window list is asked for.
//! * Clicks never wait: they go through a bounded queue and are resolved
//!   against the current state (a tag's number is its place on its output).
//!
//! Pinnacle's config is the person's own Rust or Lua program: Mandara
//! writes nothing there
//! ([`mandara_config::compositor::Target::self_configured`]). Reloading it
//! ends every signal stream and numbers the tags anew, so the driver simply
//! connects again.

mod grpc;
mod messages;
pub mod state;

use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use prost::Message;
use tokio::sync::mpsc::{Receiver, Sender, error::TrySendError};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::backend::CompositorBackend;
use crate::ext_workspace::state::Diff;
use crate::model::{ClientInfo, CompositorEvent, CompositorKind, LiveBind, MonitorInfo, NavigationModel};
use grpc::Client;
use messages::*;
use state::{Output, State, Tag, Window};

/// Clicks queued for the thread before new ones are refused as busy.
const COMMAND_QUEUE: usize = 32;
/// Signals waiting for the thread; each stream then waits its turn.
const SIGNAL_QUEUE: usize = 64;
/// Requests on their way at once: far below HTTP/2's usual 100 streams.
const IN_FLIGHT: usize = 48;
/// A burst of signals (a tag switch raises one per tag and window) is
/// followed by one refresh.
const SETTLE: Duration = Duration::from_millis(40);
/// The first pause before connecting again: a config reload ends the
/// streams and is over in a moment.
const FIRST_DELAY: Duration = Duration::from_millis(250);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
/// What a query waits for a first state that is already on its way: a local
/// answer takes a few milliseconds.
const FIRST_STATE: Duration = Duration::from_millis(500);

enum Job {
    /// Show only tag `number` of `monitor` (the focused one when empty).
    Switch { monitor: String, number: u32 },
    /// Add it to, or take it from, what `monitor` shows.
    Toggle { monitor: String, number: u32 },
    Move { client: Option<u64>, number: u32 },
    ToggleWindow { client: Option<u64>, number: u32 },
    NextLayout,
    ReloadConfig,
    /// A new subscriber: send it everything once.
    Resend,
    /// Read everything again, then answer.
    Refresh(SyncSender<Result<()>>),
    Binds(SyncSender<Result<Vec<LiveBind>>>),
}

#[derive(Debug, PartialEq)]
enum Signal {
    TagActive(u32, bool),
    Focused(u32),
    Title(u32, String),
    Mode(u32, i32),
    Closed(u32),
    /// Outputs, tags or windows came, went or moved: read them again.
    Changed,
    /// A stream ended: Pinnacle reloads its config or is gone.
    Lost,
}

#[derive(Default)]
struct Live {
    state: State,
    ready: bool,
    /// The thread's first connection is being made and its state read. Not
    /// set again when it connects anew: nobody waits for a lost Pinnacle.
    connecting: bool,
    failures: u32,
}

struct Shared {
    socket: PathBuf,
    live: Mutex<Live>,
    changed: Condvar,
    events: Mutex<Option<async_channel::Sender<CompositorEvent>>>,
}

impl Shared {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn events(&self) -> MutexGuard<'_, Option<async_channel::Sender<CompositorEvent>>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct PinnacleDriver {
    shared: Arc<Shared>,
    /// The running thread's queue; dropping it stops the thread.
    jobs: Mutex<Option<Sender<Job>>>,
}

impl PinnacleDriver {
    /// Construction runs on the UI thread and never connects: the thread
    /// starts on first use.
    pub fn from_env() -> Option<Self> {
        std::env::var_os("PINNACLE_GRPC_SOCKET").filter(|s| !s.is_empty()).map(|socket| Self::new(PathBuf::from(socket)))
    }

    pub fn new(socket: PathBuf) -> Self {
        let shared = Arc::new(Shared { socket, live: Mutex::default(), changed: Condvar::new(), events: Mutex::new(None) });
        Self { shared, jobs: Mutex::new(None) }
    }

    /// Queues `job`, starting the thread when it isn't running. `true` when
    /// this call started it.
    fn submit(&self, job: Job) -> Result<bool> {
        let mut slot = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let job = match slot.as_ref() {
            None => job,
            Some(jobs) => match jobs.try_send(job) {
                Ok(()) => return Ok(false),
                Err(TrySendError::Full(_)) => bail!("pinnacle: {COMMAND_QUEUE} requests are already waiting"),
                // The thread is gone: start another.
                Err(TrySendError::Closed(job)) => job,
            },
        };
        let (jobs, queue) = tokio::sync::mpsc::channel(COMMAND_QUEUE);
        self.shared.live().connecting = true;
        jobs.try_send(job).map_err(|_| anyhow!("pinnacle: the thread stopped"))?;
        let shared = self.shared.clone();
        std::thread::Builder::new().name("pinnacle-tags".into()).spawn(move || run(&shared, queue)).context("pinnacle: starting its thread")?;
        *slot = Some(jobs);
        Ok(true)
    }

    /// `f` over the published state. The call that starts the thread waits
    /// for the first state, and any other only shortly while one is on its
    /// way; once Pinnacle is lost a query fails at once.
    fn query<T>(&self, f: impl FnOnce(&State) -> T) -> Result<T> {
        let idle = self.jobs.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_none_or(Sender::is_closed);
        let started = idle && self.submit(Job::Resend)?;
        let live = self.shared.live();
        let wait = if started { crate::REQUEST_TIMEOUT * 2 } else { FIRST_STATE };
        let (live, _) = self.shared.changed.wait_timeout_while(live, wait, |l| !l.ready && l.connecting).unwrap_or_else(PoisonError::into_inner);
        if !live.ready {
            bail!("{}", mandara_i18n::t("The compositor did not respond in time"));
        }
        Ok(f(&live.state))
    }

    /// Asks the thread and waits for its answer.
    fn ask<T>(&self, job: impl FnOnce(SyncSender<Result<T>>) -> Job) -> Result<T> {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        self.submit(job(reply))?;
        // The sender is dropped with the job when the connection is gone.
        answer.recv_timeout(crate::REQUEST_TIMEOUT * 2).map_err(|_| anyhow!("{}", mandara_i18n::t("The compositor did not respond in time")))?
    }
}

/// The thread: one connection at a time, connecting again with bounded
/// pauses until the driver is dropped (its queue closes).
fn run(shared: &Shared, mut jobs: Receiver<Job>) {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build() {
        Ok(runtime) => runtime,
        Err(err) => {
            tracing::warn!("pinnacle: {err}");
            let mut live = shared.live();
            live.failures += 1;
            live.connecting = false;
            drop(live);
            shared.changed.notify_all();
            return;
        }
    };
    runtime.block_on(async {
        let mut delay = FIRST_DELAY;
        loop {
            match serve(shared, &mut jobs).await {
                Ok(()) => return,
                Err(err) => tracing::debug!("pinnacle: {err:#}"),
            }
            let published = {
                let mut live = shared.live();
                live.failures = live.failures.wrapping_add(1);
                live.connecting = false;
                std::mem::take(&mut live.ready)
            };
            shared.changed.notify_all();
            let pause;
            (pause, delay) = pauses(delay, published);
            let until = Instant::now() + pause;
            // Clicks meant for the lost state are dropped, not replayed.
            while let Ok(job) = tokio::time::timeout_at(until, jobs.recv()).await {
                if job.is_none() {
                    return;
                }
            }
        }
    });
}

/// The pause after a connection, and the one after that. A connection that
/// `published` a state worked, however short it was: the config reload that
/// ended it is over in a moment. Only attempts that never got that far wait
/// longer and longer.
fn pauses(delay: Duration, published: bool) -> (Duration, Duration) {
    let pause = if published { FIRST_DELAY } else { delay };
    (pause, (pause * 2).min(MAX_RECONNECT_DELAY))
}

/// One connection, until it ends (`Err`) or the driver is gone (`Ok`).
async fn serve(shared: &Shared, jobs: &mut Receiver<Job>) -> Result<()> {
    // Every task of the connection ends with this set.
    let mut tasks = JoinSet::new();
    let client = Client::connect(&shared.socket, &mut tasks).await?;
    let mut signals = listen(&client, &mut tasks);
    let mut state = read_all(&client).await?;
    let mut diff = Diff::default();
    let mut out = Vec::new();
    // Once more after the streams are surely open.
    let mut refresh = Some((Instant::now() + SETTLE, true));
    let mut publish = true;
    loop {
        if std::mem::take(&mut publish) {
            {
                let mut live = shared.live();
                live.state.clone_from(&state);
                live.ready = true;
                live.connecting = false;
            }
            shared.changed.notify_all();
            let sender = shared.events().clone();
            if let Some(tx) = sender {
                diff.push(state.navigation(), state.clients(), state.focused(), state.monitors(), &mut out);
                for event in out.drain(..) {
                    if tx.send(event).await.is_err() {
                        // Nobody listens any more.
                        *shared.events() = None;
                        break;
                    }
                }
            }
        }
        let due = async {
            match refresh {
                Some((at, _)) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            job = jobs.recv() => {
                let Some(job) = job else { return Ok(()) };
                match job {
                    Job::Resend => {
                        diff = Diff::default();
                        publish = true;
                    }
                    Job::Refresh(reply) => {
                        state = read_all(&client).await?;
                        let mut live = shared.live();
                        live.state.clone_from(&state);
                        drop(live);
                        let _ = reply.send(Ok(()));
                        publish = true;
                        refresh = None;
                    }
                    Job::Binds(reply) => {
                        let binds = client.call::<BindInfos>(&path(INPUT, "GetBindInfos"), &Empty {}).await.map(live_binds);
                        let _ = reply.send(binds);
                    }
                    job => {
                        if let Err(err) = act(&client, &state, job).await {
                            tracing::warn!("pinnacle: {err:#}");
                        }
                        settle(&mut refresh, false);
                    }
                }
            }
            signal = signals.recv() => {
                let signal = signal.unwrap_or(Signal::Lost);
                if signal == Signal::Lost {
                    bail!("a signal stream ended");
                }
                let title = matches!(signal, Signal::Title(..));
                let known = apply(&mut state, signal);
                publish = known;
                if !title || !known {
                    settle(&mut refresh, !known);
                }
            }
            () = due => {
                let all = refresh.take().is_some_and(|(_, all)| all);
                if all {
                    state = read_all(&client).await?;
                } else {
                    read_places(&client, &mut state).await?;
                }
                publish = true;
            }
        }
    }
}

/// Plans a refresh, unless one is on its way; `all` when more than the
/// windows' places may have changed.
fn settle(refresh: &mut Option<(Instant, bool)>, all: bool) {
    let (_, whole) = refresh.get_or_insert((Instant::now() + SETTLE, false));
    *whole |= all;
}

/// Applies a signal that says everything itself; `false` when the state has
/// to be read again.
fn apply(state: &mut State, signal: Signal) -> bool {
    match signal {
        Signal::TagActive(id, active) => state.tags.get_mut(&id).map(|tag| tag.active = active).is_some(),
        Signal::Focused(id) => {
            for (key, window) in &mut state.windows {
                window.focused = *key == id;
            }
            state.windows.contains_key(&id)
        }
        Signal::Title(id, title) => state.windows.get_mut(&id).map(|window| window.title = title).is_some(),
        Signal::Mode(id, mode) => state.windows.get_mut(&id).map(|window| window.mode = mode).is_some(),
        Signal::Closed(id) => {
            state.windows.remove(&id);
            true
        }
        Signal::Changed | Signal::Lost => false,
    }
}

fn path(service: &str, method: &str) -> String {
    format!("{service}{method}")
}

/// Opens a stream for every signal the bar depends on.
fn listen(client: &Client, tasks: &mut JoinSet<()>) -> Receiver<Signal> {
    let (tx, rx) = tokio::sync::mpsc::channel(SIGNAL_QUEUE);
    tasks.spawn(follow(client.clone(), "TagActive", tx.clone(), |s: IdSignal| Signal::TagActive(s.id, s.value != 0)));
    tasks.spawn(follow(client.clone(), "WindowLayoutModeChanged", tx.clone(), |s: IdSignal| Signal::Mode(s.id, s.value)));
    tasks.spawn(follow(client.clone(), "WindowFocused", tx.clone(), |s: Id| Signal::Focused(s.id)));
    tasks.spawn(follow(client.clone(), "WindowDestroyed", tx.clone(), |s: Id| Signal::Closed(s.id)));
    tasks.spawn(follow(client.clone(), "WindowTitleChanged", tx.clone(), |s: TitleSignal| Signal::Title(s.id, s.title)));
    for name in ["TagCreated", "TagRemoved", "WindowCreated", "OutputConnect", "OutputDisconnect", "OutputResize", "OutputMove", "OutputFocused"] {
        tasks.spawn(follow(client.clone(), name, tx.clone(), |_: Empty| Signal::Changed));
    }
    rx
}

async fn follow<M: Message + Default>(client: Client, name: &'static str, tx: Sender<Signal>, signal: impl Fn(M) -> Signal) {
    let follow = async {
        let mut stream = client.stream(&path(SIGNALS, name)).await?;
        // Each request asks for one signal, so a busy thread holds Pinnacle
        // to its own bounded pace.
        while let Some(message) = stream.next(&Number { value: READY }).await? {
            if tx.send(signal(message)).await.is_err() {
                break;
            }
        }
        anyhow::Ok(())
    };
    if let Err(err) = follow.await {
        tracing::debug!("pinnacle: {name}: {err:#}");
    }
    let _ = tx.send(Signal::Lost).await;
}

/// One answer per request, in order, a bounded number on their way.
async fn each<A: Message + Default>(client: &Client, path: &str, requests: &[impl Message]) -> Result<Vec<A>> {
    let mut answers = Vec::with_capacity(requests.len());
    for chunk in requests.chunks(IN_FLIGHT) {
        let mut asked = Vec::with_capacity(chunk.len());
        for request in chunk {
            asked.push(client.ask::<A>(path, request).await?);
        }
        for answer in asked {
            answers.push(answer.get().await.with_context(|| format!("pinnacle: {path}"))?);
        }
    }
    Ok(answers)
}

async fn read_all(client: &Client) -> Result<State> {
    let mut state = State { outputs: read_outputs(client).await?, ..State::default() };
    let tags: Vec<Id> = state.outputs.iter().flat_map(|o| o.tags.iter().map(|id| Id { id: *id })).collect();
    let names: Vec<Text> = each(client, &path(TAGS, "GetName"), &tags).await?;
    let active: Vec<Flag> = each(client, &path(TAGS, "GetActive"), &tags).await?;
    state.tags = tags.iter().zip(names).zip(active).map(|((tag, name), active)| (tag.id, Tag { name: name.text, active: active.on })).collect();
    let windows = client.call::<Ids>(&path(WINDOWS, "Get"), &Empty {}).await?.ids;
    let windows: Vec<Id> = windows.into_iter().map(|id| Id { id }).collect();
    let titles: Vec<Text> = each(client, &path(WINDOWS, "GetTitle"), &windows).await?;
    let apps: Vec<Text> = each(client, &path(WINDOWS, "GetAppId"), &windows).await?;
    let modes: Vec<Number> = each(client, &path(WINDOWS, "GetLayoutMode"), &windows).await?;
    state.windows = windows
        .iter()
        .zip(titles)
        .zip(apps)
        .zip(modes)
        .map(|(((window, title), app), mode)| (window.id, Window { title: title.text, app_id: app.text, mode: mode.value, ..Window::default() }))
        .collect();
    read_places(client, &mut state).await?;
    Ok(state)
}

async fn read_outputs(client: &Client) -> Result<Vec<Output>> {
    let names: Vec<Text> = client.call::<Texts>(&path(OUTPUTS, "Get"), &Empty {}).await?.texts.into_iter().map(|text| Text { text }).collect();
    let enabled: Vec<Flag> = each(client, &path(OUTPUTS, "GetEnabled"), &names).await?;
    let mut names: Vec<Text> = names.into_iter().zip(enabled).filter(|(_, enabled)| enabled.on).map(|(name, _)| name).collect();
    names.sort_by(|a, b| a.text.cmp(&b.text));
    let places: Vec<MaybePoint> = each(client, &path(OUTPUTS, "GetLoc"), &names).await?;
    let sizes: Vec<MaybeSize> = each(client, &path(OUTPUTS, "GetLogicalSize"), &names).await?;
    let scales: Vec<Scale> = each(client, &path(OUTPUTS, "GetScale"), &names).await?;
    let focused: Vec<Flag> = each(client, &path(OUTPUTS, "GetFocused"), &names).await?;
    let tags: Vec<Ids> = each(client, &path(OUTPUTS, "GetTagIds"), &names).await?;
    Ok(names
        .into_iter()
        .zip(places)
        .zip(sizes)
        .zip(scales)
        .zip(focused)
        .zip(tags)
        .map(|(((((name, place), size), scale), focused), tags)| {
            let place = place.point.unwrap_or_default();
            let (width, height) = extent(size);
            Output { name: name.text, x: place.x, y: place.y, width, height, scale: scale.scale, focused: focused.on, tags: tags.ids }
        })
        .collect())
}

fn extent(size: MaybeSize) -> (i32, i32) {
    let size = size.size.unwrap_or_default();
    (i32::try_from(size.width).unwrap_or(0), i32::try_from(size.height).unwrap_or(0))
}

/// What changes without a signal: which output has which tags, every
/// window's tags and the focus, and where the windows on screen are.
async fn read_places(client: &Client, state: &mut State) -> Result<()> {
    let outputs: Vec<Text> = state.outputs.iter().map(|output| Text { text: output.name.clone() }).collect();
    let tags: Vec<Ids> = each(client, &path(OUTPUTS, "GetTagIds"), &outputs).await?;
    for (output, tags) in state.outputs.iter_mut().zip(tags) {
        // A tag that isn't known yet comes with its own signal, which reads
        // everything.
        output.tags = tags.ids.into_iter().filter(|id| state.tags.contains_key(id)).collect();
    }
    let windows: Vec<Id> = state.windows.keys().map(|id| Id { id: *id }).collect();
    let tags: Vec<Ids> = each(client, &path(WINDOWS, "GetTagIds"), &windows).await?;
    let focused: Vec<Flag> = each(client, &path(WINDOWS, "GetFocused"), &windows).await?;
    for ((window, tags), focused) in state.windows.values_mut().zip(tags).zip(focused) {
        (window.tags, window.focused) = (tags.ids, focused.on);
    }
    let shown: Vec<Id> = windows.into_iter().filter(|id| state.visible(&state.windows[&id.id])).collect();
    let places: Vec<MaybePoint> = each(client, &path(WINDOWS, "GetLoc"), &shown).await?;
    let sizes: Vec<MaybeSize> = each(client, &path(WINDOWS, "GetSize"), &shown).await?;
    for ((id, place), size) in shown.iter().zip(places).zip(sizes) {
        if let Some(window) = state.windows.get_mut(&id.id) {
            let (width, height) = extent(size);
            // A window that isn't laid out yet has no size.
            window.rect = place.point.filter(|_| width > 0 && height > 0).map(|at| (at.x, at.y, width, height));
        }
    }
    Ok(())
}

async fn act(client: &Client, state: &State, job: Job) -> Result<()> {
    match job {
        Job::Switch { monitor, number } => client.call::<Empty>(&path(TAGS, "SwitchTo"), &Id { id: state.tag(&monitor, number)? }).await?,
        Job::Toggle { monitor, number } => client.call(&path(TAGS, "SetActive"), &SetTagActive { tag: state.tag(&monitor, number)?, value: TOGGLE }).await?,
        Job::Move { client: window, number } => {
            let (window, tag) = state.window_tag(window, number)?;
            client.call(&path(WINDOWS, "MoveToTag"), &WindowTag { window, tag, value: 0 }).await?
        }
        Job::ToggleWindow { client: window, number } => {
            let (window, tag) = state.window_tag(window, number)?;
            client.call(&path(WINDOWS, "SetTag"), &WindowTag { window, tag, value: TOGGLE }).await?
        }
        Job::NextLayout => client.call(&path(INPUT, "SwitchXkbLayout"), &NextLayout { next: Some(Empty {}) }).await?,
        Job::ReloadConfig => client.call(&path(COMPOSITOR, "ReloadConfig"), &Empty {}).await?,
        Job::Resend | Job::Refresh(_) | Job::Binds(_) => Empty {},
    };
    Ok(())
}

/// The keyboard shortcuts of Pinnacle's default layer. A shortcut in a
/// named layer only works while the config has that layer on.
fn live_binds(infos: BindInfos) -> Vec<LiveBind> {
    infos
        .infos
        .into_iter()
        .filter_map(|info| info.bind)
        .filter(|bind| bind.layer.is_none())
        .filter_map(|bind| {
            let key = bind.key?.name.filter(|name| !name.is_empty())?;
            let mods = bind.mods.iter().filter_map(|m| ["shift", "ctrl", "alt", "super"].get(usize::try_from(*m).ok()?.checked_sub(1)?).copied());
            let properties = bind.properties.unwrap_or_default();
            let built_in = if properties.quit == Some(true) {
                mandara_i18n::t("Quit the compositor")
            } else if properties.reload == Some(true) {
                mandara_i18n::t("Reload the config")
            } else {
                ""
            };
            Some(LiveBind {
                chord: mandara_config::compositor::chord(mods, &key),
                description: properties.description.filter(|text| !text.is_empty()).unwrap_or_else(|| built_in.into()),
                group: properties.group.unwrap_or_default(),
            })
        })
        .collect()
}

fn unsupported<T>() -> Result<T> {
    bail!("{}", mandara_i18n::t("Not supported by this compositor"))
}

impl CompositorBackend for PinnacleDriver {
    fn kind(&self) -> CompositorKind {
        CompositorKind::Pinnacle
    }

    fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent> {
        let (tx, rx) = async_channel::bounded(crate::EVENT_QUEUE);
        *self.shared.events() = Some(tx);
        if let Err(err) = self.submit(Job::Resend) {
            tracing::warn!("pinnacle: {err:#}");
        }
        rx
    }

    fn get_navigation_state(&self) -> Result<Vec<(String, NavigationModel)>> {
        self.query(State::navigation)
    }

    fn get_active_client(&self) -> Result<Option<ClientInfo>> {
        self.ask(Job::Refresh)?;
        self.query(State::focused)
    }

    fn get_all_clients(&self) -> Result<Vec<ClientInfo>> {
        self.ask(Job::Refresh)?;
        self.query(State::clients)
    }

    fn get_monitors(&self) -> Result<Vec<MonitorInfo>> {
        self.query(State::monitors)
    }

    fn select_primary(&self, monitor: &str, id: u32) -> Result<()> {
        self.submit(Job::Switch { monitor: monitor.into(), number: id }).map(drop)
    }

    fn toggle_secondary(&self, monitor: &str, id: u32) -> Result<()> {
        self.submit(Job::Toggle { monitor: monitor.into(), number: id }).map(drop)
    }

    fn move_client_to(&self, client_id: Option<u64>, id: u32) -> Result<()> {
        self.submit(Job::Move { client: client_id, number: id }).map(drop)
    }

    fn toggle_client_tag(&self, client_id: Option<u64>, tag: u32) -> Result<()> {
        self.submit(Job::ToggleWindow { client: client_id, number: tag }).map(drop)
    }

    fn cycle_layout(&self, _monitor: &str) -> Result<()> {
        // Layouts are drawn by the person's config program, which offers no
        // request to change them.
        unsupported()
    }

    fn dispatch_raw(&self, _cmd: &str, _args: &[&str]) -> Result<()> {
        unsupported()
    }

    fn reload_config(&self) -> Result<()> {
        self.submit(Job::ReloadConfig).map(drop)
    }

    fn switch_keyboard_layout(&self) -> Result<()> {
        self.submit(Job::NextLayout).map(drop)
    }

    fn live_binds(&self) -> Result<Vec<LiveBind>> {
        self.ask(Job::Binds)
    }

    fn sync_managed_config(&self, _config: &mandara_config::compositor::CompositorConfig, _borders: Option<mandara_config::compositor::BorderColors>) -> Result<(PathBuf, mandara_config::compositor::Emitted)> {
        let note = self.kind().target().settings_elsewhere().unwrap_or("Not supported by this compositor");
        bail!("{}", mandara_i18n::t(note))
    }
}

#[cfg(test)]
mod tests;
