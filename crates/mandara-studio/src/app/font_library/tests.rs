use std::cell::Cell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, AsyncApp, Context, Entity, RenderImage};
use mandara_services::font_library::catalog::{Builder, Category, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::net::{Hosts, Net};
use mandara_services::font_library::queue::PROGRESS_EVERY;
use mandara_services::font_library::store::{FROM_FILES, Installed, InstalledFile, Store};
use mandara_services::font_library::view::Filter;
use mandara_services::font_library::{Env, FamilyRef, Key, Left, Sort, State, Work};

use super::{Asked, Confirm, FontLibrary, Kept, Pane, Preview, Removal, Row, installs, read, same_receipts, stop};

fn receipt(source: &str, family: &str) -> Installed {
    let file = InstalledFile { name: format!("{family}-Regular.ttf"), size: 7, sha256: "0".repeat(64), license: false };
    Installed { version: 1, family: family.into(), source: source.into(), source_name: format!("{source} name"), names: vec![family.into()], files: vec![file], ..Installed::default() }
}

/// Your own files, and fonts of a source you took off the list, are in no
/// list: they still show, and can be removed.
#[test]
fn installed_fonts_no_list_names_get_lists_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("fonts"));
    for receipt in [receipt(FROM_FILES, "Mine"), receipt("user:gone.example/index.json", "Theirs"), receipt(FROM_FILES, "Also Mine")] {
        let files = receipt.files.clone();
        let mut staged = store.stage(Installed { files: Vec::new(), ..receipt }).unwrap();
        for file in files {
            std::fs::write(staged.slot(&file.name).0, "a font").unwrap();
            staged.add(file);
        }
        store.commit(staged, false).unwrap();
    }
    let env = Env { store, catalogs: dir.path().join("lists"), ..Env::current(Vec::new()) };
    let loaded = read(&env);
    assert_eq!(loaded.state, State::Missing);
    assert_eq!(loaded.receipts.len(), 3);
    let sources: Vec<(String, String, usize)> = loaded.library.catalogs().iter().map(|c| (c.meta().id, c.meta().name, c.len())).collect();
    assert_eq!(sources, [(FROM_FILES.into(), "file name".into(), 2), ("user:gone.example/index.json".into(), "user:gone.example/index.json name".into(), 1)]);
    let mut shown = Vec::new();
    loaded.library.select(&Filter::default(), Sort::Name, &mut shown);
    let names: Vec<&str> = shown.iter().filter_map(|f| Some(loaded.library.family(*f)?.name)).collect();
    assert_eq!(names, ["Also Mine", "Mine", "Theirs"]);
    // Nothing is known of their kind, so a filter for one leaves them out.
    loaded.library.select(&Filter { category: Some(Category::Serif), ..Filter::default() }, Sort::Name, &mut shown);
    assert!(shown.is_empty());
}

/// Studio's own installs change the folder too; they are no news.
#[test]
fn only_other_receipts_are_news() {
    let (a, b) = (receipt("s", "A"), receipt("s", "B"));
    assert!(same_receipts(&[a.clone(), b.clone()], &[b.clone(), a.clone()]));
    let one = std::slice::from_ref(&a);
    assert!(!same_receipts(&[a.clone(), b.clone()], one));
    assert!(!same_receipts(one, &[b]));
    let updated = Installed { version: 2, ..a.clone() };
    assert!(!same_receipts(one, &[updated]));
}

/// Reading the lists takes a moment; a tab left or a word typed in it must
/// not cost what was kept, nor bring back what was typed before.
#[test]
fn waiting_for_the_lists_keeps_what_was_picked_and_what_is_typed() {
    let key = |family: &str| Key { source: "s".into(), family: family.into() };
    let asked = |text: &str| Asked { text: text.into(), ..Asked::default() };
    let kept = Kept { asked: asked("nas"), selected: vec![key("Amiri"), key("Cairo")], open: Some(key("Cairo")), top: 40, ..Kept::default() };
    let same = kept.waiting(&asked("nas"));
    assert_eq!((same.selected.len(), same.open.clone(), same.top), (2, Some(key("Cairo")), 40));
    let typed = kept.waiting(&asked("naskh"));
    assert_eq!((typed.asked.text.as_str(), typed.selected.len(), typed.top), ("naskh", 2, 0));
}

