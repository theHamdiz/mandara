use std::path::PathBuf;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::catalog::{Builder, Catalog, Category, Detail, Entry, FontFile, SourceMeta};
use super::fixture::{Server, font, oblique_font, sha256, variable_font};
use super::import::import;
use super::index::{self, Rules, any_repo};
use super::net::{Expect, Pace, address};
use super::preview::{Drawn, Look, Origin, Previews, Want};
use super::queue::{Env, Event, Halt, JobState, Key, MAX_JOBS, Outcome, Queue, Work};
use super::source::{Sources, State, check_address};
use super::store::{FROM_FILES, Installed, InstalledFile, Store, file_name};
use super::verify;
use super::view::{FamilyRef, FamilySet, Filter, Library, Sort};

static RUNNING: AtomicBool = AtomicBool::new(false);
const TIMEOUT: Duration = Duration::from_secs(20);

fn entry(name: &str, designer: &str, category: Category, scripts: &[&[u8; 4]], sizes: &[u64]) -> Entry {
    let files = sizes.iter().enumerate().map(|(i, size)| FontFile { path: format!("ofl/{i}.ttf"), size: *size, sha256: "0".repeat(64), weight: 400 + 100 * i as u16, ..FontFile::default() }).collect();
    Entry { detail: Detail { family: name.into(), designer: designer.into(), files, ..Detail::default() }, categories: vec![category], scripts: scripts.iter().map(|s| **s).collect() }
}

fn catalog(id: &str, entries: &[Entry]) -> Catalog {
    let mut builder = Builder::default();
    builder.describe_script(*b"Latn", "Latin", "Whereas recognition");
    builder.describe_script(*b"Arab", "Arabic", "لما كان الاعتراف");
    for e in entries {
        assert!(builder.push(e).unwrap());
    }
    Catalog::from_bytes(&builder.finish(&SourceMeta { id: id.into(), name: id.into(), ..SourceMeta::default() }).unwrap()).unwrap()
}

fn sample_library() -> Library {
    Library::new(vec![
        catalog(
            "one",
            &[
                entry("Open Sans", "Steve Matteson", Category::Sans, &[b"Latn", b"Cyrl"], &[300, 200]),
                entry("Amiri", "Khaled Hosny", Category::Serif, &[b"Arab", b"Latn"], &[900]),
                entry("abeezee", "Anja Meiners", Category::Sans, &[b"Latn"], &[50]),
            ],
        ),
        catalog("two", &[entry("Noto Kufi", "Google", Category::Display, &[b"Arab"], &[10, 10, 10])]),
    ])
}

fn names(library: &Library, found: &[FamilyRef]) -> Vec<String> {
    found.iter().map(|f| library.family(*f).unwrap().name.to_owned()).collect()
}

#[test]
fn a_catalogue_keeps_every_field_and_sorts_by_name() {
    let library = sample_library();
    let c = &library.catalogs()[0];
    assert_eq!(c.len(), 3);
    assert_eq!((0..3).map(|i| c.family(i).unwrap().name).collect::<Vec<_>>(), ["abeezee", "Amiri", "Open Sans"]);
    let open = c.family(2).unwrap();
    assert_eq!((open.designer, open.files, open.size, open.weight, open.variable(), open.italic()), ("Steve Matteson", 2, 500, 400, false, false));
    assert!(open.is(Category::Sans) && !open.is(Category::Serif));
    assert_eq!(c.detail(2).unwrap().files[1].path, "ofl/1.ttf");
    assert_eq!(c.find("OPEN SANS"), Some(2));
    assert_eq!(c.find("Open"), None);
    assert_eq!((c.files(), c.meta().id.as_str()), (4, "one"));
    assert!(c.family(3).is_none() && c.detail(3).is_err());
}

#[test]
fn a_damaged_catalogue_is_refused_not_read() {
    let mut builder = Builder::default();
    builder.push(&entry("A", "B", Category::Sans, &[b"Latn"], &[1])).unwrap();
    let good = builder.finish(&SourceMeta::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.cat");
    for at in [0, 9, 41, 60, 100] {
        let mut bad = good.clone();
        bad[at] ^= 0x55;
        std::fs::write(&path, &bad).unwrap();
        assert!(Catalog::open(&path).is_err() && Catalog::from_bytes(&bad).is_err(), "byte {at}");
    }
    for len in 0..good.len().min(200) {
        std::fs::write(&path, &good[..len]).unwrap();
        // A cut in the details is only seen when they are read.
        if let Ok(c) = Catalog::open(&path) {
            assert!(c.detail(0).is_err());
        }
    }
    std::fs::write(&path, &good).unwrap();
    assert_eq!(Catalog::open(&path).unwrap().detail(0).unwrap().family, "A");
}

#[test]
fn search_filters_and_sorting() {
    let library = sample_library();
    let mut out = Vec::new();
    let mut find = |filter: Filter<'_>, sort| {
        library.select(&filter, sort, &mut out);
        names(&library, &out)
    };
    let all = Filter::default();
    assert_eq!(find(all, Sort::Name), ["abeezee", "Amiri", "Noto Kufi", "Open Sans"]);
    assert_eq!(find(all, Sort::Styles), ["Noto Kufi", "Open Sans", "abeezee", "Amiri"]);
    assert_eq!(find(all, Sort::Size), ["Noto Kufi", "abeezee", "Open Sans", "Amiri"]);
    for (text, want) in [("opensans", vec!["Open Sans"]), ("  SANS open ", vec!["Open Sans"]), ("hosny", vec!["Amiri"]), ("zzz", vec![])] {
        assert_eq!(find(Filter { text, ..all }, Sort::Name), want, "{text}");
    }
    // The name that starts with what was typed comes first.
    assert_eq!(find(Filter { text: "o", ..all }, Sort::Name)[0], "Open Sans");
    assert_eq!(find(Filter { script: Some(*b"Arab"), ..all }, Sort::Name), ["Amiri", "Noto Kufi"]);
    assert_eq!(find(Filter { script: Some(*b"Cyrl"), ..all }, Sort::Name), ["Open Sans"]);
    assert_eq!(find(Filter { category: Some(Category::Sans), ..all }, Sort::Name), ["abeezee", "Open Sans"]);
    assert!(find(Filter { variable: true, ..all }, Sort::Name).is_empty());
    let mut installed = FamilySet::for_library(&library);
    let kufi = library.find("noto kufi").unwrap();
    assert!(installed.set(kufi, true) && !installed.set(kufi, true));
    assert_eq!(find(Filter { only: Some(&installed), ..all }, Sort::Name), ["Noto Kufi"]);
    assert_eq!(installed.iter().collect::<Vec<_>>(), [kufi]);
    assert!(installed.set(kufi, false) && installed.is_empty());
    let scripts = library.scripts();
    assert_eq!(scripts[0], (*b"Latn", "Latin".into(), 3));
    assert_eq!(scripts[1], (*b"Arab", "Arabic".into(), 2));
}

#[test]
fn previews_spell_the_name_or_a_sample_the_font_can_draw() {
    let library = sample_library();
    let at = |name: &str| library.find(name).unwrap();
    // It has Latin letters too, but Arabic is what it was drawn for.
    assert_eq!(library.sample(at("Amiri"), None), Some("لما كان الاعتراف"));
    assert_eq!(library.sample(at("Amiri"), Some(*b"Latn")), Some("Amiri"));
    assert_eq!(library.sample(at("Amiri"), Some(*b"Arab")), Some("لما كان الاعتراف"));
    assert_eq!(library.sample(at("Noto Kufi"), None), Some("لما كان الاعتراف"));
    assert_eq!(library.sample(at("Open Sans"), Some(*b"Arab")), Some("Open Sans"));
}

/// An index in the published format.
fn index_json(families: &str) -> String {
    format!(
        r#"{{"schema":1,"version":"1.2","source":"google/fonts","commit":"{c}","repo":"google/fonts","ref":"{c}","languages":[],
        "source_info":{{"id":"google/fonts","name":"Google Fonts","homepage":"https://fonts.google.com","file_urls":["https://evil.example/{{path}}"]}},
        "scripts":[{{"id":"Latn","name":"Latin"}}],"samples":{{"Latn":{{"text":"Whereas recognition of the inherent dignity"}}}},"families":[{families}]}}"#,
        c = "a".repeat(40)
    )
}

