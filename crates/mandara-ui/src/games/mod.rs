//! The game plugins' shared parts: Sudoku, 2048, number slide, minesweeper
//! and the picture puzzle.
//!
//! Each game has one model (one game in progress, its history and its
//! records) shared by every surface that shows it: the bar's drop-down
//! panel on any display, the sidebar card and the desktop widget, so a game
//! started in the panel continues on the desktop. The model exists only
//! while its plugin is on and a view of it exists: it is read from the
//! state directory off the UI thread, saved coalesced while you play, and
//! saved and let go when its last view goes (the sidebar closed with only
//! its card showing the game), the plugin is switched off or the shell
//! restarts. `mandara msg` commands keep it for [`COMMAND_KEEP`] after
//! their last use when no view shows it.
//!
//! Resources: boards are fixed arrays of `u8` cells with bitmask notes;
//! nothing runs while nobody plays (a clock runs only while the game's
//! panel is open or a card was just played, and never on a locked screen;
//! one task per game waits for that end, none once the clock stands; tiles
//! and pieces request frames only while they move). The newer games read
//! their save only once something first shows them.

pub mod attention;
pub(crate) mod chrome;
pub mod clock;
pub mod dealt;
pub mod jigsaw;
pub mod jobs;
pub mod mines;
pub(crate) mod picker;
pub mod rng;
pub mod save_io;
pub mod sidebar_card;
pub mod slide;
pub mod sudoku;
pub mod swipe;
pub mod tiles;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Entity, Global, IntoElement, Styled as _, Subscription, Task, canvas};
use mandara_theme::{Color, MandaraPalette};

/// Fallback width of a sidebar card before its first layout (logical px).
pub const SIDEBAR_WIDTH_PX: f32 = 320.0;

/// Records the width a sidebar card was laid out at; a new width redraws
/// the window once so the board follows the sidebar's width.
pub fn measure_width(cell: Rc<Cell<f32>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let w = f32::from(bounds.size.width);
            if (cell.get() - w).abs() > 0.5 {
                cell.set(w);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Which theme colour a game leans on.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Primary,
    Secondary,
    Tertiary,
}

impl Accent {
    pub fn parse(s: &str) -> Self {
        match s {
            "secondary" => Self::Secondary,
            "tertiary" => Self::Tertiary,
            _ => Self::Primary,
        }
    }

    pub fn color(self, p: &MandaraPalette) -> Color {
        match self {
            Self::Primary => p.primary,
            Self::Secondary => p.secondary,
            Self::Tertiary => p.tertiary,
        }
    }
}

/// A model with no view is kept this long after a `mandara msg` command
/// used it, so a script's next command finds it loaded.
pub const COMMAND_KEEP: Duration = Duration::from_secs(60);

/// One game's live model and how many views show it.
pub struct Slot<T> {
    model: Option<Entity<T>>,
    /// Views (panel, sidebar card, desktop widget) holding the model.
    users: Users,
    /// Lets a command's model go once nothing used it for [`COMMAND_KEEP`].
    idle: Option<Task<()>>,
    /// What waits for the save to be read.
    waiting: Option<Waiting>,
}

/// Commands that came before the save was read, in order, and what notices
/// that it was.
struct Waiting {
    run: Vec<Box<dyn FnOnce(&mut App)>>,
    _loaded: Subscription,
}

/// Commands that wait at most. Reading a save takes milliseconds: more is a
/// key held down.
const MAX_WAITING: usize = 32;

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { model: None, users: Users::default(), idle: None, waiting: None }
    }
}

/// Counts a model's views; the last one leaving lets the model go.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Users(usize);

impl Users {
    pub fn join(&mut self) {
        self.0 += 1;
    }

    /// One view left; `true` when it was the last.
    pub fn leave(&mut self) -> bool {
        self.0 = self.0.saturating_sub(1);
        self.0 == 0
    }

    pub fn none(&self) -> bool {
        self.0 == 0
    }
}