#[test]
fn fonts_go_on_the_second_click_on_the_same_button() {
    let (one, two) = (Removal::Family(FamilyRef::new(0, 1)), Removal::Family(FamilyRef::new(0, 2)));
    let mut confirm = Confirm::default();
    assert!(!confirm.click(one));
    assert!(!confirm.click(two), "another family's button");
    assert!(confirm.click(two));
    assert!(!confirm.click(two), "asked again the next time");
    assert!(!confirm.click(Removal::Picked));
}

// ---- the library in a running app -------------------------------------

/// Time enough for anything a test waits for.
const PATIENCE: Duration = Duration::from_secs(20);
/// The slow server's pieces: how many, how large and how far apart.
const PIECES: usize = 24;
const PIECE: usize = 16 << 10;
const PIECE_PAUSE: Duration = Duration::from_millis(100);

/// Runs `test` in an app without windows, set up as Studio's is. It ends
/// with the test.
pub(in crate::app) fn in_app<F: Future<Output = ()> + 'static>(test: impl FnOnce(tempfile::TempDir, AsyncApp) -> F + 'static) {
    gpui_platform::application().with_windowing(gpui::WindowingRequest::Headless).run(move |cx| {
        let dir = tempfile::tempdir().unwrap();
        mandara_ui::init_state(mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap(), cx);
        cx.spawn(async move |cx| {
            test(dir, cx.clone()).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

/// Waits until `ready`.
pub(in crate::app) async fn until(cx: &AsyncApp, what: &str, mut ready: impl FnMut(&mut App) -> bool) {
    let start = Instant::now();
    while !cx.update(&mut ready) {
        assert!(start.elapsed() < PATIENCE, "still waiting: {what}");
        cx.background_executor().timer(Duration::from_millis(10)).await;
    }
}

/// Held by tests that draw previews: [`preview_threads`] counts all of them.
pub(in crate::app) fn previews_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The preview threads of this process.
#[cfg(target_os = "linux")]
pub(in crate::app) fn preview_threads() -> usize {
    // The kernel keeps 15 letters of a thread's name.
    std::fs::read_dir("/proc/self/task").unwrap().flatten().filter(|task| std::fs::read_to_string(task.path().join("comm")).is_ok_and(|name| name.trim() == "mandara-font-pr")).count()
}

/// A library of one family, whose file `host` serves.
pub(in crate::app) fn one_family(dir: &std::path::Path, host: &str, size: usize) -> Env {
    families(dir, host, &["Slow"], size, &"0".repeat(64))
}

/// A library of `names`, each one file of `size` bytes.
fn families(dir: &std::path::Path, host: &str, names: &[&str], size: usize, sha256: &str) -> Env {
    let mut builder = Builder::default();
    for name in names {
        let file = FontFile { path: format!("ofl/{name}/{name}-Regular.ttf"), size: size as u64, sha256: sha256.into(), weight: 400, ..FontFile::default() };
        let detail = Detail { family: (*name).into(), files: vec![file], ..Detail::default() };
        builder.push(&Entry { detail, categories: vec![Category::Sans], scripts: Vec::new() }).unwrap();
    }
    let meta = SourceMeta { id: "google/fonts".into(), name: "Google Fonts".into(), curated: true, repo: "google/fonts".into(), rev: "0".repeat(40), fetched_at: u64::MAX, ..SourceMeta::default() };
    std::fs::write(dir.join("google-fonts.cat"), builder.finish(&meta).unwrap()).unwrap();
    let hosts = Hosts { files: vec![format!("http://{host}/{{path}}")], latest: String::new(), css: format!("http://{host}/css"), subsets: format!("http://{host}/"), https_only: false };
    Env { store: Store::at(dir.join("fonts")), catalogs: dir.into(), added: Vec::new(), net: Net::new(hosts), left: dir.join("left.json") }
}

pub(in crate::app) async fn loaded(env: Env, cx: &AsyncApp) -> Entity<FontLibrary> {
    let library = cx.update(|cx| cx.new(|cx| FontLibrary::new(env, Kept::default(), cx)));
    let weak = library.downgrade();
    until(cx, "the lists to be read", move |cx| weak.upgrade().is_some_and(|l| !l.read(cx).loading)).await;
    library
}

impl Kept {
    /// The sources shown, with `address` typed there and nothing fetched.
    pub(in crate::app) fn typed(address: &str) -> Self {
        Self { stopped: true, sources: true, address: address.into(), ..Self::default() }
    }
}

impl FontLibrary {
    /// Shows the first family with a picture and starts the preview thread,
    /// as a window does; answers with the picture.
    pub(in crate::app) fn show_first(&mut self, cx: &mut Context<Self>) -> std::sync::Weak<RenderImage> {
        let family = self.shown[0];
        let picture = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(image::RgbaImage::new(4, 4))]));
        let mut row = self.make_row(family, cx).unwrap();
        row.preview = Preview::Ready(picture.clone(), 4.0, 4.0);
        self.rows.push(row);
        self.visible = 0..1;
        self.start_previews(cx);
        assert!(self.previews.is_some());
        Arc::downgrade(&picture)
    }
}

/// Lists that are read again find the pictures already drawn.
#[test]
fn reading_the_lists_again_keeps_the_pictures() {
    in_app(async |dir, cx| {
        let library = loaded(one_family(dir.path(), "127.0.0.1:9", 4), &cx).await;
        let picture = cx.update(|cx| library.update(cx, |library, cx| library.show_first(cx)));
        cx.update(|cx| library.update(cx, FontLibrary::reload));
        let weak = library.downgrade();
        until(&cx, "the lists to be read again", move |cx| weak.upgrade().is_some_and(|l| !l.read(cx).loading)).await;
        library.read_with(&cx, |library, _| {
            assert!(picture.upgrade().is_some());
            assert!(matches!(library.row(library.shown[0]), Some(Row { preview: Preview::Ready(..), .. })));
        });
    });
}

/// Rows keep their words, so another language has to write them anew.
#[test]
fn rows_follow_the_language_and_keep_their_pictures() {
    in_app(async |dir, cx| {
        let library = loaded(one_family(dir.path(), "127.0.0.1:9", 4), &cx).await;
        cx.update(|cx| {
            library.update(cx, |library, cx| {
                let picture = library.show_first(cx);
                let first = library.shown[0];
                let row = library.rows.iter_mut().find(|row| row.family == first).unwrap();
                let about = std::mem::replace(&mut row.about, "النمط: 1".into());
                library.speak(library.lang, cx);
                assert_ne!(library.row(first).unwrap().about, about, "the same language changes nothing");
                library.lang = mandara_i18n::Lang::Ar;
                library.speak(mandara_i18n::language(), cx);
                assert_eq!(library.row(first).unwrap().about, about);
                assert!(picture.upgrade().is_some());
            });
        });
    });
}

/// A server that answers everything with `body`, a piece at a time.
pub(super) fn slow_server(body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let body = Arc::new(body);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, body) = (stream.unwrap(), body.clone());
            std::thread::spawn(move || {
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while request.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", body.len());
                for piece in body.chunks(PIECE) {
                    std::thread::sleep(PIECE_PAUSE);
                    // Whoever asked may have stopped listening.
                    if stream.write_all(piece).is_err() {
                        break;
                    }
                }
            });
        }
    });
    host
}

