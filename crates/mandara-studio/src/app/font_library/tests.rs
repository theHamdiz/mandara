use mandara_services::font_library::catalog::Category;
use mandara_services::font_library::store::{FROM_FILES, Installed, InstalledFile, Store};
use mandara_services::font_library::view::Filter;
use mandara_services::font_library::{Env, Sort, State};

use super::{read, same_receipts};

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