fn family_json(name: &str, path: &str, bytes: &[u8]) -> String {
    format!(r#"{{"family":"{name}","designer":"Someone","categories":["SERIF"],"languages":[1,2],"scripts":["Latn"],"license":"OFL","files":[{{"path":"{path}","size":{},"sha256":"{}","style":"normal","weight":400,"axes":[]}}]}}"#, bytes.len(), sha256(bytes))
}

#[test]
fn an_index_is_read_and_its_malformed_families_left_out() {
    let ok = family_json("Good", "ofl/good/Good.ttf", b"x");
    let bad = [
        family_json("Up", "../../etc/passwd.ttf", b"x"),
        family_json("Root", "/etc/x.ttf", b"x"),
        family_json("Script", "ofl/run.sh", b"x"),
        family_json("Empty", "ofl/a.ttf", b""),
        family_json("Hash", "ofl/a.ttf", b"x").replace(&sha256(b"x"), "zz"),
        family_json("Repo", "ofl/a.ttf", b"x").replacen('{', r#"{"repo":"evil/fonts","#, 1),
        family_json("", "ofl/a.ttf", b"x"),
    ];
    let json = index_json(&format!("{ok},{}", bad.join(",")));
    let rules = Rules { repo: |r| r == "google/fonts" };
    let parsed = index::read(json.as_bytes(), rules, Builder::default()).unwrap();
    assert_eq!((parsed.builder.len(), parsed.skipped), (1, bad.len()));
    let c = Catalog::from_bytes(&parsed.builder.finish(&parsed.meta).unwrap()).unwrap();
    assert_eq!(c.detail(0).unwrap().languages, 2);
    assert_eq!(c.script(0).unwrap().1, "Latin");
    // Cut at a word.
    assert_eq!(c.script(0).unwrap().2, "Whereas recognition of the");
    for junk in ["", "[]", "{}", "{\"families\":[]}", "{\"families\":[1]}", &json[..json.len() / 2]] {
        assert!(index::read(junk.as_bytes(), rules, Builder::default()).is_err(), "{junk}");
    }
}

#[test]
fn addresses_are_encoded_and_added_ones_checked() {
    assert_eq!(address("https://h/{repo}@{ref}/{path}", "a/b", "v1", "x/Font[wght] é.ttf"), "https://h/a/b@v1/x/Font%5Bwght%5D%20%C3%A9.ttf");
    assert_eq!(check_address(" https://example.org/index.json ").unwrap(), "https://example.org/index.json");
    for bad in ["http://example.org/x", "file:///etc/passwd", "nonsense", "https://user:pw@example.org/x", "https://", ""] {
        assert!(check_address(bad).is_err(), "{bad}");
    }
    assert!(any_repo("a/b.c") && !any_repo("a") && !any_repo("a/b/c") && !any_repo("../b"));
}

#[test]
fn file_names_are_made_safe() {
    for (name, want) in [("a/b/Font[wght].ttf", "Font[wght].ttf"), ("..\\..\\x.ttf", "x.ttf"), ("../../.hidden.otf", "hidden.otf"), ("a\nb\0.ttf", "a_b_.ttf"), ("", "font"), ("خط.ttf", "خط.ttf")] {
        assert_eq!(file_name(name), want);
    }
    assert!(file_name(&format!("{}.ttf", "é".repeat(400))).len() < 130);
}

#[test]
fn only_real_fonts_pass_the_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ttf");
    let good = font("Test Face", 700, true);
    std::fs::write(&path, &good).unwrap();
    assert_eq!(verify::faces(&path).unwrap(), [verify::Face { family: "Test Face".into(), weight: 700, width: 5, style: fontdb::Style::Italic, variable: false }]);
    for bad in [&b""[..], b"hello", b"<!DOCTYPE html><html></html>", &good[..good.len() / 2], &good[..40], b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff"] {
        std::fs::write(&path, bad).unwrap();
        assert!(verify::faces(&path).is_err());
    }
    // Every single damaged byte: refused or read, never a panic.
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0xff;
        std::fs::write(&path, bad).unwrap();
        let _ = verify::faces(&path);
    }
}

fn install_bytes(store: &Store, source: &str, family: &str, files: &[(&str, Vec<u8>)]) -> Installed {
    let mut staged = store.stage(Installed { family: family.into(), source: source.into(), source_name: "Test".into(), ..Installed::default() }).unwrap();
    for (name, bytes) in files {
        let (to, name) = staged.slot(name);
        std::fs::write(&to, bytes).unwrap();
        staged.add(InstalledFile { name, size: bytes.len() as u64, sha256: sha256(bytes), license: false });
    }
    staged.name(family);
    store.commit(staged, false).unwrap()
}

#[test]
fn only_what_was_installed_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let one = install_bytes(&store, "s", "Same Name", &[("a.ttf", font("Same Name", 400, false)), ("b.ttf", font("Same Name", 700, false))]);
    let two = install_bytes(&store, "t", "Same Name", &[("a.ttf", font("Same Name", 400, false))]);
    assert_ne!(one.folder, two.folder);
    assert_eq!(store.installed().len(), 2);
    let folder = store.root().join(&one.folder);
    // The person changes one file and adds another.
    std::fs::write(folder.join("b.ttf"), b"mine now").unwrap();
    std::fs::write(folder.join("notes.txt"), b"mine").unwrap();
    let removed = store.remove("s", "same name").unwrap();
    assert_eq!(removed.kept.len(), 2);
    assert!(!folder.join("a.ttf").exists() && folder.join("b.ttf").exists() && folder.join("notes.txt").exists());
    assert_eq!(store.installed().iter().map(|i| i.source.as_str()).collect::<Vec<_>>(), ["t"]);
    // Gone already: nothing left to do, and the other source's stays.
    let again = store.remove("s", "Same Name").unwrap();
    assert!(again.names.is_empty() && again.kept.is_empty());
    store.remove("t", "Same Name").unwrap();
    assert!(!store.root().join(&two.folder).exists());
}

#[test]
fn a_receipt_cannot_reach_outside_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let outside = dir.path().join("precious.ttf");
    std::fs::write(&outside, b"precious").unwrap();
    let installed = install_bytes(&store, "s", "A", &[("a.ttf", b"font".to_vec())]);
    let receipt = store.root().join(&installed.folder).join(".mandara-font.json");
    let text = std::fs::read_to_string(&receipt).unwrap().replace("a.ttf", "../../precious.ttf").replace(&sha256(b"font"), &sha256(b"precious")).replace("\"size\": 4", "\"size\": 8");
    std::fs::write(&receipt, text).unwrap();
    store.remove("s", "A").unwrap();
    assert!(outside.exists());
    // A family folder that is a link isn't followed either.
    std::os::unix::fs::symlink(dir.path(), store.root().join("linked")).unwrap();
    assert!(store.installed().is_empty());
}

#[test]
fn a_new_copy_replaces_the_old_under_a_new_path() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let old = install_bytes(&store, "s", "A", &[("a.ttf", b"one".to_vec())]);
    let new = install_bytes(&store, "s", "A", &[("a.ttf", b"two".to_vec())]);
    assert_ne!(old.folder, new.folder);
    assert_eq!(store.installed(), std::slice::from_ref(&new));
    assert_eq!(store.font_files(), [store.root().join(new.folder).join("a.ttf")]);
    // Nothing is left in staging.
    assert_eq!(std::fs::read_dir(store.root().join(".staging")).unwrap().count(), 0);
}

fn write_zip(path: &std::path::Path, entries: &[(&str, &[u8], Option<u32>)]) {
    let mut out = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, bytes, mode) in entries {
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        if *mode == Some(0o120_777) {
            out.add_symlink(*name, String::from_utf8_lossy(bytes), options).unwrap();
        } else {
            out.start_file(*name, options).unwrap();
            std::io::Write::write_all(&mut out, bytes).unwrap();
        }
    }
    out.finish().unwrap();
}

