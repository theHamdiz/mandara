//! Studio → Typography → Library: fonts to install, from Google Fonts,
//! Noto, sources you add and your own files.
//!
//! Everything here exists only while the tab is shown. [`FontLibrary`]
//! owns the compact catalogue (one buffer per source), the reused list of
//! matching families, a small cache of rows with their preview pictures
//! and the one preview thread; dropping it lets go of all of them. What
//! you typed and picked stays with the page as [`Kept`], names only. Only
//! the installs, and a source being added, live on ([`installs`]).
//!
//! Each part is a view of its own, kept as it was drawn until
//! [`FontLibrary::changed`] names it: the toolbar, what is said above the
//! list, the count, the list ([`List`]), the pane and the bar under them
//! ([`Piece`]). The page itself is drawn with any of them, so it only puts
//! them in place. Scrolling draws the list. Progress draws the bar, the
//! pane when it is about its family, and the ends of the rows being
//! installed, which lie over the list ([`Steps`]) and move with it.
//! Nothing draws by itself.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, RenderImage, ScrollStrategy, SharedString, Task, UniformListScrollHandle, WeakEntity, Window};
use mandara_i18n::{Lang, t};
use mandara_services::font_library::catalog::{Builder, Catalog, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::preview::{Drawn, Look, Origin, Previews, Want};
use mandara_services::font_library::{Category, Env, Event, FamilyRef, FamilySet, Filter, Installed, Key, Library, Outcome, Script, Sort, State, Work, source};
use mandara_ui::state::{config, update_config};
use mandara_ui::text_field::TextField;
use smallvec::SmallVec;

use super::popover::{Appear, TriggerBounds};

mod folder;
mod installs;
mod view;

use folder::Folder;
use view::{BarTexts, Facts, List, Piece, Steps};

/// Rows kept with their pictures: a few screens' worth.
const MAX_ROWS: usize = 48;
/// Previews are asked for once the list rests this long.
const PREVIEW_SETTLE: Duration = Duration::from_millis(60);
/// The folder is looked at once its changes rest this long.
const FOLDER_SETTLE: Duration = Duration::from_millis(300);
/// How long "Click again to remove" waits for the second click.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// Pictures that arrive within this time are shown in one frame.
const PREVIEW_BATCH: Duration = Duration::from_millis(80);

/// What stays while the library isn't shown (another tab, a hidden
/// window): the search and the choices, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Kept {
    asked: Asked,
    selected: Vec<Key>,
    open: Option<Key>,
    top: usize,
    /// Fetching was stopped by hand.
    stopped: bool,
    /// The sources were shown, and the address typed there.
    sources: bool,
    address: String,
}

impl Kept {
    /// What to come back to while this still waits for the lists to be read:
    /// what was typed or chosen meanwhile counts, and the rest stays.
    fn waiting(&self, asked: &Asked) -> Self {
        Self { asked: asked.clone(), top: if *asked == self.asked { self.top } else { 0 }, ..self.clone() }
    }
}

/// Which families to list.
#[derive(Clone, Debug, Default, PartialEq)]
struct Asked {
    text: String,
    category: Option<Category>,
    script: Option<Script>,
    variable: bool,
    installed: bool,
    sort: Sort,
}

/// What is beside the list (over it in a narrow window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    None,
    Family(FamilyRef),
    Sources,
}

/// The parts of the page drawn apart from each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Toolbar,
    Notices,
    Count,
    List,
    Pane,
    Bar,
}

impl Part {
    const ALL: [Part; 6] = [Part::Toolbar, Part::Notices, Part::Count, Part::List, Part::Pane, Part::Bar];
}

/// The views of the page.
struct Views {
    toolbar: Entity<Piece>,
    notices: Entity<Piece>,
    count: Entity<Piece>,
    pane: Entity<Piece>,
    bar: Entity<Piece>,
    list: Entity<List>,
    steps: Entity<Steps>,
}

impl Views {
    fn new(page: &Page, cx: &mut App) -> Self {
        let mut piece = |draw| cx.new(|cx| Piece::new(page.clone(), draw, cx));
        Self {
            toolbar: piece(FontLibrary::toolbar),
            notices: piece(FontLibrary::notices),
            count: piece(FontLibrary::count_line),
            pane: piece(FontLibrary::pane),
            bar: piece(FontLibrary::bar),
            list: cx.new(|cx| List::new(page.clone(), cx)),
            steps: cx.new(|_| Steps::new(page.clone())),
        }
    }
}

/// What the picked families come to, those being installed or removed aside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Picked {
    installed: usize,
    new: usize,
    /// To download for the new ones.
    bytes: u64,
}

/// What a second click removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Removal {
    Family(FamilyRef),
    Picked,
}

/// The removal that was clicked once.
#[derive(Debug, Default)]
struct Confirm(Option<Removal>);