/// A real font, and its hash.
const FONT: &[u8] = include_bytes!("../../../../../vendor/gpui_wgpu/test_data/NotoSansDevanagari-Regular.ttf");

fn font_hash() -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(FONT).iter().map(|b| format!("{b:02x}")).collect()
}

/// Leaves the library as another tab does.
async fn leave(library: Entity<FontLibrary>, cx: &AsyncApp) -> Kept {
    let kept = library.read_with(cx, |library, cx| library.kept(cx));
    let weak = library.downgrade();
    cx.update(|_| drop(library));
    until(cx, "the page to go", |_| weak.upgrade().is_none()).await;
    kept
}

fn notes(cx: &AsyncApp) -> Vec<(bool, String)> {
    cx.update(|cx| installs::notes(cx).iter().map(|note| (note.ok, note.text.to_string())).collect())
}

/// The file chooser is a window of its own: Studio may show anything else
/// by the time it is answered.
#[test]
fn files_picked_after_the_page_went_are_installed() {
    in_app(async |dir, cx| {
        let env = one_family(dir.path(), "127.0.0.1:9", 4);
        let file = dir.path().join("Mine.ttf");
        std::fs::write(&file, FONT).unwrap();
        let ask = |cx: &AsyncApp| {
            let (answer, picked) = async_channel::bounded::<Result<Vec<PathBuf>, String>>(1);
            let env = env.clone();
            cx.update(|cx| installs::pick(env, move || picked.recv_blocking().unwrap(), cx));
            answer
        };
        let library = loaded(env.clone(), &cx).await;
        let answer = ask(&cx);
        leave(library, &cx).await;
        answer.try_send(Ok(vec![file.clone()])).unwrap();
        until(&cx, "the fonts to be installed", |cx| !installs::notes(cx).is_empty()).await;
        assert_eq!(notes(&cx), [(true, "Installed from your files: 1 family".into())]);
        assert_eq!(env.store.installed().len(), 1);
        // Closed again, and one that couldn't be shown.
        ask(&cx).try_send(Ok(Vec::new())).unwrap();
        ask(&cx).try_send(Err("no portal".into())).unwrap();
        until(&cx, "the error", |cx| installs::notes(cx).len() == 2).await;
        assert_eq!(notes(&cx)[1], (false, "no portal".into()));
        // Switched off meanwhile: nothing is installed any more.
        let answer = ask(&cx);
        cx.update(stop);
        answer.try_send(Ok(vec![file])).unwrap();
        cx.background_executor().timer(Duration::from_millis(100)).await;
        assert!(cx.update(|cx| installs::notes(cx).is_empty() && !installs::summary(cx).active()));
    });
}