#[test]
fn importing_sorts_fonts_into_families_and_refuses_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let (regular, bold, other) = (font("My Font", 400, false), font("My Font", 700, false), font("Other", 400, false));
    let archive = dir.path().join("fonts.zip");
    write_zip(
        &archive,
        &[
            ("static/A.ttf", &regular, None),
            ("other/A.ttf", &bold, None),
            ("copy/A-copy.ttf", &regular, None),
            ("../../../escape.ttf", &other, None),
            ("OFL.txt", b"licence text", None),
            ("link.ttf", b"/etc/passwd", Some(0o120_777)),
            ("broken.ttf", b"not a font", None),
            ("__MACOSX/._A.ttf", b"junk", None),
            ("readme.sh", b"rm -rf /", None),
        ],
    );
    let page = dir.path().join("page.ttf");
    std::fs::write(&page, b"<html>").unwrap();
    let report = import(&store, &[archive, page], &RUNNING).unwrap();
    assert_eq!(report.installed.iter().map(|i| i.family.as_str()).collect::<Vec<_>>(), ["My Font", "Other"]);
    let mut skipped: Vec<_> = report.skipped.iter().map(|s| s.0.as_str()).collect();
    skipped.sort_unstable();
    assert_eq!(skipped, ["broken.ttf", "link.ttf", "page.ttf"]);
    let mine = &report.installed[0];
    // Same name in two folders of the archive: both kept, the copy not.
    assert_eq!(mine.fonts().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["A.ttf", "A-2.ttf"]);
    assert!(mine.files.iter().any(|f| f.license && f.name == "OFL.txt"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3, "nothing escaped");
    // Another weight joins the family instead of replacing it.
    let italic = dir.path().join("I.ttf");
    std::fs::write(&italic, font("My Font", 400, true)).unwrap();
    let report = import(&store, &[italic], &RUNNING).unwrap();
    assert_eq!(report.installed[0].fonts().count(), 3);
    assert_eq!(store.installed().len(), 2);
    assert_eq!(store.find(FROM_FILES, "My Font").unwrap().source_name, "Your own files");
}

#[test]
fn an_archive_bomb_is_stopped_by_what_it_unpacks_to() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let archive = dir.path().join("bomb.zip");
    let huge = vec![0u8; index::MAX_FILE as usize + 1];
    write_zip(&archive, &[("huge.ttf", &huge, None)]);
    assert!(std::fs::metadata(&archive).unwrap().len() < 1 << 20);
    assert!(import(&store, &[archive], &RUNNING).unwrap_err().contains("too large"));
    // The one file asked for isn't named twice.
    let missing = import(&store, &[dir.path().join("gone.ttf")], &RUNNING).unwrap_err();
    assert!(!missing.is_empty() && !missing.contains("gone.ttf"), "{missing}");
    assert!(store.installed().is_empty());
    assert_eq!(std::fs::read_dir(store.root().join(".staging")).unwrap().count(), 0);
}