impl Confirm {
    /// Whether this click is the second one on the same button.
    fn click(&mut self, what: Removal) -> bool {
        let sure = self.0 == Some(what);
        self.0 = (!sure).then_some(what);
        sure
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    Category,
    Script,
    Sort,
}

impl Menu {
    const ALL: [Menu; 3] = [Menu::Category, Menu::Script, Menu::Sort];
}

/// An open drop-down.
struct OpenMenu {
    menu: Menu,
    appear: Appear,
    cursor: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

/// The preview of one row.
enum Preview {
    /// Not drawn yet.
    Wanted,
    /// The picture and its size on screen.
    Ready(Arc<RenderImage>, f32, f32),
    /// This family has none, and why if there is something to say.
    None(Option<SharedString>),
}

/// The texts and picture of a family on screen, made once.
struct Row {
    family: FamilyRef,
    used: u32,
    key: Key,
    name: SharedString,
    about: SharedString,
    preview: Preview,
}

/// What was read from disk.
struct Loaded {
    library: Library,
    receipts: Vec<Installed>,
    state: State,
}

/// Work with the network that is going on.
struct Fetching(Arc<AtomicBool>);

impl Drop for Fetching {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(super) struct FontLibrary {
    env: Env,
    library: Arc<Library>,
    /// Each catalogue's source.
    sources: Vec<SourceMeta>,
    state: State,
    receipts: Vec<Installed>,
    installed: FamilySet,
    /// Waiting to be installed or removed, or in the middle of it.
    busy: FamilySet,
    scripts: Rc<[(Script, SharedString)]>,
    loading: bool,
    fetching: Option<Fetching>,
    error: Option<SharedString>,
    /// Fetching was stopped by hand: it doesn't start again by itself.
    stopped: bool,
    /// Counts loads; answers to an earlier one are dropped.
    visit: u64,

    /// What to come back to, until the lists are read for the first time.
    pending: Option<Kept>,
    asked: Asked,
    shown: Vec<FamilyRef>,
    selected: FamilySet,
    picked: Picked,
    confirm: Confirm,
    /// Forgets the first click.
    _unconfirm: Task<()>,
    /// Where a range selection starts.
    anchor: usize,
    /// Installed fonts not in any list changed: read the folder again.
    unlisted: bool,
    /// The folder changed while Studio was busy: look when it's done.
    unseen: bool,
    /// Follows the folder; goes with the page, and the watch with it.
    _folder: Task<()>,

    rows: Vec<Row>,
    tick: u32,
    visible: Range<usize>,
    previews: Option<Previews>,
    look: Option<Look>,
    /// The language the rows are written in.
    lang: Lang,
    /// Asks for previews once the list rests.
    _settle: Task<()>,
    /// The rows drawn last that are being installed: [`Steps`] draws their
    /// ends.
    stepping: SmallVec<[(usize, FamilyRef); mandara_services::font_library::queue::CONCURRENT]>,

    pane: Pane,
    detail: Option<(FamilyRef, Arc<Detail>)>,
    /// The words of the pane, and of the bar, as they were last written.
    facts: Option<Facts>,
    bar_texts: Option<BarTexts>,
    /// Whether browsing online was on when the page was last drawn anew.
    was_online: bool,
    menu: Option<OpenMenu>,
    triggers: [TriggerBounds; Menu::ALL.len()],
    search: Entity<TextField>,
    address: Option<Entity<TextField>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// Has the keys while the pane is in the list's place.
    pane_focus: FocusHandle,
    cursor: usize,
    /// The width the page gives it.
    width: f32,
    views: Views,
}

/// Whether both name the same installs, in any order.
fn same_receipts(a: &[Installed], b: &[Installed]) -> bool {
    fn sorted(list: &[Installed]) -> Vec<&Installed> {
        let mut list: Vec<&Installed> = list.iter().collect();
        list.sort_unstable_by(|a, b| a.family.cmp(&b.family).then_with(|| a.source.cmp(&b.source)));
        list
    }
    a.len() == b.len() && sorted(a) == sorted(b)
}

/// Reads the lists and the installed fonts. Installed families no list
/// names (your own files, removed sources) get lists of their own.
fn read(env: &Env) -> Loaded {
    let sources = env.sources();
    let mut library = sources.open();
    let state = sources.state(&library);
    let receipts = env.store.installed();
    let ids: Vec<String> = library.catalogs().iter().map(|c| c.meta().id).collect();
    let mut unlisted: BTreeMap<&str, (Builder, &str)> = BTreeMap::new();
    for receipt in &receipts {
        if ids.iter().zip(library.catalogs()).any(|(id, c)| *id == receipt.source && c.find(&receipt.family).is_some()) {
            continue;
        }
        let files = receipt.fonts().map(|f| FontFile { path: f.name.clone(), size: f.size, sha256: f.sha256.clone(), ..FontFile::default() }).collect();
        let detail = Detail { family: receipt.family.clone(), designer: receipt.designer.clone(), license: receipt.license.clone(), files, ..Detail::default() };
        let (builder, _) = unlisted.entry(&receipt.source).or_insert_with(|| (Builder::default(), &receipt.source_name));
        if let Err(e) = builder.push(&Entry { detail, categories: Vec::new(), scripts: Vec::new() }) {
            tracing::warn!("font library: {}: {e}", receipt.family);
        }
    }
    for (id, (builder, name)) in unlisted {
        let meta = SourceMeta { id: id.into(), name: name.into(), ..SourceMeta::default() };
        match builder.finish(&meta).and_then(|bytes| Catalog::from_bytes(&bytes)) {
            Ok(catalog) => library.add(catalog),
            Err(e) => tracing::warn!("font library: {id}: {e}"),
        }
    }
    Loaded { library, receipts, state }
}

/// Runs blocking `work` on a thread of its own (the network may take
/// minutes) and hands its result to `done`.
fn on_thread<T: Send + 'static>(cx: &mut Context<FontLibrary>, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut FontLibrary, T, &mut Context<FontLibrary>) + 'static) {
    let result = mandara_ui::font_library::on_thread("mandara-font-lists", work);
    cx.spawn(async move |this, cx| {
        if let Ok(result) = result.recv().await {
            let _ = this.update(cx, |this, cx| done(this, result, cx));
        }
    })
    .detach();
}

impl FontLibrary {
    pub(super) fn new(env: Env, kept: Kept, cx: &mut Context<Self>) -> Self {
        let me = cx.entity().downgrade();
        let search = {
            let me = me.clone();
            cx.new(|cx| {
                let field = Rc::new(move |text: String, _: &mut Window, cx: &mut App| {
                    let _ = me.update(cx, |this, cx| this.ask(|asked| asked.text = text, cx));
                });
                TextField::new(kept.asked.text.clone(), t("Search fonts and designers"), true, field, cx).search()
            })
        };
        installs::watch(me.clone(), cx);
        installs::restore(&env, cx);
        // One that was added meanwhile isn't waiting to be.
        let typed = kept.address.clone();
        let typed = if source::find_added(&env.added, &typed).is_some() { String::new() } else { typed };
        let address = (!typed.is_empty()).then(|| Self::address_field(typed, cx));
        // The pictures leave every window's atlas with the page.
        cx.on_release(|this, cx| {
            for row in std::mem::take(&mut this.rows) {
                row.release(None, cx);
            }
            cx.defer(|_| mandara_services::memory::request_trim());
        })
        .detach();
        // Sources, going online and the fonts in use may change elsewhere.
        cx.observe(&config(cx), |this, _, cx| this.follow_settings(cx)).detach();
        let library = Library::new(Vec::new());
        let folder = Self::follow_folder(env.store.root().to_path_buf(), cx);
        let mut this = Self {
            env,
            sources: Vec::new(),
            state: State::Fresh,
            receipts: Vec::new(),
            installed: FamilySet::for_library(&library),
            selected: FamilySet::for_library(&library),
            busy: FamilySet::for_library(&library),
            library: Arc::new(library),
            scripts: Rc::new([]),
            loading: false,
            fetching: None,
            error: None,
            stopped: kept.stopped,
            visit: 0,
            asked: kept.asked.clone(),
            pane: if kept.sources { Pane::Sources } else { Pane::None },
            pending: Some(kept),
            shown: Vec::new(),
            picked: Picked::default(),
            confirm: Confirm::default(),
            _unconfirm: Task::ready(()),
            anchor: 0,
            unlisted: false,
            unseen: false,
            _folder: folder,
            rows: Vec::new(),
            tick: 0,
            visible: 0..0,
            previews: None,
            look: None,
            lang: mandara_i18n::language(),
            _settle: Task::ready(()),
            stepping: SmallVec::new(),
            detail: None,
            facts: None,
            bar_texts: None,
            was_online: config(cx).read(cx).get().font_library.online,
            menu: None,
            triggers: Default::default(),
            search,
            address,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            pane_focus: cx.focus_handle(),
            cursor: 0,
            width: 0.0,
            views: Views::new(&me, cx),
        };
        this.reload(cx);
        this
    }

