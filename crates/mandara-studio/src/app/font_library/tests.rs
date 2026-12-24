use std::cell::Cell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, AsyncApp, Context, Entity, RenderImage};
use mandara_services::font_library::catalog::{Builder, Category, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::net::{Hosts, Net};
use mandara_services::font_library::queue::PROGRESS_EVERY;
use mandara_services::font_library::store::{FROM_FILES, Installed, InstalledFile, Store};
use mandara_services::font_library::view::Filter;
use mandara_services::font_library::{Env, FamilyRef, Key, Sort, State, Work};

use super::{Asked, Confirm, FontLibrary, Kept, Preview, Removal, Row, installs, read, same_receipts, stop};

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
        let folder = store.root().join(&receipt.family);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(".mandara-font.json"), serde_json::to_vec(&receipt).unwrap()).unwrap();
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
    let kept = Kept { asked: asked("nas"), selected: vec![key("Amiri"), key("Cairo")], open: Some(key("Cairo")), top: 40 };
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

/// The preview threads of this process.
#[cfg(target_os = "linux")]
pub(in crate::app) fn preview_threads() -> usize {
    // The kernel keeps 15 letters of a thread's name.
    std::fs::read_dir("/proc/self/task").unwrap().flatten().filter(|task| std::fs::read_to_string(task.path().join("comm")).is_ok_and(|name| name.trim() == "mandara-font-pr")).count()
}

/// A library of one family, whose file `host` serves.
pub(in crate::app) fn one_family(dir: &std::path::Path, host: &str, size: usize) -> Env {
    let mut builder = Builder::default();
    let file = FontFile { path: "ofl/slow/Slow-Regular.ttf".into(), size: size as u64, sha256: "0".repeat(64), weight: 400, ..FontFile::default() };
    let detail = Detail { family: "Slow".into(), files: vec![file], ..Detail::default() };
    builder.push(&Entry { detail, categories: vec![Category::Sans], scripts: Vec::new() }).unwrap();
    let meta = SourceMeta { id: "google/fonts".into(), name: "Google Fonts".into(), curated: true, repo: "google/fonts".into(), rev: "0".repeat(40), fetched_at: u64::MAX, ..SourceMeta::default() };
    std::fs::write(dir.join("google-fonts.cat"), builder.finish(&meta).unwrap()).unwrap();
    let hosts = Hosts { files: vec![format!("http://{host}/{{path}}")], latest: String::new(), css: format!("http://{host}/css"), subsets: format!("http://{host}/"), https_only: false };
    Env { store: Store::at(dir.join("fonts")), catalogs: dir.into(), added: Vec::new(), net: Net::new(hosts) }
}

pub(in crate::app) async fn loaded(env: Env, cx: &AsyncApp) -> Entity<FontLibrary> {
    let library = cx.update(|cx| cx.new(|cx| FontLibrary::new(env, Kept::default(), cx)));
    let weak = library.downgrade();
    until(cx, "the lists to be read", move |cx| weak.upgrade().is_some_and(|l| !l.read(cx).loading)).await;
    library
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

/// A server that hands out one file a piece at a time.
fn slow_server() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        while request.read_line(&mut line).unwrap() > 2 {
            line.clear();
        }
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", PIECES * PIECE);
        for _ in 0..PIECES {
            std::thread::sleep(PIECE_PAUSE);
            // Whoever asked may have stopped listening.
            if stream.write_all(&[0; PIECE]).is_err() {
                break;
            }
        }
    });
    host
}

/// A download draws the bar a few times a second and the list only for a
/// row on screen, whatever arrives.
#[test]
fn a_download_redraws_the_bar_and_only_rows_on_screen() {
    in_app(async |dir, cx| {
        for on_screen in [false, true] {
            let library = loaded(one_family(dir.path(), &slow_server(), PIECES * PIECE), &cx).await;
            let drawn = Rc::new(Cell::new([0_usize; 3]));
            let started = Instant::now();
            let watching = cx.update(|cx| {
                library.update(cx, |library, cx| {
                    if on_screen {
                        let _ = library.show_first(cx);
                    }
                    let family = library.shown[0];
                    library.start(&[family], &Work::Install, cx);
                });
                let (list, bar) = library.read_with(cx, |l, _| (l.list.clone(), l.status.clone()));
                let count = |at: usize| {
                    let drawn = drawn.clone();
                    move || {
                        let mut now = drawn.get();
                        now[at] += 1;
                        drawn.set(now);
                    }
                };
                let (list_drawn, bar_drawn, page_drawn) = (count(0), count(1), count(2));
                [cx.observe(&list, move |_, _| list_drawn()), cx.observe(&bar, move |_, _| bar_drawn()), cx.observe(&library, move |_, _| page_drawn())]
            });
            // It fails its check at the end, which counts as done here.
            until(&cx, "the download", |cx| installs::summary(cx).failed == 1).await;
            let [list, bar, page] = drawn.get();
            let ticks = (started.elapsed().as_millis() / PROGRESS_EVERY.as_millis()) as usize;
            // Asked for once at the start; started, finished and idle after it.
            assert!((3..=ticks + 4).contains(&bar), "the bar was drawn {bar} times in {ticks} ticks");
            assert!(page <= 2, "the page was drawn {page} times");
            if on_screen {
                assert!((3..=ticks + 4).contains(&list), "the list was drawn {list} times in {ticks} ticks");
            } else {
                assert!(list <= 2, "the list was drawn {list} times for a row out of sight");
            }
            drop(watching);
            cx.update(stop);
        }
    });
}
