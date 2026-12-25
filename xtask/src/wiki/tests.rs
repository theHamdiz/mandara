use std::collections::BTreeSet;

use super::*;

fn plan_of(text: &str) -> Plan {
    toml::from_str(text).unwrap()
}

fn built(plan: &str, files: &[(&str, &str)]) -> Result<BTreeMap<String, String>> {
    let root = tempfile::tempdir().unwrap();
    // The home page's own links lead into the real guides.
    std::fs::create_dir_all(root.path().join("docs")).unwrap();
    for (name, text) in files {
        std::fs::write(root.path().join(name), text).unwrap();
    }
    let plan = plan_of(plan);
    let read = |file: &str| std::fs::read_to_string(root.path().join(file)).map_err(|e| e.to_string());
    Layout::new(&plan, &read)?;
    let mut home_links = String::new();
    markdown::map_links(HOME_INTRO, &mut |t| {
        home_links.push_str(t.url);
        Ok(None)
    })?;
    for link in ["install", "usage", "desktop", "studio", "configuration", "commands", "faq", "login-manager"] {
        let path = root.path().join(format!("docs/{link}.md"));
        if !path.exists() {
            std::fs::write(path, "").unwrap();
        }
    }
    std::fs::write(root.path().join("PLUGINS.md"), "").unwrap();
    std::fs::create_dir_all(root.path().join("assets/brand")).unwrap();
    for tone in ["dark", "light"] {
        std::fs::write(root.path().join(format!("assets/brand/mandara-banner-{tone}.webp")), "").unwrap();
    }
    build(&plan, root.path())
}

const SPLIT: &str = r#"
[[groups]]
title = "Group"
[[groups.pages]]
title = "Main"
about = "a"
parts = [{ file = "docs/guide.md", rest = true }]
[[groups.pages]]
title = "Taken Out"
about = "b"
parts = [{ file = "docs/guide.md", sections = ["Two"] }]
"#;

const GUIDE: &str = "# Guide\n\nHello, see [two](#two), [deep](#deep-inside) and ![p](pic.png).\n\n## One\n\n`[not](a-link.md)` [folder](../docs)\n\n```sh\n# not a heading [x](nowhere.md)\n```\n\n## Two\n\nBody back to [one](guide.md#one).\n\n### Deep `inside`\n\nEnd.\n";

#[test]
fn a_guide_is_cut_into_pages_and_its_links_follow() {
    let files = built(SPLIT, &[("docs/guide.md", GUIDE), ("docs/pic.png", "")]).unwrap();
    let (main, out) = (&files["Main.md"], &files["Taken-Out.md"]);
    let wiki = "https://github.com/theHamdiz/mandara/wiki";
    assert!(main.contains(&format!("[two]({wiki}/Taken-Out)")), "{main}");
    assert!(main.contains(&format!("[deep]({wiki}/Taken-Out#deep-inside)")), "{main}");
    assert!(main.contains("![p](https://raw.githubusercontent.com/theHamdiz/mandara/main/docs/pic.png)"), "{main}");
    assert!(main.contains("[folder](https://github.com/theHamdiz/mandara/tree/main/docs)"), "{main}");
    assert!(main.contains("`[not](a-link.md)`") && main.contains("# not a heading [x](nowhere.md)"), "code stays as written");
    assert!(!main.contains("# Guide") && !main.contains("## Two"));
    // The page is the section: its name is the title, what's inside moves up.
    assert!(!out.contains("## Two") && out.contains("\n## Deep `inside`\n"), "{out}");
    assert!(out.contains(&format!("[one]({wiki}/Main#one)")), "{out}");
}

#[test]
fn a_link_that_leads_nowhere_and_a_renamed_heading_are_errors() {
    let dead = built(SPLIT, &[("docs/guide.md", "# G\n\n[x](gone.md)\n\n## Two\n")]).unwrap_err();
    assert!(dead.contains("gone.md leads nowhere"), "{dead}");
    let anchor = built(SPLIT, &[("docs/guide.md", "# G\n\n[x](#gone)\n\n## Two\n")]).unwrap_err();
    assert!(anchor.contains("no heading #gone"), "{anchor}");
    let renamed = built(SPLIT, &[("docs/guide.md", "# G\n\n## Three\n")]).unwrap_err();
    assert!(renamed.contains("no heading \"Two\""), "{renamed}");
}