    /// Has `parts` drawn again, at the height they then need.
    fn changed(&mut self, parts: &[Part], cx: &mut Context<Self>) {
        for part in parts {
            let piece = match part {
                Part::Toolbar => &self.views.toolbar,
                Part::Notices => &self.views.notices,
                Part::Count => &self.views.count,
                Part::Pane => &self.views.pane,
                Part::Bar => {
                    self.bar_texts = None;
                    &self.views.bar
                }
                Part::List => {
                    self.views.list.update(cx, |_, cx| cx.notify());
                    continue;
                }
            };
            piece.update(cx, Piece::changed);
        }
        cx.notify();
    }

    fn address_field(text: String, cx: &mut App) -> Entity<TextField> {
        cx.new(|cx| TextField::new(text, "https://…", true, Rc::new(|_, _, _| {}), cx))
    }

    /// Keeps up with fonts installed or removed outside Studio, until the
    /// page goes.
    fn follow_folder(root: std::path::PathBuf, cx: &mut Context<Self>) -> Task<()> {
        let start = mandara_ui::font_library::on_thread("mandara-font-lists", move || Folder::watch(root));
        cx.spawn(async move |this, cx| {
            let (mut folder, changes) = match start.recv().await {
                Ok(Ok(started)) => started,
                Err(_) => return,
                Ok(Err(e)) => return tracing::warn!("font library: watching the fonts folder: {e}"),
            };
            while changes.recv().await.is_ok() {
                cx.background_executor().timer(FOLDER_SETTLE).await;
                let _ = changes.try_recv();
                let followed = mandara_ui::font_library::on_thread("mandara-font-lists", move || {
                    let moved = folder.follow();
                    (folder, moved)
                });
                let moved;
                (folder, moved) = match followed.recv().await {
                    Ok(followed) => followed,
                    Err(_) => return,
                };
                if let Err(e) = moved {
                    tracing::warn!("font library: watching the fonts folder: {e}");
                }
                if this.update(cx, |this, cx| this.look_at_folder(cx)).is_err() {
                    return;
                }
            }
        })
    }

