//! What search engines, chat apps and language models read: titles,
//! descriptions, sharing cards, structured data, the sitemap and llms.txt.

use std::collections::BTreeSet;

use serde_json::Value;

use super::{has_class, homepage, text_of};
use crate::cards::{Page, SIZE, pages};

const SITE: &str = "https://mandara.sh";

fn listed() -> Vec<Page> {
    pages(&crate::root().join("_config.yml")).unwrap()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(crate::root().join(path)).unwrap()
}

/// Where Pages serves a Markdown file.
fn address(source: Option<&str>) -> String {
    match source {
        None => format!("{SITE}/"),
        Some("docs/README.md") => format!("{SITE}/docs/"),
        Some(source) => format!("{SITE}/{}.html", source.strip_suffix(".md").unwrap()),
    }
}

#[test]
fn every_guide_has_its_own_title_description_and_card() {
    let pages = listed();
    let sources: BTreeSet<_> = pages.iter().filter_map(|p| p.source.clone()).collect();
    for entry in std::fs::read_dir(crate::root().join("docs")).unwrap().flatten() {
        let name = format!("docs/{}", entry.file_name().to_string_lossy());
        assert!(!name.ends_with(".md") || sources.contains(&name), "{name}: add it to _config.yml");
    }
    let unique = |of: fn(&Page) -> &str| pages.iter().map(of).collect::<BTreeSet<_>>().len() == pages.len();
    assert!(unique(|p| &p.title) && unique(|p| &p.description) && unique(|p| &p.card));
    for page in &pages {
        let name = &page.card;
        if let Some(source) = &page.source {
            assert!(crate::root().join(source).is_file(), "{source} is gone");
            // What a search result shows before it cuts the text.
            assert!(page.title.chars().count() <= 48, "{name}: long title");
            assert!((90..=160).contains(&page.description.chars().count()), "{name}: description length");
        }
        if let Some(picture) = &page.picture {
            assert!(crate::root().join("docs/screenshots").join(picture).is_file(), "{name}: {picture}");
        }
        let card = crate::root().join(format!("assets/cards/{name}.jpg"));
        let bytes = std::fs::read(&card).unwrap_or_else(|_| panic!("{name}: run `cargo xtask cards {name}`"));
        assert!(bytes.len() < 300 * 1024, "{name}: WhatsApp skips cards over 300 KB");
        assert_eq!(image::image_dimensions(&card).unwrap(), SIZE, "{name}");
    }
    let cards = std::fs::read_dir(crate::root().join("assets/cards")).unwrap().count();
    assert_eq!(cards, pages.len(), "assets/cards has a card no page uses");
}

#[test]
fn the_sitemap_lists_every_page_and_robots_names_it() {
    let source = read("sitemap.xml");
    let sitemap = roxmltree::Document::parse(&source).unwrap();
    // Every element is in the sitemap's namespace, so only the name counts.
    let mut listed_there: Vec<_> = sitemap.descendants().filter(|n| n.tag_name().name() == "loc").map(text_of).collect();
    let mut expected: Vec<_> = listed().iter().map(|p| address(p.source.as_deref())).collect();
    listed_there.sort();
    expected.sort();
    assert_eq!(listed_there, expected);
    let robots = read("robots.txt");
    assert!(robots.lines().any(|line| line == format!("Sitemap: {SITE}/sitemap.xml")));
    assert!(!robots.contains("Disallow"));
}

/// GitHub's builder gives Markdown its layout by itself, but not HTML.
#[test]
fn a_missing_address_gets_the_site_s_own_page() {
    let page = read("404.html");
    let front = page.split("---").nth(1).unwrap();
    assert!(front.lines().any(|line| line == "layout: default") && front.lines().any(|line| line == "permalink: /404.html"));
}