#[test]
fn rows_on_screen_are_looked_at_again_once_online() {
    in_app(async |dir, cx| {
        let library = loaded(one_family(dir.path(), "127.0.0.1:9", 4), &cx).await;
        cx.update(|cx| {
            library.update(cx, |library, cx| {
                let family = library.shown[0];
                let row = library.make_row(family, cx).unwrap();
                assert!(matches!(row.preview, Preview::None(None)), "nothing is drawn before one agrees");
                library.rows.push(row);
                library.visible = 0..1;
                library.set_online(true, cx);
                // Drawing the same few rows has to ask for their pictures.
                assert_ne!(library.visible, 0..1);
                assert!(matches!(library.make_row(family, cx).unwrap().preview, Preview::Wanted));
            });
        });
    });
}

/// Another tab, page or a hidden window takes nothing back.
#[test]
fn what_was_stopped_and_typed_waits_for_ones_return() {
    in_app(async |dir, cx| {
        let env = one_family(dir.path(), "127.0.0.1:9", 4);
        cx.update(|cx| mandara_ui::state::update_config(cx, |c| c.font_library.online = true));
        let kept = Kept::typed("https://fonts.example/index.json");
        let come = |env: &Env, kept: Kept, cx: &AsyncApp| cx.update(|cx| cx.new(|cx| FontLibrary::new(env.clone(), kept, cx)));
        // Left before and after the lists were read.
        let library = come(&env, kept.clone(), &cx);
        assert_eq!(leave(library, &cx).await, kept);
        let library = come(&env, kept.clone(), &cx);
        let weak = library.downgrade();
        until(&cx, "the lists", move |cx| weak.upgrade().is_some_and(|l| !l.read(cx).loading)).await;
        library.read_with(&cx, |library, cx| {
            assert_eq!(library.state, State::Missing);
            assert!(library.fetching.is_none(), "a stopped fetch stays stopped");
            assert!(library.pane == Pane::Sources && library.address.as_ref().unwrap().read(cx).value == kept.address);
        });
        assert_eq!(leave(library, &cx).await, kept);
        // Added meanwhile: it doesn't wait to be.
        let env = Env { added: vec![kept.address.clone()], ..env };
        let library = come(&env, kept, &cx);
        assert!(leave(library, &cx).await.address.is_empty());
    });
}