    /// Shows what the folder holds now, if that isn't what is shown.
    fn look_at_folder(&mut self, cx: &mut Context<Self>) {
        // Studio's own installs are followed one by one.
        self.unseen = self.loading || installs::summary(cx).active();
        if self.unseen {
            return;
        }
        let (visit, store) = (self.visit, self.env.store.clone());
        on_thread(cx, move || store.installed(), move |this, receipts, cx| {
            if this.visit != visit {
                return;
            }
            // A font replaced or put there by hand changes no receipt.
            let me = cx.entity().downgrade();
            mandara_ui::font_library::reload(
                |c| c.drawn_studio_typography(),
                move |changed, cx| {
                    if changed {
                        installs::tell_shell(cx);
                        let _ = me.update(cx, |this, cx| this.draw_installed_again(cx));
                    }
                },
                cx,
            );
            if !same_receipts(&this.receipts, &receipts) {
                this.reload(cx);
            }
        });
    }

    /// The files of installed families may be other ones: draws them anew.
    fn draw_installed_again(&mut self, cx: &mut Context<Self>) {
        let (gone, kept) = std::mem::take(&mut self.rows).into_iter().partition(|row| self.installed.contains(row.family));
        self.rows = kept;
        for row in Vec::from_iter::<Vec<Row>>(gone) {
            row.release(None, cx);
        }
        self.visible = 0..0;
        self.changed(&[Part::List, Part::Pane], cx);
    }

    /// What to come back to.
    pub(super) fn kept(&self, cx: &App) -> Kept {
        let kept = match &self.pending {
            Some(pending) => pending.waiting(&self.asked),
            None => Kept {
                asked: self.asked.clone(),
                selected: self.selected.iter().filter_map(|f| self.key(f)).collect(),
                open: if let Pane::Family(f) = self.pane { self.key(f) } else { None },
                top: self.visible.start,
                ..Kept::default()
            },
        };
        Kept { stopped: self.stopped, sources: self.pane == Pane::Sources, address: self.address.as_ref().map(|field| field.read(cx).value.clone()).unwrap_or_default(), ..kept }
    }

    pub(super) fn set_width(&mut self, width: f32, cx: &mut App) {
        if std::mem::replace(&mut self.width, width) != width {
            // The page is being drawn: these are too, once their old height
            // is forgotten.
            for piece in [&self.views.toolbar, &self.views.notices, &self.views.bar] {
                piece.update(cx, |piece, _| piece.forget_height());
            }
        }
    }

    fn key(&self, family: FamilyRef) -> Option<Key> {
        Some(Key { source: self.sources.get(family.catalog())?.id.clone(), family: self.library.family(family)?.name.into() })
    }

    fn find(&self, key: &Key) -> Option<FamilyRef> {
        self.sources.iter().enumerate().filter(|(_, s)| s.id == key.source).find_map(|(i, _)| self.library.catalogs().get(i)?.find(&key.family).map(|row| FamilyRef::new(i, row)))
    }

    /// Reads the lists from disk in the background.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.visit += 1;
        self.loading = true;
        let (visit, env) = (self.visit, self.env.clone());
        on_thread(cx, move || read(&env), move |this, loaded, cx| {
            if this.visit == visit {
                this.loaded(loaded, cx);
            }
        });
    }

    fn loaded(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        // As it is now: reading took a while.
        let kept = self.kept(cx);
        self.pending = None;
        self.loading = false;
        self.unlisted = false;
        // References belong to the lists they were made from.
        self.previews = None;
        let before = std::mem::take(&mut self.rows);
        self.visible = 0..0;
        self.sources = loaded.library.catalogs().iter().map(Catalog::meta).collect();
        self.scripts = loaded.library.scripts().into_iter().filter(|(_, name, _)| view::known_script(name)).map(|(code, name, _)| (code, name.into())).collect();
        self.library = Arc::new(loaded.library);
        self.state = loaded.state;
        self.receipts = loaded.receipts;
        self.installed = FamilySet::for_library(&self.library);
        for receipt in &self.receipts {
            if let Some(family) = self.find(&Key { source: receipt.source.clone(), family: receipt.family.clone() }) {
                self.installed.set(family, true);
            }
        }
        self.selected = FamilySet::for_library(&self.library);
        for key in &kept.selected {
            if let Some(family) = self.find(key) {
                self.selected.set(family, true);
            }
        }
        self.keep_pictures(before, cx);
        self.follow_jobs(cx);
        self.count_selected();
        self.confirm = Confirm::default();
        let detail = self.detail.take().map(|(_, detail)| detail);
        self.facts = None;
        if self.pane != Pane::Sources {
            self.pane = Pane::None;
            if let Some(family) = kept.open.and_then(|key| self.find(&key)) {
                // What was read of it stays until it is read again, so the
                // pane keeps its place.
                self.show_family(family, detail, cx);
            }
        }
        self.relist(cx);
        self.scroll.scroll_to_item(kept.top.min(self.shown.len().saturating_sub(1)), ScrollStrategy::Top);
        if self.state == State::Missing && self.online(cx) && self.error.is_none() && !self.stopped {
            self.fetch(false, cx);
        }
        if self.unseen {
            self.look_at_folder(cx);
        }
        self.changed(&Part::ALL, cx);
    }

    /// Notes which families are being worked on.
    fn follow_jobs(&mut self, cx: &App) {
        self.busy = FamilySet::for_library(&self.library);
        for key in installs::unfinished(cx) {
            if let Some(family) = self.find(&key) {
                self.busy.set(family, true);
            }
        }
    }

    fn online(&self, cx: &App) -> bool {
        config(cx).read(cx).get().font_library.online
    }