#[test]
fn anchors_are_githubs() {
    let slugs: Vec<String> = markdown::headings("## Side bars (`[side_bars]`)\n## Look & feel\n## GTK apps, including X\n## Look & feel\n## Studio’s own look\n").into_iter().map(|h| h.slug).collect();
    assert_eq!(slugs, ["side-bars-side_bars", "look--feel", "gtk-apps-including-x", "look--feel-1", "studios-own-look"]);
    let numbered: Vec<String> = markdown::headings("## Foo\n## Foo-1\n## Foo\n## Foo\n").into_iter().map(|h| h.slug).collect();
    assert_eq!(numbered, ["foo", "foo-1", "foo-2", "foo-3"], "a number another heading has is passed over");
}

#[test]
fn comments_in_code_never_become_headings() {
    let text = "### Setup\n\n```sh\n# comment\n```\n\n### After\n";
    assert_eq!(markdown::shift_headings(text, -1), "## Setup\n\n```sh\n# comment\n```\n\n## After\n");
}

#[test]
fn only_its_own_pages_are_replaced() {
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("Old.md"), format!("{MARK} from x -->\n")).unwrap();
    std::fs::write(out.path().join("Mine.md"), "written by hand\n").unwrap();
    let files = BTreeMap::from([("New.md".to_owned(), format!("{MARK} from x -->\n"))]);
    assert_eq!(write(&files, out.path()).unwrap(), 1);
    assert_eq!(write(&files, out.path()).unwrap(), 0, "nothing changed");
    let names: BTreeSet<String> = std::fs::read_dir(out.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["Mine.md", "New.md"].map(String::from).into());
}

#[test]
fn a_page_written_by_hand_is_never_overwritten() {
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("Install.md"), "written by hand\n").unwrap();
    std::fs::write(out.path().join(HOME), "Welcome!\n").unwrap();
    let files = BTreeMap::from([(HOME.to_owned(), format!("{MARK} -->\n")), ("Install.md".to_owned(), format!("{MARK} from x -->\n"))]);
    let refused = write(&files, out.path()).unwrap_err();
    assert!(refused.contains("Install.md"), "{refused}");
    assert_eq!(std::fs::read_to_string(out.path().join("Install.md")).unwrap(), "written by hand\n");
    assert_eq!(std::fs::read_to_string(out.path().join(HOME)).unwrap(), "Welcome!\n", "nothing is written when one page is refused");
    // The page that creates the wiki is always saved by hand first.
    std::fs::remove_file(out.path().join("Install.md")).unwrap();
    assert_eq!(write(&files, out.path()).unwrap(), 2);
}

#[test]
fn a_guide_the_plan_leaves_out_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("docs")).unwrap();
    for name in ["guide.md", "README.md", "picture.png"] {
        std::fs::write(root.path().join("docs").join(name), "").unwrap();
    }
    covers_every_guide(&plan_of(SPLIT), root.path()).unwrap();
    std::fs::write(root.path().join("docs/new-guide.md"), "").unwrap();
    let missing = covers_every_guide(&plan_of(SPLIT), root.path()).unwrap_err();
    assert!(missing.contains("docs/new-guide.md"), "{missing}");
}

/// Every guide is in the wiki, whole, and every link in it leads somewhere.
#[test]
fn the_wiki_holds_every_guide_and_every_link_works() {
    let plan = plan().unwrap();
    let files = build(&plan, &crate::root()).unwrap();
    covers_every_guide(&plan, &crate::root()).unwrap();
    let mut titles = BTreeSet::new();
    for page in pages(&plan) {
        assert!(titles.insert(page.slug().to_lowercase()), "{} twice", page.title);
        assert!(page.title.chars().all(|c| c.is_ascii_alphanumeric() || c == ' '), "{}: the address is made from the title", page.title);
        let text = &files[&format!("{}.md", page.slug())];
        assert!(text.len() > 600, "{} is nearly empty", page.title);
    }
    // Links between pages lead to pages and headings that exist.
    let wiki = format!("{REPO}/wiki");
    for (name, text) in &files {
        markdown::map_links(text, &mut |target| {
            if let Some(path) = target.url.strip_prefix(&wiki).filter(|p| !p.is_empty()) {
                let (page, anchor) = path[1..].split_once('#').map_or((&path[1..], None), |(p, a)| (p, Some(a)));
                let text = files.get(&format!("{page}.md")).unwrap_or_else(|| panic!("{name}: {path}"));
                if let Some(anchor) = anchor {
                    assert!(markdown::headings(text).iter().any(|h| h.slug == anchor), "{name}: {path}");
                }
            }
            Ok(None)
        })
        .unwrap();
    }
}