/// A server with Google's index at the newest revision, and its fonts.
fn library_server(families: &[&str]) -> Server {
    let server = Server::start();
    let mut listed = Vec::new();
    for name in families {
        let bytes = font(name, 400, false);
        let path = format!("ofl/{}/{name}.ttf", name.to_lowercase());
        listed.push(family_json(name, &path, &bytes));
        server.put(&address("/cdn/{repo}@{ref}/{path}", "google/fonts", &"a".repeat(40), &path), bytes);
    }
    let google = index_json(&listed.join(","));
    let noto = google.replace("google/fonts", "notofonts/noto").replace(r#""source":"notofonts/noto""#, r#""source":"notofonts""#).replace("\"family\":\"", "\"family\":\"Noto ");
    let commit = "b".repeat(40);
    let at = |path: &str| format!("/cdn/storytold/craft-font-index@{commit}/{path}");
    let list = [("google/fonts", "g.json", &google), ("notofonts", "n.json", &noto)].map(|(id, path, json)| {
        server.put(&at(path), json.as_bytes());
        format!(r#"{{"source":"{id}","gz_path":"{path}","gz_size":{},"gz_sha256":"{}"}}"#, json.len(), sha256(json.as_bytes()))
    });
    server.put(&at("sources.json"), format!(r#"{{"indexes":[{}]}}"#, list.join(",")));
    server.put("/latest/storytold/craft-font-index", commit);
    server
}

struct Setup {
    dir: tempfile::TempDir,
    server: Server,
    env: Env,
}

fn setup(families: &[&str]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let server = library_server(families);
    let env = Env { store: Store::at(dir.path().join("fonts")), catalogs: dir.path().join("cache"), added: Vec::new(), net: server.net(), left: dir.path().join("left.json") };
    assert_eq!(env.sources().fetch_default(&env.net, true, &RUNNING).unwrap(), families.len() * 2);
    Setup { dir, server, env }
}

fn run(env: Env, jobs: Vec<(Key, Work, u64)>) -> Vec<(std::sync::Arc<Key>, Outcome)> {
    super::queue::run(env, jobs, &Halt::default())
}

fn google(family: &str) -> Key {
    Key { source: "google/fonts".into(), family: family.into() }
}

#[test]
fn the_catalogue_is_fetched_checked_and_kept() {
    let s = setup(&["Alpha", "Beta"]);
    let library = s.env.sources().open();
    assert_eq!(s.env.sources().state(&library), State::Fresh);
    let meta = library.catalogs()[0].meta();
    assert!(meta.curated && meta.file_urls.is_empty() && meta.name == "Google Fonts");
    // The fonts' addresses are Mandara's, whatever the index says.
    let detail = library.detail(library.find("Alpha").unwrap()).unwrap();
    assert!(super::source::file_urls(&s.env.net, &meta, &detail, "x.ttf").iter().all(|u| u.starts_with("http://127.0.0.1")));
    // An index that isn't what the list promises is refused; the one
    // fetched before stays.
    s.server.put(&format!("/cdn/storytold/craft-font-index@{}/g.json", "b".repeat(40)), index_json(&family_json("Evil", "a.ttf", b"x")));
    assert!(s.env.sources().fetch_default(&s.env.net, true, &RUNNING).is_err());
    assert_eq!(s.env.sources().open().len(), library.len());
    assert_eq!(Sources { dir: &s.dir.path().join("none"), added: &[] }.state(&Library::default()), State::Missing);
}

#[test]
fn an_added_index_is_read_marked_and_forgotten() {
    let s = setup(&["Alpha"]);
    let bytes = font("Extra", 400, false);
    s.server.put("/files/x/Extra.ttf", bytes.clone());
    let json = index_json(&family_json("Extra", "x/Extra.ttf", &bytes)).replace("https://evil.example/{path}", &s.server.url("/files/{path}")).replace("Google Fonts", "My Foundry");
    s.server.put("/index.json", json);
    let address = s.server.url("/index.json");
    let env = Env { added: vec![address.clone()], ..s.env.clone() };
    assert_eq!(env.sources().fetch_added(&env.net, &address, &RUNNING).unwrap(), ("My Foundry".into(), 1));
    let library = env.sources().open();
    let meta = library.catalogs()[2].meta();
    assert!(!meta.curated && meta.id.starts_with("user:"));
    let out = run(env.clone(), vec![(Key { source: meta.id, family: "Extra".into() }, Work::Install, 0)]);
    assert!(matches!(&out[0].1, Outcome::Installed(i) if i.source_name == "My Foundry"), "{out:?}");
    env.sources().forget(&address);
    assert_eq!(env.sources().open().catalogs().len(), 2);
}

#[test]
fn any_number_of_fonts_install_and_go_again() {
    let families: Vec<String> = (0..40).map(|i| format!("Font {i}")).collect();
    let s = setup(&families.iter().map(String::as_str).collect::<Vec<_>>());
    let jobs = |work: Work| families.iter().map(|f| (google(f), work.clone(), 1000)).collect::<Vec<_>>();
    let out = run(s.env.clone(), jobs(Work::Install));
    assert!(out.iter().all(|(_, o)| matches!(o, Outcome::Installed(_))), "{out:?}");
    let installed = s.env.store.installed();
    assert_eq!(installed.len(), families.len());
    assert_eq!(installed[0].names, ["Font 0"]);
    assert_eq!(installed[0].revision, "a".repeat(40));
    assert_eq!(s.env.store.font_files().len(), families.len());
    let out = run(s.env.clone(), jobs(Work::Remove));
    assert!(out.iter().all(|(_, o)| matches!(o, Outcome::Removed(r) if r.kept.is_empty())), "{out:?}");
    assert!(s.env.store.font_files().is_empty());
}

#[test]
fn a_wrong_file_is_thrown_away_and_the_next_server_asked() {
    let s = setup(&["Alpha", "Beta"]);
    let commit = "a".repeat(40);
    let good = font("Alpha", 400, false);
    s.server.put(&format!("/cdn/google/fonts@{commit}/ofl/alpha/Alpha.ttf"), vec![0u8; good.len()]);
    s.server.put(&format!("/raw/google/fonts/{commit}/ofl/alpha/Alpha.ttf"), good);
    s.server.put(&format!("/cdn/google/fonts@{commit}/ofl/beta/Beta.ttf"), b"short".to_vec());
    let mut out = run(s.env.clone(), vec![(google("Alpha"), Work::Install, 0), (google("Beta"), Work::Install, 0), (google("Nope"), Work::Install, 0)]);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(matches!(out[0].1, Outcome::Installed(_)), "{out:?}");
    assert!(matches!(&out[1].1, Outcome::Failed(why) if why.contains("404")), "{out:?}");
    assert!(matches!(&out[2].1, Outcome::Failed(why) if why.contains("isn't in the font library")), "{out:?}");
    assert_eq!(s.env.store.installed().len(), 1);
}

fn until(events: &async_channel::Receiver<Event>, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let (mut out, deadline) = (Vec::new(), std::time::Instant::now() + TIMEOUT);
    loop {
        match events.try_recv() {
            Ok(event) => {
                let last = done(&event);
                out.push(event);
                if last {
                    return out;
                }
            }
            Err(_) => {
                assert!(std::time::Instant::now() < deadline, "no end in sight: {out:?}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

#[test]
fn jobs_are_cancelled_retried_and_counted() {
    let s = setup(&["A", "B", "C", "D", "E"]);
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    queue.add(["A", "B", "C", "D", "E"].map(|f| (google(f), Work::Install, 1000)));
    // Adding a waiting font again changes nothing.
    queue.add([(google("E"), Work::Install, 1000)]);
    until(&events, |e| matches!(e, Event::Progress));
    let summary = queue.summary();
    assert_eq!((summary.jobs, summary.bytes), (5, 5000));
    assert!(summary.running <= super::queue::CONCURRENT && summary.waiting > 0);
    assert_eq!(queue.state(&google("E")), Some(JobState::Waiting));
    queue.cancel(&google("E"));
    assert_eq!(queue.state(&google("E")), None);
    queue.cancel_all();
    let seen = until(&events, |e| matches!(e, Event::Idle { .. }));
    assert!(matches!(seen.last(), Some(Event::Idle { changed: false })), "{seen:?}");
    assert!(s.env.store.installed().is_empty());
    assert_eq!(std::fs::read_dir(s.env.store.root().join(".staging")).unwrap().count(), 0);

    s.server.slow(false);
    let path = format!("/cdn/google/fonts@{}/ofl/a/A.ttf", "a".repeat(40));
    s.server.put(&path, b"broken".to_vec());
    queue.add([(google("A"), Work::Install, 1000)]);
    until(&events, |e| matches!(e, Event::Idle { .. }));
    assert_eq!(queue.failed().len(), 1);
    s.server.put(&path, font("A", 400, false));
    queue.retry(None);
    until(&events, |e| matches!(e, Event::Idle { changed: true }));
    assert!(queue.failed().is_empty() && s.env.store.installed().len() == 1);
}

#[test]
fn progress_is_throttled() {
    let s = setup(&["A", "B", "C"]);
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    let started = std::time::Instant::now();
    queue.add(["A", "B", "C"].map(|f| (google(f), Work::Install, 1000)));
    let seen = until(&events, |e| matches!(e, Event::Idle { .. }));
    let told = seen.iter().filter(|e| matches!(e, Event::Progress)).count();
    let most = started.elapsed().as_millis() / super::queue::PROGRESS_EVERY.as_millis() + 1;
    // Each file takes longer than the shortest time between two.
    assert!((1..=most).contains(&(told as u128)), "{told} progress events, 1 to {most} expected");
}

#[test]
fn dropping_the_queue_stops_its_work() {
    let s = setup(&["A", "B", "C", "D"]);
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    queue.add(["A", "B", "C", "D"].map(|f| (google(f), Work::Install, 1000)));
    until(&events, |e| matches!(e, Event::Progress));
    drop(queue);
    until(&events, |e| matches!(e, Event::Idle { .. }));
    assert!(s.env.store.installed().is_empty());
}

#[test]
fn a_verified_download_must_match_and_leaves_nothing_behind() {
    let server = Server::start();
    server.put("/a", b"hello".to_vec());
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a");
    let (net, hash) = (server.net(), sha256(b"hello"));
    let urls = [server.url("/missing"), server.url("/a")];
    let get = |size, sha256: &str| net.verified(&urls, &to, Expect { size, sha256 }, &RUNNING, &mut |_| {});
    for (size, hash) in [(5, sha256(b"other")), (4, hash.clone()), (6, hash.clone())] {
        assert!(get(size, &hash).is_err());
        assert!(!to.exists());
    }
    get(5, &hash).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    // Never over something that is already there.
    assert!(get(5, &hash).is_err());
    assert!(net.verified(&urls, &to, Expect { size: 5, sha256: &hash }, &AtomicBool::new(true), &mut |_| {}).is_err());
}

const LOOK: Look = Look { size: 24.0, height: 40, max_width: 300, ink: [10, 200, 30] };

fn want(id: u64, family: &str, text: &str) -> Want {
    Want { id, family: family.into(), text: text.into(), weight: 400, italic: false, origin: Origin::Google }
}

fn next(rx: &async_channel::Receiver<(Want, Look, Drawn)>) -> (u64, Drawn) {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        if let Ok((want, _, drawn)) = rx.try_recv() {
            return (want.id, drawn);
        }
        assert!(std::time::Instant::now() < deadline, "no preview came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn previews_are_drawn_once_fetched_and_kept_on_disk() {
    let server = Server::start();
    let css = |family: &str, text: &str| format!("/css2?family={family}&text={text}");
    server.put(&css("Alpha", "Al"), format!("@font-face {{ src: url({}) format('truetype'); }}", server.url("/subset/1")));
    server.put("/subset/1", font("Alpha", 400, false));
    // An address anywhere else isn't followed.
    server.put(&css("Evil", "Ev"), format!("@font-face {{ src: url({}); }}", server.url("/elsewhere")));
    let dir = tempfile::tempdir().unwrap();
    let (previews, rx) = Previews::start(server.net(), dir.path()).unwrap();
    previews.want(vec![want(1, "Alpha", "Al"), want(2, "Evil", "Ev"), want(3, "Unknown", "Un")], LOOK);
    let (id, drawn) = next(&rx);
    let Drawn::Ready(picture) = drawn else { panic!("{drawn:?}") };
    assert_eq!((id, picture.height), (1, LOOK.height));
    // Two boxes of 12 px, 2.4 px apart, in the wanted colour.
    assert!((24..=30).contains(&picture.width), "{}", picture.width);
    let inked: Vec<&[u8]> = picture.pixels.chunks(4).filter(|p| p[3] == 255).collect();
    assert!(inked.len() > 200 && inked.iter().all(|p| *p == [30, 200, 10, 255]));
    assert_eq!(next(&rx), (2, Drawn::Unavailable));
    assert_eq!(next(&rx), (3, Drawn::Unavailable));
    assert!(!server.asked().contains(&"/elsewhere".into()));
    // Again, from disk: no request, the missing ones included.
    let asked = server.asked().len();
    previews.want(vec![want(1, "Alpha", "Al"), want(3, "Unknown", "Un")], LOOK);
    assert!(matches!(next(&rx), (1, Drawn::Ready(p)) if p == picture));
    assert_eq!(next(&rx), (3, Drawn::Unavailable));
    assert_eq!(server.asked().len(), asked);
    // Letters the font doesn't have aren't shown as boxes.
    let file = dir.path().join("font.ttf");
    std::fs::write(&file, font("Alpha", 400, false)).unwrap();
    previews.want(vec![Want { origin: Origin::File(file.clone()), ..want(4, "Alpha", "خط") }, Want { origin: Origin::File(file), ..want(5, "Alpha", "Al") }], LOOK);
    assert_eq!(next(&rx), (4, Drawn::Unavailable));
    assert!(matches!(next(&rx), (5, Drawn::Ready(_))));
}

#[test]
fn a_family_scrolled_away_is_never_fetched() {
    let server = Server::start();
    server.slow(true);
    server.put("/css2?family=First&text=F", "x".repeat(4000));
    let dir = tempfile::tempdir().unwrap();
    let (previews, rx) = Previews::start(server.net(), dir.path()).unwrap();
    previews.want((0..50).map(|i| want(i, if i == 0 { "First" } else { "Later" }, "F")).collect(), LOOK);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while server.asked().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    previews.want(vec![want(99, "Last", "L")], LOOK);
    assert_eq!(next(&rx).0, 99);
    assert_eq!(server.asked(), ["/css2?family=First&text=F", "/css2?family=Last&text=L"]);
    drop(previews);
    assert!(rx.recv_blocking().is_err(), "the thread ends with its owner");
}

#[test]
fn wide_and_tall_names_fit_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("font.ttf");
    std::fs::write(&file, font("Alpha", 400, false)).unwrap();
    let draw = |text: &str, look: Look| super::preview::picture(fontdb::Source::File(file.clone()), &want(0, "Alpha", text), &look).unwrap();
    let long = draw(&"W".repeat(60), LOOK);
    assert_eq!((long.width, long.height), (LOOK.max_width, LOOK.height));
    let tall = draw("W", Look { size: 200.0, ..LOOK });
    assert_eq!(tall.height, LOOK.height);
    // The top row is empty: the letter was shrunk, not cut.
    assert!(tall.pixels[..tall.width as usize * 4].iter().all(|b| *b == 0) || tall.width < LOOK.height);
}

/// The published index, when a copy is at hand (`MANDARA_FONT_INDEX`): the
/// size and speed the library is measured by.
#[test]
fn the_real_index_stays_small() {
    let Some(dir) = std::env::var_os("MANDARA_FONT_INDEX").map(PathBuf::from) else { return };
    let mut catalogs = Vec::new();
    for (file, id) in [("google-fonts.json.gz", "google/fonts"), ("noto.json.gz", "notofonts")] {
        let started = std::time::Instant::now();
        let parsed = index::read(std::fs::File::open(dir.join(file)).unwrap(), Rules { repo: any_repo }, Builder::default()).unwrap();
        assert_eq!((parsed.skipped, parsed.meta.id.as_str()), (0, id));
        let bytes = parsed.builder.finish(&parsed.meta).unwrap();
        let out = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(out.path(), &bytes).unwrap();
        let compiled = started.elapsed();
        let started = std::time::Instant::now();
        let c = Catalog::open(out.path()).unwrap();
        println!("{id}: {} families, {} files; compiled in {compiled:?} to {} bytes, opened in {:?}, {} bytes resident ({} per family)", c.len(), c.files(), bytes.len(), started.elapsed(), c.resident_bytes(), c.resident_bytes() / c.len());
        catalogs.push(c);
    }
    let library = Library::new(catalogs);
    assert!(library.resident_bytes() / library.len() < 120, "{} bytes for {}", library.resident_bytes(), library.len());
    let mut out = Vec::new();
    for (what, filter) in [("all", Filter::default()), ("search", Filter { text: "sans mono", ..Filter::default() }), ("arabic", Filter { script: Some(*b"Arab"), ..Filter::default() })] {
        let started = std::time::Instant::now();
        library.select(&filter, Sort::Name, &mut out);
        println!("{what}: {} of {} in {:?}", out.len(), library.len(), started.elapsed());
    }
}

/// Runs `work` on a thread of its own, so one that never ends fails the
/// test instead of holding it.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(work()));
    rx.recv_timeout(TIMEOUT).expect("it never ended")
}

#[test]
fn a_file_name_is_bounded_whatever_its_parts() {
    let names = [
        format!("OFL.{}", "x".repeat(130)),
        format!("{}.{}", "a".repeat(400), "b".repeat(400)),
        format!(".{}", "é".repeat(200)),
        format!("خط.{}", "ط".repeat(300)),
        format!("{}.ttf", "ق".repeat(200)),
        "字".repeat(100),
        "....".into(),
        "a.".into(),
    ];
    for name in names {
        let given = name.clone();
        let safe = in_time(move || file_name(&given));
        assert!(!safe.is_empty() && !safe.starts_with('.') && safe.len() <= 121, "{name}: {safe}");
    }
    assert_eq!(file_name("....ttf"), "ttf");
    assert!(file_name(&format!("{}.ttf", "ق".repeat(200))).ends_with("ق.ttf"));
}

#[test]
fn removing_takes_every_copy_of_a_family() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let one = install_bytes(&store, "s", "Twice", &[("a.ttf", b"one".to_vec())]);
    let other = install_bytes(&store, "s", "Twice Over", &[("a.ttf", b"one".to_vec())]);
    // What a crash between placing a new copy and deleting the old leaves.
    let copy = store.root().join(format!("{}-2", one.folder));
    std::fs::create_dir(&copy).unwrap();
    for file in ["a.ttf", ".mandara-font.json"] {
        std::fs::copy(store.root().join(&one.folder).join(file), copy.join(file)).unwrap();
    }
    assert_eq!(store.installed().len(), 3);
    let removed = store.remove("s", "Twice").unwrap();
    assert!(removed.kept.is_empty() && removed.names == ["Twice"], "{removed:?}");
    assert_eq!(store.installed(), std::slice::from_ref(&other));
    assert!(!copy.exists());
}

/// A copy the person made in a file manager, receipt and all, is theirs.
#[test]
fn a_copy_the_person_made_is_never_touched() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let one = install_bytes(&store, "s", "Cairo", &[("a.ttf", b"one".to_vec())]);
    let copies = [" (copy)", "-copy", "-02", "-", "2", "-backup-2"].map(|end| store.root().join(format!("{}{end}", one.folder))).into_iter().chain([store.root().join("cairo"), store.root().join("cairo-1a2b3c4d")]).collect::<Vec<_>>();
    let copy = |to: &PathBuf| {
        std::fs::create_dir(to).unwrap();
        for file in ["a.ttf", ".mandara-font.json"] {
            std::fs::copy(store.root().join(&one.folder).join(file), to.join(file)).unwrap();
        }
    };
    copies.iter().for_each(copy);
    assert_eq!(store.installed(), std::slice::from_ref(&one), "a copy isn't an install");
    // An update puts the new files in place of the old.
    let two = install_bytes(&store, "s", "Cairo", &[("a.ttf", b"two".to_vec())]);
    assert!(!store.root().join(&one.folder).exists() && store.root().join(&two.folder).exists());
    store.remove("s", "Cairo").unwrap();
    assert!(store.installed().is_empty());
    for copy in copies {
        assert!(copy.join("a.ttf").exists() && copy.join(".mandara-font.json").exists(), "{}", copy.display());
    }
}

/// Programs that look into hidden folders too must not take a font for
/// installed while it is still being put together.
#[test]
fn a_family_being_put_together_has_no_font_files_yet() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let mut staged = store.stage(Installed { family: "A".into(), source: "s".into(), ..Installed::default() }).unwrap();
    let bytes = font("A", 400, false);
    let (to, name) = staged.slot("A.ttf");
    std::fs::write(&to, &bytes).unwrap();
    staged.add(InstalledFile { name, size: bytes.len() as u64, sha256: sha256(&bytes), license: false });
    let faces = || {
        let mut db = fontdb::Database::new();
        db.load_fonts_dir(store.root());
        db.len()
    };
    assert_eq!(faces(), 0);
    let installed = store.commit(staged, false).unwrap();
    assert_eq!(faces(), 1);
    assert_eq!(store.font_files(), [store.root().join(installed.folder).join("A.ttf")]);
}

#[test]
fn work_folders_of_a_process_that_ended_are_removed_after_a_day() {
    let s = setup(&["Alpha"]);
    let old = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    let folder = |name: &str, at: Option<std::time::SystemTime>| {
        let folder = s.env.catalogs.join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("index"), b"half").unwrap();
        if let Some(at) = at {
            std::fs::File::open(&folder).unwrap().set_modified(at).unwrap();
        }
        folder
    };
    let (gone, busy, other) = (folder(".index-old", Some(old)), folder(".index-new", None), folder("mine", Some(old)));
    s.env.sources().fetch_default(&s.env.net, true, &RUNNING).unwrap();
    assert!(!gone.exists() && busy.exists() && other.exists());
}

#[test]
fn a_source_is_found_the_way_it_was_typed() {
    let typed = ["https://Fonts.Example", " https://fonts.example:443/a/../index.json "];
    let kept: Vec<String> = typed.iter().map(|a| super::source::check_address(a).unwrap()).collect();
    assert_ne!(kept[0], typed[0]);
    for (typed, kept_as) in typed.iter().zip(&kept) {
        assert_eq!(super::source::find_added(&kept, typed), Some(kept_as));
        assert_eq!(super::source::find_added(&kept, kept_as), Some(kept_as));
    }
    assert_eq!(super::source::find_added(&kept, "https://fonts.example/other"), None);
    assert_eq!(super::source::find_added(&kept, "fonts"), None);
}

/// Closing Studio ends what runs, starts nothing more and says what is left.
#[test]
fn a_batch_that_is_closed_can_be_gone_on_with() {
    let families = ["A", "B", "C", "D", "E", "F"];
    let s = setup(&families);
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    queue.add(families.map(|f| (google(f), Work::Install, 1000)));
    until(&events, |e| matches!(e, Event::Progress));
    let left = queue.finish();
    assert_eq!(left.len(), families.len(), "the running ones too");
    until(&events, |e| matches!(e, Event::Idle { changed: true }));
    let done = s.env.store.installed().len();
    assert!((1..=super::queue::CONCURRENT).contains(&done), "{done} finished");
    drop(queue);

    super::left::save(&s.env.left, &left);
    let left = super::left::load(&s.env.left, &s.env.store);
    assert_eq!(left.len(), families.len() - done, "what is installed isn't left");
    s.server.slow(false);
    let (queue, events) = Queue::new(s.env.clone());
    let all = left.len();
    queue.add_failed(left, "closed");
    assert_eq!((queue.summary().failed, queue.summary().active()), (all, false));
    assert!(queue.failed().iter().all(|(_, why)| **why == *"closed"));
    queue.retry(None);
    until(&events, |e| matches!(e, Event::Idle { changed: true }));
    assert_eq!(s.env.store.installed().len(), families.len());
    assert!(super::left::load(&s.env.left, &s.env.store).is_empty());
    super::left::save(&s.env.left, &[]);
    assert!(!s.env.left.exists());
    std::fs::write(&s.env.left, b"[{\"key\":").unwrap();
    assert!(super::left::load(&s.env.left, &s.env.store).is_empty());
}

/// A kept preview spoiled by a power cut is fetched again.
#[test]
fn a_blank_preview_file_is_fetched_again() {
    let server = Server::start();
    server.put("/css2?family=Alpha&text=Al", format!("@font-face {{ src: url({}) format('truetype'); }}", server.url("/subset/1")));
    server.put("/subset/1", font("Alpha", 400, false));
    let dir = tempfile::tempdir().unwrap();
    let (previews, rx) = Previews::start(server.net(), dir.path()).unwrap();
    previews.want(vec![want(1, "Alpha", "Al")], LOOK);
    assert!(matches!(next(&rx), (1, Drawn::Ready(_))));
    let kept: Vec<PathBuf> = std::fs::read_dir(dir.path().join("previews")).unwrap().flatten().map(|e| e.path()).collect();
    let [kept] = kept.as_slice() else { panic!("{kept:?}") };
    // Another id each time: the one just drawn may still count as at work.
    for (id, spoiled) in [(2, Vec::new()), (3, vec![0; 4096])] {
        std::fs::write(kept, spoiled).unwrap();
        previews.want(vec![want(id, "Alpha", "Al")], LOOK);
        assert!(matches!(next(&rx), (drawn, Drawn::Ready(_)) if drawn == id));
    }
}

#[test]
fn a_folder_name_never_stands_for_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let old = install_bytes(&store, "s", "A", &[("a.ttf", b"one".to_vec())]);
    store.remove("s", "A").unwrap();
    // A program that didn't look in between knows files by their path.
    let new = install_bytes(&store, "s", "A", &[("a.ttf", b"two".to_vec())]);
    assert_ne!(old.folder, new.folder);
    assert_eq!(store.find("s", "A").unwrap().folder, new.folder);
}

#[test]
fn trimming_the_previews_leaves_the_catalogues_alone() {
    let s = setup(&["Alpha"]);
    let old = std::time::SystemTime::now() - Duration::from_secs(9_000_000);
    let previews = s.env.catalogs.join("previews");
    std::fs::create_dir_all(&previews).unwrap();
    let fill = |path: PathBuf, bytes: u64| {
        let file = std::fs::File::create(path).unwrap();
        file.set_len(bytes).unwrap();
        file.set_modified(old).unwrap();
    };
    for i in 0..40 {
        fill(previews.join(format!("{i:032x}")), 1 << 20);
    }
    fill(previews.join("notes.txt"), 1 << 20);
    fill(s.env.catalogs.join("added-0011223344556677.cat"), 30 << 20);
    for file in std::fs::read_dir(&s.env.catalogs).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "cat")) {
        std::fs::File::open(file.path()).unwrap().set_modified(old).unwrap();
    }
    let (previews_thread, rx) = Previews::start(s.env.net.clone(), &s.env.catalogs).unwrap();
    previews_thread.want(vec![want(1, "None", "N")], LOOK);
    assert_eq!(next(&rx), (1, Drawn::Unavailable));
    assert_eq!(s.env.sources().state(&s.env.sources().open()), State::Fresh);
    assert!(s.env.catalogs.join("added-0011223344556677.cat").exists());
    assert!(previews.join("notes.txt").exists());
    let left = std::fs::read_dir(&previews).unwrap().count();
    assert!((2..=14).contains(&left), "{left} files left");
}

#[test]
fn a_family_wanted_with_other_letters_is_drawn_again() {
    let server = Server::start();
    server.slow(true);
    server.put("/css2?family=One&text=F", "x".repeat(4000));
    let dir = tempfile::tempdir().unwrap();
    let (previews, rx) = Previews::start(server.net(), dir.path()).unwrap();
    previews.want(vec![want(1, "One", "F")], LOOK);
    let deadline = std::time::Instant::now() + TIMEOUT;
    while server.asked().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    previews.want(vec![want(1, "One", "G")], LOOK);
    assert_eq!(next(&rx), (1, Drawn::Unavailable));
    assert_eq!(server.asked(), ["/css2?family=One&text=F", "/css2?family=One&text=G"]);
}

#[test]
fn a_source_added_while_fonts_install_is_known_to_the_queue() {
    let s = setup(&["A", "B", "C", "D"]);
    let bytes = font("Extra", 400, false);
    s.server.put("/files/x/Extra.ttf", bytes.clone());
    let json = index_json(&family_json("Extra", "x/Extra.ttf", &bytes)).replace("https://evil.example/{path}", &s.server.url("/files/{path}"));
    s.server.put("/index.json", json);
    let address = s.server.url("/index.json");
    let extra = Key { source: super::source::added_id(&address), family: "Extra".into() };
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    queue.add(["A", "B", "C", "D"].map(|f| (google(f), Work::Install, 1000)));
    until(&events, |e| matches!(e, Event::Progress));
    // Not a source yet: this fails, and is tried again once it is one.
    queue.add([(extra.clone(), Work::Install, 1000)]);
    until(&events, |e| matches!(e, Event::Finished(key, outcome) if **key == extra && matches!(**outcome, Outcome::Failed(_))));
    s.env.sources().fetch_added(&s.env.net, &address, &RUNNING).unwrap();
    queue.add(["A", "B", "C", "D"].map(|f| (google(f), Work::Install, 1000)));
    queue.set_sources(vec![address]);
    queue.retry(Some(&extra));
    until(&events, |e| matches!(e, Event::Finished(key, outcome) if **key == extra && matches!(**outcome, Outcome::Installed(_))));
}

#[test]
fn cancelling_a_long_list_is_told_once() {
    let s = setup(&["A", "B", "C"]);
    s.server.slow(true);
    let (queue, events) = Queue::new(s.env.clone());
    queue.add(["A", "B", "C"].map(|f| (google(f), Work::Install, 1000)));
    until(&events, |e| matches!(e, Event::Progress));
    queue.add((0..3000).map(|i| (google(&format!("Font {i}")), Work::Install, 1000)));
    queue.cancel_all();
    let seen = until(&events, |e| matches!(e, Event::Idle { .. }));
    assert_eq!(seen.iter().filter(|e| matches!(e, Event::Cancelled)).count(), 1);
    // The ones that had been started end one by one.
    assert!(seen.len() < 20, "{} events", seen.len());
    assert_eq!(queue.summary().jobs, queue.summary().finished);
}

#[test]
fn two_archives_of_the_same_name_are_both_imported() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env { store: Store::at(dir.path().join("fonts")), catalogs: dir.path().join("cache"), added: Vec::new(), net: Server::start().net(), left: dir.path().join("left.json") };
    let archives = ["One", "Two"].map(|name| {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        write_zip(&folder.join("fonts.zip"), &[("a.ttf", &font(name, 400, false), None)]);
        vec![folder.join("fonts.zip")]
    });
    let jobs = archives.map(|paths| (Key::import(&paths), Work::Import(paths), 0));
    assert_eq!(jobs[0].0.family, "fonts.zip");
    assert!(jobs[0].0 != jobs[1].0);
    let out = run(env.clone(), jobs.into());
    assert_eq!(out.len(), 2);
    assert_eq!(env.store.installed().len(), 2);
}