    /// The person agreed to go online (or took it back).
    fn set_online(&mut self, on: bool, cx: &mut Context<Self>) {
        update_config(cx, move |c| c.font_library.online = on);
        self.follow_online(cx);
    }

    fn follow_online(&mut self, cx: &mut Context<Self>) {
        let on = self.online(cx);
        self.was_online = on;
        self.error = None;
        // Rows drawn without a preview may have one now.
        let before = std::mem::take(&mut self.rows);
        self.keep_pictures(before, cx);
        // Those on screen are looked at again, however few they are.
        self.visible = 0..0;
        if on && self.state == State::Missing {
            self.fetch(false, cx);
        } else if !on {
            self.fetching = None;
            self.previews = None;
        }
        self.changed(&Part::ALL, cx);
    }

    /// Fetches the lists: the one Mandara ships with, or the `newest`.
    fn fetch(&mut self, newest: bool, cx: &mut Context<Self>) {
        if self.fetching.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.fetching = Some(Fetching(stop.clone()));
        self.error = None;
        self.stopped = false;
        let env = self.env.clone();
        on_thread(
            cx,
            move || {
                let sources = env.sources();
                let mut problem = sources.fetch_default(&env.net, newest, &stop).err();
                for address in &env.added {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if (newest || !sources.added_file(address).exists())
                        && let Err(e) = sources.fetch_added(&env.net, address, &stop)
                    {
                        problem.get_or_insert(format!("{address}: {e}"));
                    }
                }
                (stop, problem)
            },
            |this, (stop, problem), cx| {
                // Stopped by hand: nothing went wrong.
                let stopped = stop.load(Ordering::Acquire);
                if !stopped {
                    this.fetching = None;
                    this.error = problem.map(Into::into);
                }
                this.reload(cx);
                this.changed(&[Part::Notices, Part::Pane], cx);
            },
        );
        self.changed(&[Part::Notices, Part::Pane], cx);
    }

    fn stop_fetching(&mut self, cx: &mut Context<Self>) {
        self.stopped |= self.fetching.take().is_some();
        installs::stop_adding(cx);
        self.changed(&[Part::Notices, Part::Pane], cx);
    }

    /// Whether lists are being fetched, an added one included.
    fn busy(&self, cx: &App) -> bool {
        self.fetching.is_some() || installs::adding(cx)
    }

    fn add_typed_source(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.address.as_ref().map(|f| f.read(cx).value.clone()) {
            self.add_source(&text, cx);
        }
    }

    /// Fetches the index at `address` and, when it is one, keeps it.
    fn add_source(&mut self, address: &str, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let checked = source::check_address(address).and_then(|address| match () {
            () if self.env.added.contains(&address) => Err(t("This address is already a source").into()),
            () if self.env.added.len() >= source::MAX_ADDED => Err(t("There are too many sources; remove one first").into()),
            () => Ok(address),
        });
        self.error = None;
        match checked {
            Ok(address) => installs::add_source(self.env.clone(), address, cx),
            Err(e) => self.error = Some(e.into()),
        }
        self.changed(&[Part::Notices, Part::Pane], cx);
    }