/// The live models (`None` until something shows the game).
#[derive(Default)]
pub struct Models {
    sudoku: Slot<sudoku::model::Sudoku>,
    tiles: Slot<tiles::model::Tiles>,
    slide: Slot<slide::model::Slide>,
    mines: Slot<mines::model::Mines>,
    jigsaw: Slot<jigsaw::model::Jigsaw>,
    /// Stops the play clocks as the screen locks and lets them go on as it
    /// unlocks, while there is a model.
    locks: Option<Task<()>>,
}

impl Models {
    fn none(&self) -> bool {
        self.sudoku.model.is_none() && self.tiles.model.is_none() && self.slide.model.is_none() && self.mines.model.is_none() && self.jigsaw.model.is_none()
    }
}

impl Global for Models {}

/// The games, for the helpers below.
pub trait Game: Sized + 'static {
    fn slot(models: &mut Models) -> &mut Slot<Self>;
    fn peek(models: &Models) -> &Slot<Self>;
    fn create(cx: &mut App) -> Entity<Self>;
    /// The save was read.
    fn is_loaded(&self) -> bool;
    /// Reads the save, once.
    fn load(&mut self, cx: &mut Context<Self>);
    /// Saves and stops the clock (the model is about to go).
    fn stop(&mut self, cx: &mut Context<Self>);
}

impl Game for sudoku::model::Sudoku {
    // Without a save the first board takes a moment to work out.
    fn is_loaded(&self) -> bool { self.loaded && self.game.is_some() }
    // It starts as the model is made.
    fn load(&mut self, _: &mut Context<Self>) {}
    fn slot(models: &mut Models) -> &mut Slot<Self> { &mut models.sudoku }
    fn peek(models: &Models) -> &Slot<Self> { &models.sudoku }
    fn create(cx: &mut App) -> Entity<Self> { Self::create(cx) }
    fn stop(&mut self, cx: &mut Context<Self>) { Self::stop(self, cx) }
}

impl Game for tiles::model::Tiles {
    fn is_loaded(&self) -> bool { self.loaded }
    // It starts as the model is made.
    fn load(&mut self, _: &mut Context<Self>) {}
    fn slot(models: &mut Models) -> &mut Slot<Self> { &mut models.tiles }
    fn peek(models: &Models) -> &Slot<Self> { &models.tiles }
    fn create(cx: &mut App) -> Entity<Self> { Self::create(cx) }
    fn stop(&mut self, cx: &mut Context<Self>) { Self::stop(self, cx) }
}

/// One implementation per game: its slot, and the model's own functions.
macro_rules! game {
    ($model:ty, $slot:ident) => {
        impl Game for $model {
            fn is_loaded(&self) -> bool { self.loaded }
            fn load(&mut self, cx: &mut Context<Self>) { attention::Played::ensure_loaded(self, cx) }
            fn slot(models: &mut Models) -> &mut Slot<Self> { &mut models.$slot }
            fn peek(models: &Models) -> &Slot<Self> { &models.$slot }
            fn create(cx: &mut App) -> Entity<Self> { Self::create(cx) }
            fn stop(&mut self, cx: &mut Context<Self>) { Self::stop(self, cx) }
        }
    };
}

game!(slide::model::Slide, slide);
game!(mines::model::Mines, mines);
game!(jigsaw::model::Jigsaw, jigsaw);

/// A game's model, created on first use.
pub fn model<T: Game>(cx: &mut App) -> Entity<T> {
    if let Some(m) = cx.try_global::<Models>().and_then(|m| T::peek(m).model.clone()) {
        return m;
    }
    let m = T::create(cx);
    let models = cx.default_global::<Models>();
    T::slot(models).model = Some(m.clone());
    if models.locks.is_none() {
        let locks = crate::lock::subscribe();
        let follow = cx.spawn(async move |cx| {
            while locks.recv().await.is_ok() {
                cx.update(lock_changed);
            }
        });
        cx.global_mut::<Models>().locks = Some(follow);
    }
    m
}

/// The screen was locked or unlocked. (2048 has no clock.)
fn lock_changed(cx: &mut App) {
    fn resync<T: Game + attention::Played>(cx: &mut App) {
        if let Some(m) = if_live::<T>(cx) {
            m.update(cx, attention::resync);
        }
    }
    resync::<sudoku::model::Sudoku>(cx);
    resync::<slide::model::Slide>(cx);
    resync::<mines::model::Mines>(cx);
    resync::<jigsaw::model::Jigsaw>(cx);
}