#[test]
fn language_models_get_every_guide_at_an_address_that_exists() {
    let pages = listed();
    let known: BTreeSet<_> = pages.iter().map(|p| address(p.source.as_deref())).collect();
    let index = read("llms.txt");
    for link in index.split(&format!("({SITE}/")).skip(1) {
        let path = link.split(')').next().unwrap();
        let (file, section) = path.split_once('#').map_or((path, None), |(file, section)| (file, Some(section)));
        assert!(known.contains(&format!("{SITE}/{file}")) || crate::root().join(file).is_file(), "{path}");
        if let Some(section) = section {
            let guide = read(&file.replace(".html", ".md"));
            assert!(crate::wiki::markdown::headings(&guide).iter().any(|h| h.slug == section), "{path}: no such section");
        }
    }
    let full = read("llms-full.txt");
    for source in pages.iter().filter_map(|p| p.source.as_deref()) {
        // The index of guides and the history of releases aren't guides.
        if !["docs/README.md", "CHANGELOG.md"].contains(&source) {
            assert!(full.contains(&format!("{{% include_relative {source} %}}")), "llms-full.txt: {source}");
        }
    }
    // The site's builder reads these too, so none may hold its braces.
    let example = "plugins/examples/quick-controls";
    let mut code = vec!["crates/mandara-plugins/wit/plugin.wit".to_string(), format!("{example}/plugin.toml"), format!("{example}/Cargo.toml")];
    let files = std::fs::read_dir(crate::root().join(example).join("src")).unwrap();
    code.extend(files.map(|f| format!("{example}/src/{}", f.unwrap().file_name().to_string_lossy())));
    code.extend(["plugin.toml", "Cargo.toml", "src/lib.rs"].map(|file| format!("plugins/examples/code-scanner/{file}")));
    for source in code {
        assert!(full.contains(&format!("{{% include_relative {source} %}}")), "llms-full.txt: {source}");
        let text = read(&source);
        assert!(!text.contains("{{") && !text.contains("{%"), "{source}: braces the site's builder would read");
    }
}

/// Liquid in an example is text for the reader, never for the site's builder.
#[test]
fn examples_keep_their_braces() {
    for source in listed().into_iter().filter_map(|p| p.source) {
        let mut raw = false;
        for (number, line) in read(&source).lines().enumerate() {
            match line {
                "<!-- {% raw %} -->" => raw = true,
                "<!-- {% endraw %} -->" => raw = false,
                _ => assert!(raw || !(line.contains("{{") || line.contains("{%")), "{source}:{}", number + 1),
            }
        }
        assert!(!raw, "{source}");
    }
}

#[test]
fn the_homepage_describes_itself_the_same_way_everywhere() {
    let source = homepage();
    let page = roxmltree::Document::parse(&source).unwrap();
    let meta = |key: &str| {
        page.descendants()
            .find(|n| n.has_tag_name("meta") && [n.attribute("name"), n.attribute("property")].contains(&Some(key)))
            .and_then(|n| n.attribute("content"))
            .unwrap_or_else(|| panic!("{key}"))
    };
    let title = text_of(page.descendants().find(|n| n.has_tag_name("title")).unwrap());
    assert!(title.contains("Mandara") && title.contains("Wayland") && title.chars().count() <= 60, "{title}");
    assert!((90..=160).contains(&meta("description").chars().count()));
    assert_eq!(meta("og:url"), format!("{SITE}/"));
    assert_eq!(meta("og:image"), format!("{SITE}/assets/cards/home.jpg"));
    assert_eq!((meta("og:image:width"), meta("og:image:height")), ("1200", "630"));
    assert!(!meta("og:image:alt").is_empty());
    assert_eq!(meta("twitter:card"), "summary_large_image");

    let data = page.descendants().find(|n| n.attribute("type") == Some("application/ld+json")).unwrap();
    let data: Value = serde_json::from_str(&text_of(data)).unwrap();
    let node = |kind: &str| data["@graph"].as_array().unwrap().iter().find(|n| n["@type"] == kind).unwrap_or_else(|| panic!("{kind}"));
    let app = node("SoftwareApplication");
    assert_eq!(app["description"], meta("description"));
    assert_eq!(app["offers"]["price"], "0");
    // A search engine must find the same words on the page.
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown: Vec<_> = page
        .descendants()
        .filter(|n| has_class(*n, "question"))
        .map(|n| {
            let part = |tag: &str| words(&text_of(n.children().find(|c| c.has_tag_name(tag)).unwrap()));
            (part("dt"), part("dd"))
        })
        .collect();
    let marked: Vec<_> = node("FAQPage")["mainEntity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| (words(q["name"].as_str().unwrap()), words(q["acceptedAnswer"]["text"].as_str().unwrap())))
        .collect();
    assert_eq!(marked, shown);
    // Every file of ours that the data points at.
    let text = data.to_string();
    for link in text.split(&format!("\"{SITE}/")).skip(1) {
        let path = link.split('"').next().unwrap();
        if path.contains('.') {
            let source = path.strip_suffix(".html").map(|p| format!("{p}.md"));
            assert!(crate::root().join(source.as_deref().unwrap_or(path)).is_file(), "{path}");
        }
    }
}