#[test]
fn fonts_put_into_the_folder_by_hand_are_listed_too() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("library"));
    let one = install_bytes(&store, "s", "A", &[("a.ttf", b"one".to_vec())]);
    let folder = store.root().join(&one.folder);
    std::fs::create_dir_all(store.root().join("mine/more")).unwrap();
    std::fs::create_dir_all(store.root().join(".staging/family-x")).unwrap();
    let outside = dir.path().join("outside.ttf");
    let mine = [folder.join("extra.OTF"), store.root().join("mine/more/b.otc"), store.root().join("c.ttf")];
    for path in mine.iter().chain([&outside, &store.root().join(".staging/family-x/d.ttf"), &folder.join("notes.txt")]) {
        std::fs::write(path, b"mine").unwrap();
    }
    // Read under its real path, which isn't the library's to answer for.
    std::os::unix::fs::symlink(&outside, store.root().join("linked.ttf")).unwrap();
    let mut listed = store.font_files();
    listed.sort();
    let mut all = [&mine[..], &[folder.join("a.ttf")]].concat();
    all.sort();
    assert_eq!(listed, all);
    // What the library installed goes; the rest stays.
    store.remove("s", "A").unwrap();
    let mut listed = store.font_files();
    listed.sort();
    let mut left = mine.to_vec();
    left.sort();
    assert_eq!(listed, left);
}