fn slot_mut<T: Game>(cx: &mut App) -> Option<&mut Slot<T>> {
    cx.has_global::<Models>().then(|| T::slot(cx.global_mut::<Models>()))
}

/// A game's model if it exists (never creates it).
pub fn if_live<T: Game>(cx: &App) -> Option<Entity<T>> {
    cx.try_global::<Models>().and_then(|m| T::peek(m).model.clone())
}

/// A view of the game was made: it holds the model until it is dropped.
pub fn join<V: 'static, T: Game>(cx: &mut Context<V>) -> Subscription {
    let slot = T::slot(cx.default_global::<Models>());
    slot.users.join();
    slot.idle = None;
    cx.on_release(|_, cx| {
        let last = slot_mut::<T>(cx).is_some_and(|slot| slot.users.leave());
        // Deferred: a view replaced in the same update (a rebuilt panel)
        // joins again before the model would go.
        if last {
            cx.defer(|cx| {
                if cx.try_global::<Models>().is_some_and(|m| T::peek(m).users.none()) {
                    stop::<T>(cx);
                }
            });
        }
    })
}

/// Saves the game and lets its model go (no view shows it, or the plugin
/// was switched off).
pub fn stop<T: Game>(cx: &mut App) {
    let Some(slot) = slot_mut::<T>(cx) else { return };
    (slot.idle, slot.waiting) = (None, None);
    if let Some(m) = slot.model.take() {
        m.update(cx, |m, cx| m.stop(cx));
        let models = cx.global_mut::<Models>();
        if models.none() {
            models.locks = None;
        }
    }
}

/// Runs `then` once the save of `model` was read, after what already waits;
/// `false`: too much does.
pub fn when_loaded<T: Game>(model: &Entity<T>, then: impl FnOnce(&mut App) + 'static, cx: &mut App) -> bool {
    model.update(cx, T::load);
    if let Some(waiting) = &mut T::slot(cx.default_global::<Models>()).waiting {
        if waiting.run.len() >= MAX_WAITING {
            return false;
        }
        waiting.run.push(Box::new(then));
        return true;
    }
    let loaded = cx.observe(model, |model, cx| {
        if model.read(cx).is_loaded()
            && let Some(waiting) = slot_mut::<T>(cx).and_then(|slot| slot.waiting.take())
        {
            for run in waiting.run {
                run(cx);
            }
        }
    });
    T::slot(cx.default_global::<Models>()).waiting = Some(Waiting { run: vec![Box::new(then)], _loaded: loaded });
    true
}

/// Keeps the model though no view shows it, until [`let_go`].
pub fn hold<T: Game>(cx: &mut App) {
    let slot = T::slot(cx.default_global::<Models>());
    slot.users.join();
    slot.idle = None;
}

/// What [`hold`] was for is done: with no view of it, the model goes after
/// [`COMMAND_KEEP`], and what it began has time to finish.
pub fn let_go<T: Game>(cx: &mut App) {
    if slot_mut::<T>(cx).is_some_and(|slot| slot.users.leave()) {
        keep_for_command::<T>(cx);
    }
}

/// A command used the model: with no view of it, let it go after
/// [`COMMAND_KEEP`] without another command.
pub fn keep_for_command<T: Game>(cx: &mut App) {
    if !cx.try_global::<Models>().is_some_and(|m| T::peek(m).users.none() && T::peek(m).model.is_some()) {
        return;
    }
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(COMMAND_KEEP).await;
        cx.update(|cx| {
            if cx.try_global::<Models>().is_some_and(|m| T::peek(m).users.none()) {
                stop::<T>(cx);
            }
        });
    });
    T::slot(cx.default_global::<Models>()).idle = Some(task);
}

/// The Sudoku model, created (and loading) on first use.
pub fn sudoku(cx: &mut App) -> Entity<sudoku::model::Sudoku> {
    model(cx)
}

/// The 2048 model, created (and loading) on first use.
pub fn tiles(cx: &mut App) -> Entity<tiles::model::Tiles> {
    model(cx)
}