    /// The source being added is in the settings now, or can't be.
    fn source_added(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                if let Some(field) = &self.address {
                    field.update(cx, |field, cx| {
                        field.set("");
                        cx.notify();
                    });
                }
                self.follow_settings(cx);
            }
            Err(e) => self.error = Some(e.into()),
        }
        self.changed(&[Part::Notices, Part::Pane], cx);
    }

    fn remove_source(&mut self, address: &str, cx: &mut Context<Self>) {
        self.env.added.retain(|a| a != address);
        let added = self.env.added.clone();
        update_config(cx, move |c| c.font_library.sources = added);
        installs::forget_source(self.env.clone(), address.to_owned());
        self.reload(cx);
        self.changed(&[Part::Pane], cx);
    }

    /// Follows sources added or removed elsewhere (the terminal), going
    /// online there, and which fonts are in use.
    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let added = &config(cx).read(cx).get().font_library.sources;
        if *added != self.env.added {
            self.env.added = added.clone();
            self.reload(cx);
        }
        if self.online(cx) != self.was_online {
            self.follow_online(cx);
        }
        self.changed(&[Part::Pane], cx);
    }

    // ---- the list -----------------------------------------------------

    fn ask(&mut self, change: impl FnOnce(&mut Asked), cx: &mut Context<Self>) {
        let before = self.asked.clone();
        change(&mut self.asked);
        if self.asked != before {
            self.relist(cx);
            self.cursor = 0;
            self.anchor = 0;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.changed(&[Part::Toolbar], cx);
        }
    }

    /// Finds the matching families again, into the same buffer.
    fn relist(&mut self, cx: &mut Context<Self>) {
        let asked = &self.asked;
        let filter = Filter { text: &asked.text, category: asked.category, script: asked.script, variable: asked.variable, only: asked.installed.then_some(&self.installed) };
        self.library.select(&filter, asked.sort, &mut self.shown);
        self.cursor = self.cursor.min(self.shown.len().saturating_sub(1));
        // The rows at these places are other ones now.
        self.visible = 0..0;
        self.changed(&[Part::Count, Part::List], cx);
    }

    fn select(&mut self, at: usize, through: bool, cx: &mut Context<Self>) {
        let Some(&family) = self.shown.get(at) else { return };
        let on = !self.selected.contains(family);
        if through {
            for i in self.anchor.min(at)..=self.anchor.max(at) {
                if let Some(&family) = self.shown.get(i) {
                    self.selected.set(family, true);
                }
            }
        } else {
            self.selected.set(family, on);
        }
        self.anchor = at;
        self.selection_changed(cx);
    }

    fn select_shown(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            for family in &self.shown {
                self.selected.set(*family, true);
            }
        } else {
            self.selected.clear();
        }
        self.selection_changed(cx);
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.count_selected();
        // The button names another number of fonts now.
        let asked = std::mem::take(&mut self.confirm).0;
        self.changed(&[Part::List, Part::Bar], cx);
        if matches!(asked, Some(Removal::Family(_))) {
            self.changed(&[Part::Pane], cx);
        }
    }

    fn count_selected(&mut self) {
        self.picked = Picked::default();
        for family in self.selected.iter().filter(|family| !self.busy.contains(*family)) {
            if self.installed.contains(family) {
                self.picked.installed += 1;
            } else if let Some(f) = self.library.family(family) {
                self.picked.new += 1;
                self.picked.bytes += u64::from(f.size);
            }
        }
    }

    /// Jobs were added, tried again or taken off.
    fn jobs_changed(&mut self, cx: &mut Context<Self>) {
        self.follow_jobs(cx);
        self.selection_changed(cx);
        self.changed(&[Part::Pane], cx);
    }

    /// Installs or removes `families` (those it applies to).
    fn start(&mut self, families: &[FamilyRef], work: &Work, cx: &mut Context<Self>) {
        let removing = *work == Work::Remove;
        let jobs: Vec<_> = families
            .iter()
            .filter(|f| self.installed.contains(**f) == removing)
            .filter_map(|f| Some((self.key(*f)?, work.clone(), if removing { 0 } else { u64::from(self.library.family(*f)?.size) })))
            .collect();
        installs::add(&self.env, jobs, cx);
        self.selected.clear();
        self.jobs_changed(cx);
    }

    /// Whether to remove `what` now. The first click only asks, for a while.
    fn confirmed(&mut self, what: Removal, cx: &mut Context<Self>) -> bool {
        let sure = self.confirm.click(what);
        if !sure {
            self._unconfirm = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CONFIRM_FOR).await;
                let _ = this.update(cx, |this, cx| {
                    this.confirm = Confirm::default();
                    this.changed(&[Part::Pane, Part::Bar], cx);
                });
            });
        }
        self.changed(&[Part::Pane, Part::Bar], cx);
        sure
    }

    /// Asks for font files and archives, and installs what they hold.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let choose = || {
            let globs = ["*.ttf", "*.otf", "*.ttc", "*.otc", "*.zip", "*.TTF", "*.OTF", "*.TTC", "*.OTC", "*.ZIP"];
            mandara_services::file_chooser::open_files(t("Install fonts from files"), t("Fonts and zip archives"), &["font/ttf", "font/otf", "font/collection", "application/zip"], &globs, None)
        };
        installs::pick(self.env.clone(), choose, cx);
    }

    /// News from the installs.
    fn on_install(&mut self, event: &Event, cx: &mut Context<Self>) {
        let family = match event {
            Event::Progress => {
                // Nothing but numbers: the parts keep their places and words.
                self.views.bar.update(cx, |_, cx| cx.notify());
                if matches!(self.pane, Pane::Family(family) if self.busy.contains(family)) {
                    self.views.pane.update(cx, |_, cx| cx.notify());
                }
                return;
            }
            Event::Started(key) => self.find(key),
            Event::Cancelled => {
                self.follow_jobs(cx);
                None
            }
            Event::Finished(key, outcome) => {
                let family = self.find(key);
                self.finished(family, key, outcome, cx);
                family
            }
            Event::Idle { .. } => {
                if self.unlisted {
                    self.reload(cx);
                } else if std::mem::take(&mut self.unseen) {
                    self.look_at_folder(cx);
                }
                None
            }
        };
        self.count_selected();
        self.changed(&[Part::Bar], cx);
        let everything = matches!(event, Event::Cancelled | Event::Idle { .. });
        if everything || family.is_some() && self.visible.clone().any(|i| self.shown.get(i).copied() == family) {
            self.changed(&[Part::List], cx);
        }
        if everything || family.is_some_and(|family| self.pane == Pane::Family(family)) {
            self.changed(&[Part::Pane], cx);
        }
    }

    /// The job for `key` ended.
    fn finished(&mut self, family: Option<FamilyRef>, key: &Key, outcome: &Outcome, cx: &mut Context<Self>) {
        if let Some(family) = family {
            self.busy.set(family, false);
        }
        match (outcome, family) {
            (Outcome::Installed(receipt), Some(family)) => {
                self.receipts.retain(|r| r.source != receipt.source || r.family != receipt.family);
                self.receipts.push(receipt.clone());
                self.installed.set(family, true);
                // Its own file can draw it now.
                if self.try_preview_again(family, true) {
                    self.settle(cx);
                }
            }
            (Outcome::Removed(_), Some(family)) => {
                self.receipts.retain(|r| r.source != key.source || r.family != key.family);
                self.installed.set(family, false);
                // A family only the folder knew goes from the list.
                self.unlisted |= self.sources.get(family.catalog()).is_some_and(|s| s.fetched_at == 0);
            }
            (Outcome::Installed(_) | Outcome::Removed(_) | Outcome::Imported(_), _) => {
                self.unlisted = true;
                return;
            }
            _ => return,
        }
        if self.asked.installed {
            self.relist(cx);
        }
    }

    /// Opens a family's details, from the top when it is another one.
    fn open(&mut self, family: FamilyRef, cx: &mut Context<Self>) {
        if self.pane != Pane::Family(family) {
            view::pane_scroll().0.set_offset(gpui::Point::default());
        }
        let detail = self.detail.take().filter(|(of, _)| *of == family).map(|(_, detail)| detail);
        self.show_family(family, detail, cx);
    }

    /// Shows a family's details: the ones known, until they are read from
    /// disk now.
    fn show_family(&mut self, family: FamilyRef, known: Option<Arc<Detail>>, cx: &mut Context<Self>) {
        self.pane = Pane::Family(family);
        self.detail = known.map(|detail| (family, detail));
        self.facts = None;
        self.settle(cx);
        let (library, visit) = (self.library.clone(), self.visit);
        on_thread(cx, move || library.detail(family), move |this, detail, cx| {
            if this.visit != visit || this.pane != Pane::Family(family) {
                return;
            }
            match detail {
                Ok(detail) => {
                    this.detail = Some((family, Arc::new(detail)));
                    this.facts = None;
                }
                Err(e) => {
                    this.error = Some(e.to_string().into());
                    this.changed(&[Part::Notices], cx);
                }
            }
            this.changed(&[Part::Pane], cx);
        });
        self.changed(&[Part::Toolbar, Part::List, Part::Pane], cx);
    }

    fn show_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if self.pane != pane {
            view::pane_scroll().0.set_offset(gpui::Point::default());
        }
        self.pane = pane;
        self.detail = None;
        self.facts = None;
        self.changed(&[Part::Toolbar, Part::List, Part::Pane], cx);
    }

    // ---- rows and their pictures --------------------------------------

    fn release_rows(&mut self, mut window: Option<&mut Window>, cx: &mut App) {
        for row in std::mem::take(&mut self.rows) {
            row.release(window.as_deref_mut(), cx);
        }
        self.visible = 0..0;
    }

    /// Only the rows of `before` with a picture stay, so reading the lists
    /// again leaves nothing on screen empty.
    fn keep_pictures(&mut self, before: Vec<Row>, cx: &mut App) {
        for mut old in before {
            let new = if matches!(old.preview, Preview::Ready(..)) { self.find(&old.key).and_then(|family| self.make_row(family, cx)) } else { None };
            if let Some(mut row) = new {
                std::mem::swap(&mut row.preview, &mut old.preview);
                self.rows.push(row);
            } else {
                old.release(None, cx);
            }
        }
    }

    /// Writes the rows in `lang`.
    fn speak(&mut self, lang: Lang, cx: &mut App) {
        if std::mem::replace(&mut self.lang, lang) != lang {
            let before = std::mem::take(&mut self.rows);
            self.keep_pictures(before, cx);
            self.visible = 0..0;
        }
    }

    /// Makes sure the rows for the families in `range` exist; the ones not
    /// drawn for longest go when there are too many.
    fn prepare(&mut self, range: Range<usize>, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        if self.look != Some(look) {
            self.look = Some(look);
            self.release_rows(Some(window), cx);
        }
        self.speak(mandara_i18n::language(), cx);
        self.tick = self.tick.wrapping_add(1);
        // The family in the pane keeps its row, listed or not.
        let open = if let Pane::Family(family) = self.pane { Some(family) } else { None };
        for family in range.clone().filter_map(|at| self.shown.get(at).copied()).chain(open).collect::<SmallVec<[_; MAX_ROWS]>>() {
            if let Some(row) = self.rows.iter_mut().find(|r| r.family == family) {
                row.used = self.tick;
                continue;
            }
            if self.rows.len() >= MAX_ROWS.max(range.len())
                && let Some(oldest) = (0..self.rows.len()).max_by_key(|i| self.tick.wrapping_sub(self.rows[*i].used))
            {
                self.rows.swap_remove(oldest).release(Some(window), cx);
            }
            if let Some(row) = self.make_row(family, cx) {
                self.rows.push(row);
            }
        }
        // The list measures its first row alone before it draws.
        let measuring = range.len() == 1 && self.shown.len() > 1;
        if !measuring && self.visible != range {
            let before = std::mem::replace(&mut self.visible, range.clone());
            for at in range.filter(|at| !before.contains(at)) {
                if let Some(family) = self.shown.get(at).copied() {
                    self.try_preview_again(family, false);
                }
            }
            self.settle(cx);
        }
    }

    fn make_row(&self, family: FamilyRef, cx: &App) -> Option<Row> {
        let f = self.library.family(family)?;
        let key = self.key(family)?;
        let mut about = if f.variable() { t("Variable").to_string() } else { view::count_styles(f.files.into()) };
        for category in f.categories() {
            about.push_str(" · ");
            about.push_str(view::category_label(category));
        }
        if !f.designer.is_empty() {
            about.push_str(" · ");
            about.push_str(f.designer);
        }
        let preview = if self.origin(family, cx).is_some() { Preview::Wanted } else { Preview::None(None) };
        Some(Row { family, used: self.tick, name: key.family.clone().into(), key, about: about.into(), preview })
    }

    /// A picture that couldn't be fetched is asked for again when its row
    /// comes back on screen; `any`, one that never existed is too.
    fn try_preview_again(&mut self, family: FamilyRef, any: bool) -> bool {
        let Some(row) = self.rows.iter_mut().find(|r| r.family == family) else { return false };
        let again = matches!(row.preview, Preview::None(Some(_))) || any && matches!(row.preview, Preview::None(None));
        if again {
            row.preview = Preview::Wanted;
        }
        again
    }

    fn row(&self, family: FamilyRef) -> Option<&Row> {
        self.rows.iter().find(|r| r.family == family)
    }

    fn receipt(&self, family: FamilyRef) -> Option<&Installed> {
        let (source, name) = (self.sources.get(family.catalog())?, self.library.family(family)?.name);
        self.receipts.iter().find(|r| r.source == source.id && r.family == name)
    }

    /// Where `family`'s preview can be drawn from: the installed file, or
    /// Google's preview service once you agreed to go online.
    fn origin(&self, family: FamilyRef, cx: &App) -> Option<Origin> {
        if self.installed.contains(family)
            && let Some(receipt) = self.receipt(family)
            && let Some(file) = receipt.fonts().find(|f| f.name.contains("Regular")).or_else(|| receipt.fonts().next())
        {
            return Some(Origin::File(self.env.store.root().join(&receipt.folder).join(&file.name)));
        }
        (self.online(cx) && source::has_previews(&self.sources.get(family.catalog())?.id)).then_some(Origin::Google)
    }

    /// Asks for the previews on screen once the list rests; called again
    /// before that, the wait begins anew.
    fn settle(&mut self, cx: &mut Context<Self>) {
        self._settle = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_SETTLE).await;
            let _ = this.update(cx, Self::ask_previews);
        });
    }

    fn ask_previews(&mut self, cx: &mut Context<Self>) {
        let Some(look) = self.look else { return };
        let mut wants = Vec::new();
        let open = if let Pane::Family(family) = &self.pane { Some(family) } else { None };
        for &family in self.visible.clone().filter_map(|i| self.shown.get(i)).chain(open) {
            if !matches!(self.row(family), Some(Row { preview: Preview::Wanted, .. })) {
                continue;
            }
            let (Some(f), Some(text), Some(origin)) = (self.library.family(family), self.library.sample(family, self.asked.script), self.origin(family, cx)) else { continue };
            wants.push(Want { id: family.bits().into(), family: f.name.into(), text: text.into(), weight: f.weight, italic: f.italic(), origin });
        }
        if wants.is_empty() && self.previews.is_none() {
            return;
        }
        if self.previews.is_none() {
            self.start_previews(cx);
        }
        // An empty list lets go of one scrolled away.
        if let Some(previews) = &self.previews {
            previews.want(wants, look);
        }
    }

    fn start_previews(&mut self, cx: &mut Context<Self>) {
        let (previews, pictures) = match Previews::start(self.env.net.clone(), &self.env.catalogs) {
            Ok(started) => started,
            Err(e) => {
                tracing::warn!("font previews: {e}");
                return;
            }
        };
        self.previews = Some(previews);
        let visit = self.visit;
        cx.spawn(async move |this, cx| {
            while let Ok(first) = pictures.recv().await {
                cx.background_executor().timer(PREVIEW_BATCH).await;
                let alive = this.update(cx, |this, cx| {
                    if this.visit != visit {
                        return false;
                    }
                    let open = |this: &Self, id: u64| matches!(this.pane, Pane::Family(family) if u64::from(family.bits()) == id);
                    let mut in_pane = open(this, first.0.id);
                    this.drawn(first);
                    while let Ok(next) = pictures.try_recv() {
                        in_pane |= open(this, next.0.id);
                        this.drawn(next);
                    }
                    this.changed(if in_pane { &[Part::List, Part::Pane] } else { &[Part::List] }, cx);
                    true
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn drawn(&mut self, (want, look, drawn): (Want, Look, Drawn)) {
        let Some(family) = u32::try_from(want.id).ok().map(FamilyRef::from_bits) else { return };
        // Drawn just before another script was asked for.
        let old = self.library.sample(family, self.asked.script) != Some(want.text.as_str());
        let Some(row) = self.rows.iter_mut().find(|r| r.family == family) else { return };
        if old || self.look != Some(look) || !matches!(row.preview, Preview::Wanted) {
            return;
        }
        row.preview = match drawn {
            Drawn::Ready(picture) => {
                let scale = look.height as f32 / view::PREVIEW_H_PX;
                let (w, h) = (picture.width as f32 / scale, picture.height as f32 / scale);
                match image::RgbaImage::from_raw(picture.width, picture.height, picture.pixels) {
                    Some(pixels) => Preview::Ready(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(pixels)])), w, h),
                    None => Preview::None(None),
                }
            }
            Drawn::Unavailable => Preview::None(None),
            Drawn::Failed(why) => Preview::None(Some(why.into())),
        };
    }
}

impl Row {
    fn release(self, window: Option<&mut Window>, cx: &mut App) {
        if let Preview::Ready(image, ..) = self.preview {
            cx.drop_image(image, window);
        }
    }
}

/// Stops the installs (the plugin went off).
pub(super) fn stop(cx: &mut App) {
    installs::stop(cx);
}

/// Studio's window is closed: `done` runs once the installs can be left.
pub(crate) fn close(done: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    installs::close(done, cx);
}

/// A view's way back to the page it belongs to.
type Page = WeakEntity<FontLibrary>;

#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
mod drawing_tests;