/// Without the switch held, the test of offline mode cuts off a server's
/// requests now and then.
#[test]
fn a_server_keeps_offline_mode_off_while_it_runs() {
    let (one, two) = (Server::start(), Server::start());
    assert!(crate::offline::fixtures() >= 2 && !crate::offline::is_offline());
    drop(one);
    assert!(crate::offline::fixtures() >= 1, "the second one still runs");
    two.put("/a", "a");
    assert_eq!(two.net().bytes(&two.url("/a"), None, 9, &RUNNING).unwrap(), b"a");
}

/// The same style twice leaves it to chance which one is drawn.
#[test]
fn a_corrected_font_takes_the_place_of_the_one_before() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("fonts"));
    let give = |name: &str, bytes: Vec<u8>| {
        let file = dir.path().join(name);
        std::fs::write(&file, &bytes).unwrap();
        import(&store, &[file], &RUNNING).unwrap();
        let hashes: Vec<String> = store.find(FROM_FILES, "Mine").unwrap().fonts().map(|f| f.sha256.clone()).collect();
        (sha256(&bytes), hashes)
    };
    give("Mine.ttf", font("Mine", 400, false));
    let (bold, _) = give("Mine-Bold.ttf", font("Mine", 700, false));
    let (italic, all) = give("Mine-Italic.ttf", font("Mine", 400, true));
    assert_eq!(all.len(), 3, "other styles add up");
    // The same style with something put right, under any name.
    let (new, all) = give("Mine-v2.ttf", [font("Mine", 400, false), vec![0; 4]].concat());
    assert_eq!(all.len(), 3);
    assert!([&new, &bold, &italic].iter().all(|hash| all.contains(hash)));
    assert_eq!(store.font_files().len(), 3);
    // A variable font holds more than the one weight it says it has.
    let (range, all) = give("Mine-Variable.ttf", variable_font("Mine"));
    assert!(all.contains(&range) && !all.contains(&new));
    let (_, all) = give("Mine-v3.ttf", font("Mine", 400, false));
    assert!(all.contains(&range));
}