/// The index of a source called My Foundry.
fn foundry() -> String {
    let commit = "a".repeat(40);
    format!(
        r#"{{"schema":1,"version":"1","source":"mine","commit":"{commit}","repo":"","ref":"{commit}","languages":[],"source_info":{{"id":"mine","name":"My Foundry","homepage":"","file_urls":["https://fonts.example/{{path}}"]}},"scripts":[],"samples":{{}},
        "families":[{{"family":"Extra","designer":"","categories":["SERIF"],"languages":[],"scripts":[],"license":"OFL","files":[{{"path":"x/Extra.ttf","size":4,"sha256":"{}","style":"normal","weight":400,"axes":[]}}]}}]}}"#,
        "0".repeat(64)
    )
}

/// A source is added whether its page stays or not, and stops when asked.
#[test]
fn adding_a_source_outlives_the_page() {
    let index = foundry();
    in_app(async move |dir, cx| {
        let env = one_family(dir.path(), "127.0.0.1:9", 4);
        let sources = |cx: &AsyncApp| cx.update(|cx| mandara_ui::state::config(cx).read(cx).get().font_library.sources.clone());
        let add = |address: &str, cx: &AsyncApp| cx.update(|cx| installs::add_source(env.clone(), address.into(), cx));
        let address = format!("http://{}/index.json", slow_server(index.clone().into_bytes()));
        let library = loaded(env.clone(), &cx).await;
        add(&address, &cx);
        leave(library, &cx).await;
        until(&cx, "the source", |cx| !installs::adding(cx)).await;
        assert_eq!(sources(&cx), std::slice::from_ref(&address));
        assert_eq!(notes(&cx), [(true, "Added My Foundry".into())]);
        // Not an index.
        let bad = format!("http://{}/index.json", slow_server(b"{}".to_vec()));
        add(&bad, &cx);
        until(&cx, "the answer", |cx| !installs::adding(cx)).await;
        assert!(notes(&cx).last().is_some_and(|(ok, text)| !ok && text.starts_with(&bad)), "{:?}", notes(&cx));
        // Stopped by hand.
        let other = format!("http://{}/index.json", slow_server(index.into_bytes()));
        add(&other, &cx);
        cx.update(installs::stop_adding);
        cx.background_executor().timer(PIECE_PAUSE * 3).await;
        assert_eq!(sources(&cx), [address]);
        assert!(!Env { added: vec![other.clone()], ..env.clone() }.sources().added_file(&other).exists());
    });
}