/// The Sudoku model if it exists (never creates it).
pub fn sudoku_if_live(cx: &App) -> Option<Entity<sudoku::model::Sudoku>> {
    if_live(cx)
}

pub fn tiles_if_live(cx: &App) -> Option<Entity<tiles::model::Tiles>> {
    if_live(cx)
}

/// A Sudoku view holds the model while it lives (keep the subscription).
pub fn join_sudoku<V: 'static>(cx: &mut Context<V>) -> Subscription {
    join::<V, sudoku::model::Sudoku>(cx)
}

/// A 2048 view holds the model while it lives (keep the subscription).
pub fn join_tiles<V: 'static>(cx: &mut Context<V>) -> Subscription {
    join::<V, tiles::model::Tiles>(cx)
}

/// Writes any unsaved game now (the shell is restarting).
pub fn flush_all(cx: &mut App) {
    if let Some(m) = sudoku_if_live(cx) {
        m.update(cx, |m, _| save_io::flush(m));
    }
    if let Some(m) = tiles_if_live(cx) {
        m.update(cx, |m, _| save_io::flush(m));
    }
    flush::<slide::model::Slide>(cx);
    flush::<mines::model::Mines>(cx);
    flush::<jigsaw::model::Jigsaw>(cx);
}

/// Writes one game's unsaved play now.
fn flush<T: Game + save_io::Persist>(cx: &mut App) {
    if let Some(m) = if_live::<T>(cx) {
        m.update(cx, |m, _| save_io::flush(m));
    }
}

/// The plugin was switched off: save its game and let the model go (the
/// views that held it are gone with the plugin's instances).
pub fn stop_sudoku(cx: &mut App) {
    stop::<sudoku::model::Sudoku>(cx);
}

pub fn stop_tiles(cx: &mut App) {
    stop::<tiles::model::Tiles>(cx);
}

/// Whether a game's model is alive (tests and `diagnostics`).
pub fn live_models(cx: &App) -> (bool, bool) {
    cx.try_global::<Models>().map_or((false, false), |m| (m.sudoku.model.is_some(), m.tiles.model.is_some()))
}

/// The shell's state without a window, for tests of what a model does with
/// it. Nothing of the person running them is read or written.
#[cfg(test)]
pub(crate) mod testing {
    use gpui::{App, AppContext as _, AsyncApp, Context, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, Render, Window, WindowHandle, WindowOptions, point, px, size};

    /// Changes the shell's settings; whoever watches them hears of it.
    pub fn set(cx: &mut AsyncApp, change: impl FnOnce(&mut mandara_config::ShellConfig)) {
        cx.update(|cx| {
            crate::state::config(cx).update(cx, |store, cx| {
                store.update(change);
                cx.notify();
            });
        });
    }

    /// Says `value` for `key` of the game `id`.
    pub fn set_game(cx: &mut AsyncApp, id: &str, key: &str, value: impl Into<toml::Value>) {
        set(cx, |c| {
            c.plugins.settings.entry(id.into()).or_default().insert(key.into(), value.into());
        });
    }

    /// One font for everything, the same on every machine.
    fn font(cx: &mut App) {
        const FILE: &[u8] = include_bytes!("../../../../vendor/gpui_wgpu/test_data/NotoSansDevanagari-Regular.ttf");
        cx.text_system().add_fonts(vec![FILE.into()]).expect("a font");
        let f = || gpui::SharedString::from("Noto Sans Devanagari");
        cx.set_global(crate::fonts::Fonts { ui: f(), display: f(), arabic: f(), mono: f(), fallbacks: Vec::new(), bar: f(), panels: f(), studio: f(), widgets: f(), scripture: f(), hadith: f(), emoji: None });
    }