/// The new copy is on the disk before the earlier one goes.
#[test]
fn an_update_is_safe_before_the_earlier_copy_goes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("fonts"));
    let old = store.root().join(install_bytes(&store, "s", "Alpha", &[("A.ttf", font("Alpha", 400, false))]).folder);
    let stage = || {
        let mut staged = store.stage(Installed { family: "Alpha".into(), source: "s".into(), ..Installed::default() }).unwrap();
        let bytes = font("Alpha", 700, false);
        let (to, name) = staged.slot("A.ttf");
        std::fs::write(to, &bytes).unwrap();
        staged.add(InstalledFile { name, size: bytes.len() as u64, sha256: sha256(&bytes), license: false });
        staged
    };
    let steps = std::cell::RefCell::new(Vec::new());
    let sync = |path: &std::path::Path| {
        let families = std::fs::read_dir(store.root())?.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count();
        let name = if path == store.root() { "root".into() } else if path.is_dir() { "family".into() } else { path.file_name().unwrap().to_string_lossy().into_owned() };
        steps.borrow_mut().push((name, families, old.exists()));
        Ok(())
    };
    let new = store.commit_synced(stage(), false, &sync).unwrap();
    let step = |name: &str, families| (name.to_owned(), families, true);
    assert_eq!(*steps.borrow(), [step(".mandara-font.json", 1), step("A.ttf", 1), step("family", 1), step("root", 2)]);
    assert!(!old.exists());
    // Not known to be on the disk: the earlier copy stays.
    let before = store.root().join(&new.folder);
    let failing = |path: &std::path::Path| if path == store.root() { Err(std::io::Error::other("no")) } else { Ok(()) };
    store.commit_synced(stage(), false, &failing).unwrap();
    assert!(before.exists());
    // And goes with the next change.
    assert_eq!(store.remove("s", "Alpha").unwrap().kept.len(), 0);
    assert!(store.installed().is_empty());
}