/// A request that was stopped can end long after the same address was added
/// again; it leaves that one's list alone.
#[test]
fn a_stopped_source_leaves_the_one_added_after_it() {
    let index = foundry();
    // Holds the first request back until it is told to answer; hears when
    // that one's connection was closed.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/index.json", listener.local_addr().unwrap());
    let (go, held) = std::sync::mpsc::channel::<()>();
    let (asked, first_asked) = async_channel::unbounded();
    let (gone, first_gone) = async_channel::unbounded();
    std::thread::spawn(move || {
        let answer = move |stream: &mut std::net::TcpStream| {
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{index}", index.len());
        };
        let request = |stream: &std::net::TcpStream| {
            let (mut request, mut line) = (BufReader::new(stream.try_clone().unwrap()), String::new());
            while request.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
        };
        let (mut first, _) = listener.accept().unwrap();
        request(&first);
        asked.try_send(()).unwrap();
        let (mut second, _) = listener.accept().unwrap();
        request(&second);
        answer(&mut second);
        drop(second);
        held.recv().unwrap();
        answer(&mut first);
        let _ = first.shutdown(std::net::Shutdown::Write);
        let _ = std::io::copy(&mut first, &mut std::io::sink());
        gone.try_send(()).unwrap();
    });
    in_app(async move |dir, cx| {
        let env = one_family(dir.path(), "127.0.0.1:9", 4);
        let add = |cx: &AsyncApp| cx.update(|cx| installs::add_source(env.clone(), address.clone(), cx));
        add(&cx);
        first_asked.recv().await.unwrap();
        cx.update(installs::stop_adding);
        add(&cx);
        until(&cx, "the second one", |cx| !installs::adding(cx)).await;
        assert_eq!(cx.update(|cx| mandara_ui::state::config(cx).read(cx).get().font_library.sources.clone()), std::slice::from_ref(&address));
        let file = env.sources().added_file(&address);
        assert!(file.exists());
        go.send(()).unwrap();
        first_gone.recv().await.unwrap();
        cx.background_executor().timer(PIECE_PAUSE * 3).await;
        assert!(file.exists(), "the stopped request deleted the list");
    });
}

/// Closing Studio in the middle of a batch: fonts being worked on end, the
/// shell hears of them, and the next Studio offers the others.
#[test]
fn a_closed_studio_ends_its_fonts_and_notes_the_rest() {
    in_app(async |dir, cx| {
        let names = ["One", "Two", "Three", "Four", "Five"];
        let env = families(dir.path(), &slow_server(FONT.to_vec()), &names, FONT.len(), &font_hash());
        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        let library = loaded(env.clone(), &cx).await;
        cx.update(|cx| {
            let told = told.clone();
            cx.set_global(crate::perf::ShellIpc(Arc::new(move |words| {
                // The shell takes its time.
                std::thread::sleep(PIECE_PAUSE);
                told.lock().unwrap().push(words);
                Ok(())
            })));
            library.update(cx, |library, cx| {
                let all = library.shown.clone();
                library.start(&all, &Work::Install, cx);
            });
        });
        until(&cx, "a download", |cx| installs::summary(cx).running > 0).await;
        leave(library, &cx).await;
        let closed = Rc::new(Cell::new(false));
        cx.update(|cx| {
            let closed = closed.clone();
            installs::close(move |_| closed.set(true), cx);
        });
        assert!(!closed.get());
        until(&cx, "Studio to close", |_| closed.get()).await;
        let done = env.store.installed().len();
        assert!((1..names.len()).contains(&done), "{done} installed");
        let left = names.len() - done;
        let told = told.lock().unwrap().clone();
        assert_eq!(told[0], ["fonts", "reload"]);
        assert_eq!(told.last().unwrap()[..3], ["notifications", "send", &format!("Fonts left to do: {left}")]);

        // The next Studio.
        cx.update(|cx| {
            stop(cx);
            cx.set_global(installs::Installs::default());
        });
        let library = loaded(env.clone(), &cx).await;
        until(&cx, "what was left", |cx| installs::summary(cx).failed == left).await;
        cx.update(|cx| installs::retry(&env, None, cx));
        until(&cx, "the rest", |cx| installs::summary(cx) == Default::default()).await;
        assert_eq!(env.store.installed().len(), names.len());
        // The note goes off the window's thread, after the last font.
        until(&cx, "the note of the rest to go", |_| !env.left.exists()).await;
        // Opened again before it ended: what was taken off goes on.
        let more = families(dir.path(), "127.0.0.1:9", &["Six"], 4, &font_hash());
        let six = Left { key: Key { source: "google".into(), family: "Six".into() }, work: Work::Install, bytes: 4 };
        cx.update(|cx| {
            mandara_services::font_library::left::save(&more.left, std::slice::from_ref(&six));
            installs::go_on(&more, vec![six.clone()], cx);
            assert!(installs::state(&six.key, cx).is_some());
        });
        until(&cx, "the note to go", |_| !more.left.exists()).await;
        until(&cx, "the last one to fail", |cx| installs::summary(cx).failed == 1).await;
        cx.update(installs::dismiss);
        // With nothing to end, it closes at once.
        leave(library, &cx).await;
        until(&cx, "the shell to be told", |cx| {
            let closed = Rc::new(Cell::new(false));
            let at_once = closed.clone();
            installs::close(move |_| at_once.set(true), cx);
            closed.get()
        })
        .await;
    });
}