    /// A sidebar card in a window of its own, for real clicks and keys.
    pub struct Shown<V: 'static> {
        window: WindowHandle<V>,
        cx: AsyncApp,
    }

    impl<V: Render> Shown<V> {
        pub const SIZE: (f32, f32) = (340.0, 760.0);

        pub fn new(cx: &AsyncApp, view: impl FnOnce(&mut Window, &mut Context<V>) -> V) -> Self {
            let cx = cx.clone();
            cx.update(font);
            let bounds = gpui::Bounds { origin: point(px(0.0), px(0.0)), size: size(px(Self::SIZE.0), px(Self::SIZE.1)) };
            let window = cx.update(|cx| cx.open_window(WindowOptions { window_bounds: Some(gpui::WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| cx.new(|cx| view(window, cx)))).expect("a window");
            let mut shown = Self { window, cx };
            // The card's edge: it takes the keyboard.
            shown.click(point(px(3.0), px(30.0)));
            shown
        }

        fn on_window(&mut self, f: impl FnOnce(&mut Window, &mut App)) {
            self.cx.update(|cx| cx.update_window(self.window.into(), |_, window, cx| f(window, cx))).expect("the window");
        }

        /// Twice: a card learns its width from the first frame.
        fn draw(&mut self) {
            for _ in 0..2 {
                self.on_window(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
            }
        }

        fn input(&mut self, event: PlatformInput) {
            self.draw();
            self.on_window(|window, cx| {
                window.dispatch_event(event, cx);
            });
        }

        pub fn press(&mut self, at: Point<Pixels>) {
            self.input(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }));
        }

        /// Moves with the button held.
        pub fn drag(&mut self, to: Point<Pixels>) {
            self.input(PlatformInput::MouseMove(MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), ..Default::default() }));
        }

        pub fn lift(&mut self, at: Point<Pixels>) {
            self.input(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }));
        }

        pub fn click(&mut self, at: Point<Pixels>) {
            self.press(at);
            self.lift(at);
        }

        pub fn key(&mut self, key: &'static str) {
            self.draw();
            let key = Keystroke::parse(key).expect("a key");
            self.on_window(|window, cx| {
                window.dispatch_keystroke(key, cx);
            });
        }

        pub fn view<R>(&mut self, f: impl FnOnce(&mut V, &mut Context<V>) -> R) -> R {
            self.cx.update(|cx| self.window.update(cx, |view, _, cx| f(view, cx))).expect("the window")
        }

        /// Clicks all over the card between two heights, after `before` each
        /// time: every button there is met.
        pub fn click_all_over(&mut self, heights: std::ops::Range<f32>, mut before: impl FnMut(&mut V, &mut Context<V>)) {
            const STEP: f32 = 16.0;
            let across = |to: f32, from: f32| (0..).map(move |i| from + STEP * i as f32).take_while(move |v| *v < to);
            for y in across(heights.end, heights.start) {
                for x in across(Self::SIZE.0 - 8.0, 8.0) {
                    self.view(&mut before);
                    self.click(point(px(x), px(y)));
                }
            }
        }
    }

    static RUN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Where the games of the test that runs are saved: a folder of its own,
    /// as the one before may still be writing.
    pub fn state_dir() -> std::path::PathBuf {
        let run = RUN.load(std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!("mandara-test-{}", std::process::id())).join(run.to_string())
    }

    /// Runs `steps`, then ends. Observers have run between two updates. One
    /// at a time, and each starts without a save.
    pub fn in_shell<F: Future<Output = ()> + 'static>(steps: impl FnOnce(AsyncApp) -> F + 'static) {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ran = done.clone();
        // No photo leaves for the network from a test.
        mandara_services::offline::set(true);
        gpui_platform::application().with_windowing(gpui::WindowingRequest::Headless).run(move |cx: &mut App| {
            let dir = tempfile::tempdir().unwrap();
            let store = mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap();
            crate::state::init_state(store, cx);
            cx.spawn(async move |cx| {
                steps(cx.clone()).await;
                ran.set(true);
                drop(dir);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        assert!(done.get(), "it ran to its end");
    }
}

#[cfg(test)]
mod tests {
    use super::Users;

    #[test]
    fn the_last_view_leaving_lets_the_model_go() {
        let mut users = Users::default();
        assert!(users.none());
        users.join();
        users.join();
        assert!(!users.leave(), "the panel still shows the game");
        assert!(users.leave(), "the sidebar card was the last view");
        assert!(users.none());
        // A late release never underflows into "in use".
        assert!(users.leave());
        assert!(users.none());
    }
}