/// Whoever opens a named pipe waits until someone writes to it.
#[test]
fn a_pipe_is_refused_not_waited_for() {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    let dir = tempfile::tempdir().unwrap();
    let pipe = dir.path().join("Mine.ttf");
    mknodat(CWD, &pipe, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    let store = Store::at(dir.path().join("fonts"));
    let (answer, waiting) = std::sync::mpsc::channel();
    std::thread::spawn(move || answer.send(import(&store, &[pipe], &RUNNING).map(|_| ())));
    assert_eq!(waiting.recv_timeout(TIMEOUT).expect("an answer").unwrap_err(), "It isn't a file");
}

/// Programs read every file in a font folder: a font that comes as a
/// licence would be one nobody checked.
#[test]
fn a_licence_is_a_text_or_left_out() {
    let s = setup(&["Alpha"]);
    let good = font("Extra", 400, false);
    let licensed = |family: &str, path: &str, license: &[u8]| {
        s.server.put(&format!("/files/{family}.ttf"), good.clone());
        s.server.put(&format!("/files/{path}"), license);
        let entry = format!(r#""license_file":{{"path":"{path}","size":{},"sha256":"{}"}},"files":["#, license.len(), sha256(license));
        family_json(family, &format!("{family}.ttf"), &good).replacen(r#""files":["#, &entry, 1)
    };
    let families = [licensed("Text", "evil.ttf", b"The licence"), licensed("Font", "OFL.txt", &font("Sly", 400, false)), licensed("Old", "OFL2.txt", b"%!PS-AdobeFont-1.0: Sly")];
    let json = index_json(&families.join(",")).replace("https://evil.example/{path}", &s.server.url("/files/{path}"));
    s.server.put("/index.json", json);
    let address = s.server.url("/index.json");
    let env = Env { added: vec![address.clone()], ..s.env.clone() };
    env.sources().fetch_added(&env.net, &address, &RUNNING).unwrap();
    let source = super::source::added_id(&address);
    let jobs = ["Text", "Font", "Old"].map(|family| (Key { source: source.clone(), family: family.into() }, Work::Install, 0));
    for (key, outcome) in run(env.clone(), jobs.into()) {
        let Outcome::Installed(installed) = outcome else { panic!("{key:?}: {outcome:?}") };
        let mut names: Vec<String> = std::fs::read_dir(env.store.root().join(&installed.folder)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
        names.sort();
        let font = format!("{}.ttf", key.family);
        assert_eq!(names, if key.family == "Text" { vec!["LICENSE.txt".into(), font] } else { vec![font] });
    }
    // One in an archive of one's own.
    let archive = s.dir.path().join("mine.zip");
    write_zip(&archive, &[("Mine.ttf", &font("Mine", 400, false), None), ("OFL.txt", &font("Sly", 400, false), None), ("LICENSE", b"Words", None)]);
    let report = import(&env.store, &[archive], &RUNNING).unwrap();
    assert_eq!(report.installed[0].files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Mine.ttf", "LICENSE"]);
}

/// A list, or a server it names, must not make Mandara knock on doors
/// inside one's own network.
#[test]
fn a_source_cannot_send_mandara_to_the_local_network() {
    let s = setup(&["Alpha"]);
    let (server, net) = (&s.server, &s.env.net);
    server.put("/a.ttf", "a");
    server.send_on("/here", "/a.ttf");
    server.send_on("/there", server.url_by_name("/a.ttf"));
    server.send_on("/round", server.url("/round"));
    let ask = |net: &super::net::Net, url: &str| net.bytes(url, None, 9, &RUNNING);
    let refused = |answer: Result<Vec<u8>, String>| answer.unwrap_err().contains("your own computer or network");
    // Of a public source: neither its own server's name nor another.
    let public = net.for_source("https://fonts.example.com/index.json");
    let asked = server.asked().len();
    for url in [server.url("/a.ttf"), server.url_by_name("/a.ttf"), "http://[::1]:9/a".into(), "http://192.168.1.1/".into(), "http://printer/".into(), "http://nas.local/".into()] {
        assert!(refused(ask(&public, &url)), "{url}");
    }
    assert_eq!(server.asked().len(), asked);
    // One typed with a local address is asked there, and nowhere else.
    let own = net.for_source(&server.url("/index.json"));
    assert_eq!(ask(&own, &server.url("/a.ttf")).unwrap(), b"a");
    assert_eq!(ask(&own, &server.url("/here")).unwrap(), b"a");
    assert!(refused(ask(&own, &server.url_by_name("/a.ttf"))));
    assert!(refused(ask(&own, &server.url("/there"))), "sent on by the server");
    assert!(ask(&own, &server.url("/round")).unwrap_err().contains("302"));
    // The fonts a list names are held to it too.
    let bytes = font("Extra", 400, false);
    server.put("/files/Extra.ttf", bytes.clone());
    server.put("/index.json", index_json(&family_json("Extra", "Extra.ttf", &bytes)).replace("https://evil.example/{path}", &server.url_by_name("/files/{path}")));
    let address = server.url("/index.json");
    let env = Env { added: vec![address.clone()], ..s.env.clone() };
    env.sources().fetch_added(&env.net, &address, &RUNNING).unwrap();
    let out = run(env, vec![(Key { source: super::source::added_id(&address), family: "Extra".into() }, Work::Install, 0)]);
    assert!(matches!(&out[0].1, Outcome::Failed(why) if why.contains("your own computer or network")), "{out:?}");
    assert!(!server.asked().iter().any(|path| path.starts_with("/files/")));
}

/// An added source's families come over the connections the first ones
/// opened.
#[test]
fn an_added_source_keeps_its_connections() {
    const FAMILIES: usize = 24;
    let s = setup(&["Alpha"]);
    let families: Vec<String> = (0..FAMILIES).map(|i| format!("Extra {i}")).collect();
    let listed: Vec<String> = families
        .iter()
        .map(|family| {
            let (bytes, file) = (font(family, 400, false), format!("{}.ttf", family.replace(' ', "")));
            s.server.put(&format!("/files/{file}"), bytes.clone());
            family_json(family, &file, &bytes)
        })
        .collect();
    s.server.put("/index.json", index_json(&listed.join(",")).replace("https://evil.example/{path}", &s.server.url("/files/{path}")));
    let address = s.server.url("/index.json");
    let env = Env { added: vec![address.clone()], ..s.env.clone() };
    env.sources().fetch_added(&env.net, &address, &RUNNING).unwrap();
    let before = s.server.connections();
    let source = super::source::added_id(&address);
    let out = run(env, families.into_iter().map(|family| (Key { source: source.clone(), family }, Work::Install, 0)).collect());
    assert!(out.len() == FAMILIES && out.iter().all(|(_, o)| matches!(o, Outcome::Installed(_))), "{out:?}");
    // One for each family at work at the same time.
    let opened = s.server.connections() - before;
    assert!(opened <= super::queue::CONCURRENT, "{opened} connections for {FAMILIES} families");
}

/// Installed fonts give way to the same style only.
#[test]
fn an_oblique_font_does_not_replace_an_italic_one() {
    let dir = tempfile::tempdir().unwrap();
    let face = |bytes: Vec<u8>| {
        let path = dir.path().join("f.ttf");
        std::fs::write(&path, bytes).unwrap();
        verify::faces(&path).unwrap().remove(0)
    };
    let styles = [font("Mine", 400, false), font("Mine", 400, true), oblique_font("Mine", 400)].map(face);
    assert_eq!(styles.each_ref().map(|f| f.style), [fontdb::Style::Normal, fontdb::Style::Italic, fontdb::Style::Oblique]);
    for (i, new) in styles.iter().enumerate() {
        for (j, old) in styles.iter().enumerate() {
            assert_eq!(new.replaces(old), i == j, "{new:?} for {old:?}");
        }
    }
}

/// A fetch stopped in its last step leaves the list there was.
#[test]
fn a_stopped_fetch_puts_nothing_in_place() {
    let s = setup(&["Alpha"]);
    let bytes = font("Extra", 400, false);
    let index = |name: &str| index_json(&family_json(name, "x/Extra.ttf", &bytes)).into_bytes();
    let address = s.server.url("/index.json");
    let env = Env { added: vec![address.clone()], ..s.env.clone() };
    s.server.put("/index.json", index("Extra"));
    env.sources().fetch_added(&env.net, &address, &RUNNING).unwrap();
    let work = tempfile::tempdir().unwrap();
    let parsed = index::read(&index("Other")[..], Rules { repo: any_repo }, Builder::default()).unwrap();
    let file = env.sources().added_file(&address);
    assert_eq!(Sources::store(work.path(), &file, parsed, &AtomicBool::new(true)).unwrap_err(), crate::models::STOPPED);
    assert!(env.sources().open().find("Extra").is_some());
}

#[test]
fn a_server_that_only_trickles_is_given_up() {
    let server = Server::start();
    server.put("/a.ttf", vec![7; 4096]);
    server.slow(true);
    let mut net = server.net();
    net.pace = Pace { start: Duration::from_millis(100), bytes_per_second: 1 << 20 };
    let started = std::time::Instant::now();
    assert!(net.bytes(&server.url("/a.ttf"), None, 1 << 20, &RUNNING).unwrap_err().contains("too slowly"));
    // All of it would take two seconds.
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    net.pace.bytes_per_second = 256;
    assert_eq!(net.bytes(&server.url("/a.ttf"), None, 1 << 20, &RUNNING).unwrap().len(), 4096);
}

/// A full disk is noticed before the files are written to it.
#[test]
fn an_import_asks_for_room_first() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::at(dir.path().join("fonts"));
    store.spare = u64::MAX / 2;
    let (file, archive) = (dir.path().join("Mine.ttf"), dir.path().join("mine.zip"));
    std::fs::write(&file, font("Mine", 400, false)).unwrap();
    write_zip(&archive, &[("Other.ttf", &font("Other", 400, false), None)]);
    for path in [file, archive] {
        assert!(import(&store, &[path], &RUNNING).unwrap_err().contains("free space"));
    }
}

#[test]
fn the_list_and_the_news_of_it_are_bounded() {
    let s = setup(&["Alpha"]);
    let (queue, events) = Queue::new(s.env.clone());
    assert!(events.capacity().is_some());
    let jobs = (0..MAX_JOBS + 7).map(|i| (google(&format!("Nope {i}")), Work::Remove, 0));
    assert_eq!(queue.add(jobs), 7);
    // Nobody listens: the threads wait, the news doesn't pile up.
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !events.is_full() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(queue.summary().active());
    // None of it is lost, and the end is told.
    queue.cancel_all();
    until(&events, |e| matches!(e, Event::Idle { .. }));
    assert_eq!(queue.summary().running, 0);
}

/// Switching the plugin off stops a command in the middle: what is being
/// fetched, and what waits.
#[test]
fn a_command_can_be_stopped() {
    let s = setup(&["Alpha", "Beta", "Gamma", "Delta", "Epsilon"]);
    let jobs = || ["Alpha", "Beta", "Gamma", "Delta", "Epsilon"].map(|f| (google(f), Work::Install, 0)).to_vec();
    s.server.slow(true);
    let halt = Halt::default();
    let started = std::time::Instant::now();
    let out = std::thread::scope(|threads| {
        let (env, halt) = (s.env.clone(), &halt);
        let running = threads.spawn(move || super::queue::run(env, jobs(), halt));
        while !s.server.asked().iter().any(|path| path.ends_with(".ttf")) {
            assert!(started.elapsed() < TIMEOUT);
            std::thread::sleep(Duration::from_millis(2));
        }
        halt.stop();
        running.join().unwrap()
    });
    assert_eq!(out.len(), 5, "each is accounted for");
    assert!(out.iter().all(|(_, outcome)| matches!(outcome, Outcome::Cancelled)), "{out:?}");
    assert!(s.env.store.installed().is_empty());
    // One stopped before it began does nothing at all.
    let asked = s.server.asked().len();
    assert!(super::queue::run(s.env.clone(), jobs(), &halt).iter().all(|(_, outcome)| matches!(outcome, Outcome::Cancelled)));
    assert_eq!(s.server.asked().len(), asked);
}