/// The queue tells of bytes a few times a second, however fast they come.
#[test]
fn a_download_tells_the_page_a_few_times_a_second() {
    in_app(async |dir, cx| {
        let library = loaded(one_family(dir.path(), &slow_server(vec![0; PIECES * PIECE]), PIECES * PIECE), &cx).await;
        let told = Rc::new(Cell::new(0));
        let started = Instant::now();
        let watching = cx.update(|cx| {
            library.update(cx, |library, cx| library.start(&[library.shown[0]], &Work::Install, cx));
            let told = told.clone();
            cx.observe(&library.read(cx).views.bar.clone(), move |_, _| told.set(told.get() + 1))
        });
        // It fails its check at the end, which counts as done here.
        until(&cx, "the download", |cx| installs::summary(cx).failed == 1).await;
        let ticks = (started.elapsed().as_millis() / PROGRESS_EVERY.as_millis()) as usize;
        // Twice at the start; started, finished and idle after it.
        assert!((3..=ticks + 5).contains(&told.get()), "the bar was drawn {} times in {ticks} ticks", told.get());
        drop(watching);
        cx.update(stop);
    });
}

/// What was left is noted off the window's thread, the newest last.
#[test]
fn the_newest_note_of_what_was_left_stays() {
    in_app(async |dir, cx| {
        let file = dir.path().join("left.json");
        let left = |n: usize| Left { key: Key { source: "s".into(), family: format!("F{n}") }, work: Work::Install, bytes: 0 };
        let notes: Vec<_> = cx.update(|cx| (0..40).map(|n| installs::note_left(file.clone(), vec![left(n)], cx)).collect());
        for note in notes {
            note.recv().await.unwrap();
        }
        let env = Env { left: file.clone(), ..one_family(dir.path(), "127.0.0.1:9", 4) };
        assert_eq!(mandara_services::font_library::left::load(&file, &env.store), [left(39)]);
        cx.update(|cx| installs::note_left(file.clone(), Vec::new(), cx)).recv().await.unwrap();
        assert!(!file.exists());
    });
}

/// The plugin goes off just as a font is done: the running shell still
/// takes it into use.
#[test]
fn a_font_done_just_before_the_end_reaches_the_shell() {
    in_app(async |dir, cx| {
        let env = one_family(dir.path(), "127.0.0.1:9", 4);
        let file = dir.path().join("Mine.ttf");
        std::fs::write(&file, FONT).unwrap();
        let (told, asked) = async_channel::unbounded();
        cx.update(|cx| {
            cx.set_global(crate::perf::ShellIpc(Arc::new(move |words| {
                let _ = told.try_send(words);
                Ok(())
            })));
            installs::add(&env, [(Key::import(std::slice::from_ref(&file)), Work::Import(vec![file]), 0)], cx);
            // The window's thread sees none of it before it is off.
            let start = Instant::now();
            while env.store.installed().is_empty() {
                assert!(start.elapsed() < PATIENCE);
                std::thread::sleep(Duration::from_millis(1));
            }
            stop(cx);
        });
        until(&cx, "the shell to be told", |_| !asked.is_empty()).await;
        assert_eq!(asked.try_recv().unwrap(), ["fonts", "reload"]);
    });
}
