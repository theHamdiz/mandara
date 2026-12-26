//! Keep the README's visual layout and feature coverage when editing its copy.

use sha2::{Digest as _, Sha256};

fn readme() -> String {
    std::fs::read_to_string(crate::root().join("README.md")).unwrap()
}

#[test]
fn the_readme_keeps_its_images_badges_and_gallery_layout() {
    let source = readme();
    let mut tags = Vec::new();
    for (start, _) in source.match_indices('<') {
        let Some(end) = source[start..].find('>') else {
            continue;
        };
        let tag = &source[start..=start + end];
        let name = tag
            .trim_start_matches('<')
            .trim_start_matches('/')
            .split([' ', '\t', '\n', '/', '>'])
            .next()
            .unwrap();
        if [
            "p", "picture", "source", "img", "br", "sub", "b", "i", "table", "tr", "td", "a",
            "code",
        ]
        .contains(&name)
        {
            tags.push(tag);
        }
    }
    // Includes source URLs, alt text, scheme variants, cell widths and tag order.
    // Update only when a deliberate visual change has been reviewed.
    assert_eq!(
        format!("{:x}", Sha256::digest(tags.join("\n"))),
        "581b2e76614bbae6dcb42e99a3921f443b562e5df4cb896b24b2804696e09a5a"
    );
}

fn section<'a>(source: &'a str, heading: &str) -> &'a str {
    source
        .split_once(&format!("## {heading}\n"))
        .unwrap()
        .1
        .split("\n## ")
        .next()
        .unwrap()
}

#[test]
fn the_readme_keeps_its_feature_lists_and_key_capabilities() {
    let source = readme();
    let detailed = section(&source, "What sets Mandara apart");
    let numbered: Vec<_> = detailed
        .lines()
        .filter_map(|line| line.split_once(". **"))
        .filter_map(|(number, _)| number.parse::<usize>().ok())
        .collect();
    assert_eq!(numbered, (1..=6).collect::<Vec<_>>());
    assert_eq!(
        section(&source, "Why you'll like it")
            .lines()
            .filter(|line| line.starts_with("- **"))
            .count(),
        4
    );
    assert_eq!(
        section(&source, "At a glance")
            .lines()
            .filter(|line| line.starts_with("| **"))
            .count(),
        10
    );
    let lower = source
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    for feature in [
        "dynamic island",
        "on-screen displays",
        "offline ocr",
        "polkit",
        "clipboard",
        "all displays",
        "panel images",
        "profiles",
        "20 bar presets",
        "34 pages",
        "111 built-in plugins",
        "webassembly",
        "natural language",
        "backups",
        "app permissions",
        "btrfs",
        "helium",
        "celluloid",
        "rufin",
        "ghostty",
        "gtk 3/4",
        "qt 5/6",
        "kvantum",
        "zed",
        "kitty",
        "foot",
        "alacritty",
        "btop",
        "cava",
        "tmux",
        "zellij",
        "spicetify",
        "grub",
        "limine",
        "refind",
        "plymouth",
        "nixos",
        "freebsd",
        "steamos",
        "hijri",
        "eastern arabic",
        "yasser al-dossary",
        "abdulrashid sufi",
        "abdul basit abdul samad",
    ] {
        assert!(lower.contains(feature), "missing feature: {feature}");
    }
}

/// Where the documentation's pictures live.
const SCREENSHOTS: &str = "docs/screenshots";

#[test]
fn every_picture_is_a_dark_and_light_pair() {
    let names: std::collections::BTreeSet<String> = std::fs::read_dir(crate::root().join(SCREENSHOTS))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let alone: Vec<&String> = names
        .iter()
        .filter(|name| {
            let (stem, ext) = name.rsplit_once('.').unwrap();
            match stem.strip_suffix("-light") {
                Some(base) => !names.contains(&format!("{base}.{ext}")) && !names.contains(&format!("{base}-dark.{ext}")),
                None => !names.contains(&format!("{}-light.{ext}", stem.strip_suffix("-dark").unwrap_or(stem))),
            }
        })
        .collect();
    assert!(alone.is_empty(), "without a partner: {alone:#?}");
}

#[test]
fn every_page_follows_the_readers_colour_scheme() {
    let root = crate::root();
    let mut pages = vec![root.join("README.md"), root.join("index.html")];
    pages.extend(std::fs::read_dir(root.join("docs")).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "md")));
    let mut fixed = Vec::new();
    for page in pages {
        let text = std::fs::read_to_string(&page).unwrap();
        for (at, tag) in text.match_indices("<img ") {
            let rest = &text[at..at + text[at..].find('>').unwrap()];
            // Pictures of the shell only: not badges, icons or the generator's samples.
            let Some(name) = rest.split_once("screenshots/").map(|(_, rest)| rest.split('"').next().unwrap()).filter(|name| !name.contains('/')) else { continue };
            let before = &text[..at];
            let open = before.rfind("<picture").filter(|open| before.rfind("</picture").is_none_or(|close| close < *open));
            if !open.is_some_and(|open| before[open..].contains("prefers-color-scheme: light")) {
                fixed.push(format!("{}: {tag}{name}", page.display()));
            }
        }
    }
    assert!(fixed.is_empty(), "shown in one colour scheme only: {fixed:#?}");
}
