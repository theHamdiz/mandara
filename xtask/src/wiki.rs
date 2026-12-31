//! `cargo xtask wiki --out DIR`: the GitHub wiki, built from the guides.
//!
//! The guides in `docs/` stay the only text anyone edits. `wiki/plan.toml`
//! says which headings make up which page; this module cuts the guides along
//! them, points every link and picture at the right place and writes the
//! home page, the sidebar and the footer around them. A link that leads
//! nowhere is an error, so the test below also guards the guides.

pub(crate) mod markdown;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::{Result, opt};
use markdown::{Heading, Target};

const REPO: &str = "https://github.com/theHamdiz/mandara";
/// Pictures are served from the repository, not copied into the wiki.
const RAW: &str = "https://raw.githubusercontent.com/theHamdiz/mandara/main";
/// First line of every page this command wrote: only those are replaced or
/// removed, so `--out` can never delete anything else.
const MARK: &str = "<!-- Built by `cargo xtask wiki`";
/// The index the wiki's own home page stands in for.
const INDEX: &str = "docs/README.md";
/// The page whose first version is always saved by hand: GitHub creates a
/// wiki no other way.
const HOME: &str = "Home.md";
const HOME_INTRO: &str = include_str!("wiki/home.md");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    title: String,
    /// Unfolded in the sidebar.
    #[serde(default)]
    open: bool,
    pages: Vec<Page>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    title: String,
    about: String,
    parts: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    file: String,
    #[serde(default)]
    sections: Vec<String>,
    /// The introduction and every heading no other page takes.
    #[serde(default)]
    rest: bool,
    /// Headings left out (a guide's own table of contents).
    #[serde(default)]
    skip: Vec<String>,
    /// Puts the part under a heading of its own.
    heading: Option<String>,
}

impl Page {
    fn slug(&self) -> String {
        self.title.replace(' ', "-")
    }

    fn url(&self) -> String {
        format!("{REPO}/wiki/{}", self.slug())
    }
}

/// A guide cut at its level 2 and 3 headings. The first piece, without a
/// heading, is the introduction.
struct Source {
    headings: Vec<Heading>,
    pieces: Vec<Piece>,
}

struct Piece {
    /// Index into `headings`; `None` for the introduction.
    heading: Option<usize>,
    level: usize,
    text: String,
    /// The level 2 piece a level 3 one belongs to.
    parent: Option<usize>,
}

impl Source {
    fn new(text: &str) -> Self {
        let headings = markdown::headings(text);
        let mut pieces = vec![Piece { heading: None, level: 1, text: String::new(), parent: None }];
        let (mut next, mut parent) = (0, None);
        for (n, line) in text.split_inclusive('\n').enumerate() {
            if let Some(heading) = headings.get(next).filter(|h| h.line == n) {
                next += 1;
                if heading.level == 1 {
                    continue; // The wiki shows the page's title itself.
                }
                if heading.level <= 3 {
                    let own = pieces.len();
                    if heading.level == 2 {
                        parent = Some(own);
                    }
                    pieces.push(Piece {
                        heading: Some(next - 1),
                        level: heading.level,
                        text: String::new(),
                        parent: parent.filter(|_| heading.level == 3),
                    });
                }
            }
            if let Some(piece) = pieces.last_mut() {
                piece.text.push_str(line);
            }
        }
        Self { headings, pieces }
    }

    fn named(&self, name: &str) -> Option<usize> {
        self.pieces.iter().position(|p| p.heading.is_some_and(|h| self.headings[h].text == name))
    }
}

/// Every page's text before its links are resolved, and where each heading
/// of each guide ended up.
struct Layout<'a> {
    plan: &'a Plan,
    sources: BTreeMap<String, Source>,
    /// Guide, then piece index → page index.
    owner: BTreeMap<String, Vec<Option<usize>>>,
}

impl<'a> Layout<'a> {
    fn new(plan: &'a Plan, read: &dyn Fn(&str) -> Result<String>) -> Result<Self> {
        let mut sources = BTreeMap::new();
        for part in pages(plan).flat_map(|p| &p.parts) {
            if !sources.contains_key(&part.file) {
                sources.insert(part.file.clone(), Source::new(&read(&part.file)?));
            }
        }
        let mut owner: BTreeMap<_, _> = sources.iter().map(|(f, s)| (f.clone(), vec![None; s.pieces.len()])).collect();
        for (i, page) in pages(plan).enumerate() {
            for part in &page.parts {
                for name in &part.sections {
                    let at = sources[&part.file].named(name).ok_or_else(|| format!("{}: \"{}\" has no heading \"{name}\"", part.file, page.title))?;
                    let slot = &mut owner.get_mut(&part.file).ok_or("unread guide")?[at];
                    if slot.replace(i).is_some() {
                        return Err(format!("{}: two pages take \"{name}\"", part.file));
                    }
                }
            }
        }
        // A level 3 heading nobody asked for by name follows its section.
        for (file, source) in &sources {
            let slots = owner.get_mut(file).ok_or("unread guide")?;
            for (at, piece) in source.pieces.iter().enumerate() {
                if let (None, Some(parent)) = (slots[at], piece.parent) {
                    slots[at] = slots[parent];
                }
            }
        }
        for (i, page) in pages(plan).enumerate() {
            for part in page.parts.iter().filter(|p| p.rest) {
                let source = &sources[&part.file];
                let slots = owner.get_mut(&part.file).ok_or("unread guide")?;
                for (at, slot) in slots.iter_mut().enumerate() {
                    let skipped = source.pieces[at].heading.is_some_and(|h| part.skip.contains(&source.headings[h].text));
                    if slot.is_none() && !skipped {
                        *slot = Some(i);
                    }
                }
            }
        }
        Ok(Self { plan, sources, owner })
    }

    /// One part of a page with its headings at the levels the page needs.
    fn part(&self, page: usize, part: &Part) -> String {
        let source = &self.sources[&part.file];
        let owned: Vec<usize> = (0..source.pieces.len()).filter(|&at| self.owner[&part.file][at] == Some(page)).collect();
        // A page that is one whole section carries its name already.
        let alone = !part.rest && part.sections.len() == 1;
        let mut out = String::new();
        if let Some(heading) = &part.heading {
            let _ = writeln!(out, "\n## {heading}\n");
        }
        for at in owned {
            let piece = &source.pieces[at];
            let named = piece.heading.is_some_and(|h| part.sections.contains(&source.headings[h].text));
            let level = if named || alone { 2 } else { piece.level };
            let deeper = usize::from(part.heading.is_some());
            let shift = level as isize - piece.level as isize + deeper as isize;
            let text = if named && alone { piece.text.split_once('\n').map_or("", |(_, rest)| rest) } else { &piece.text };
            out.push_str(&markdown::shift_headings(text, shift));
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }

    /// Where `anchor` of `file` is in the wiki; `None` when no page has it.
    fn find(&self, file: &str, anchor: Option<&str>, bodies: &[String]) -> Result<Option<String>> {
        let Some(source) = self.sources.get(file) else { return Ok(None) };
        let all: Vec<&Page> = pages(self.plan).collect();
        let main = self.owner[file][0];
        let Some(anchor) = anchor.filter(|a| !a.is_empty()) else { return Ok(main.map(|i| all[i].url())) };
        let heading = source.headings.iter().position(|h| h.slug == anchor).ok_or_else(|| format!("{file} has no heading #{anchor}"))?;
        // Headings above a piece's own level sit inside the piece before.
        let at = source.pieces.iter().rposition(|p| p.heading.is_some_and(|h| h <= heading)).unwrap_or(0);
        let Some(page) = self.owner[file][at] else { return Ok(None) };
        let url = all[page].url();
        let text = &source.headings[heading].text;
        // The same words may head two sections of a page: count them.
        let before = source.headings[..heading]
            .iter()
            .enumerate()
            .filter(|(h, other)| {
                let at = source.pieces.iter().rposition(|p| p.heading.is_some_and(|own| own <= *h)).unwrap_or(0);
                other.text == *text && self.owner[file][at] == Some(page)
            })
            .count();
        let slug = markdown::headings(&bodies[page]).into_iter().filter(|h| h.text == *text).nth(before).map(|h| h.slug);
        Ok(Some(slug.map_or_else(|| url.clone(), |slug| format!("{url}#{slug}"))))
    }
}

fn pages(plan: &Plan) -> impl Iterator<Item = &Page> {
    plan.groups.iter().flat_map(|g| &g.pages)
}

/// `docs/../PLUGINS.md` → `PLUGINS.md`; `None` when it leaves the repository.
fn normal(path: &Path) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name.to_string_lossy().into_owned()),
            Component::ParentDir => {
                out.pop()?;
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out.join("/"))
}

fn is_picture(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| ["png", "webp", "svg", "jpg", "gif"].iter().any(|p| e.eq_ignore_ascii_case(p)))
}

/// The whole wiki as file name → text.
fn build(plan: &Plan, root: &Path) -> Result<BTreeMap<String, String>> {
    let read = |file: &str| std::fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"));
    let layout = Layout::new(plan, &read)?;
    let all: Vec<&Page> = pages(plan).collect();
    let bodies: Vec<String> = all.iter().enumerate().map(|(i, page)| page.parts.iter().map(|part| layout.part(i, part)).collect()).collect();

    let resolve = |file: &str, target: Target<'_>| -> Result<Option<String>> {
        let Target { url, picture } = target;
        if url.contains("://") || url.starts_with("mailto:") || url.starts_with("//") {
            return Ok(None);
        }
        let (path, anchor) = url.split_once('#').map_or((url, None), |(p, a)| (p, Some(a)));
        let path = if path.is_empty() {
            file.to_owned()
        } else {
            let folder = Path::new(file).parent().unwrap_or(Path::new(""));
            normal(&folder.join(path)).ok_or_else(|| format!("{file}: {url} leaves the repository"))?
        };
        if path == INDEX {
            return Ok(Some(format!("{REPO}/wiki")));
        }
        if let Some(found) = layout.find(&path, anchor, &bodies).map_err(|e| format!("{file}: {url}: {e}"))? {
            return Ok(Some(found));
        }
        let kind = match std::fs::metadata(root.join(&path)) {
            Ok(meta) if meta.is_dir() => "tree",
            Ok(_) => "blob",
            Err(_) => return Err(format!("{file}: {url} leads nowhere")),
        };
        if picture || is_picture(&path) {
            return Ok(Some(format!("{RAW}/{path}")));
        }
        Ok(Some(format!("{REPO}/{kind}/main/{path}{}", anchor.map(|a| format!("#{a}")).unwrap_or_default())))
    };

    let mut files = BTreeMap::new();
    for (i, page) in all.iter().enumerate() {
        let mut text = format!("{MARK} from {} -->\n\n", sources_of(page).join(" and "));
        for part in &page.parts {
            let body = layout.part(i, part);
            text.push_str(&markdown::map_links(&body, &mut |target| resolve(&part.file, target))?);
        }
        let mut text = markdown::tidy(&text);
        let beside = |at: Option<usize>, arrow: fn(&Page) -> String| at.and_then(|at| all.get(at)).map(|p| arrow(p));
        let links: Vec<String> = [
            beside(i.checked_sub(1), |p| format!("← [{}]({})", p.title, p.url())),
            beside(Some(i + 1), |p| format!("[{}]({}) →", p.title, p.url())),
        ]
        .into_iter()
        .flatten()
        .collect();
        let sources: Vec<String> = sources_of(page).iter().map(|f| format!("[{f}]({REPO}/blob/main/{f})")).collect();
        let _ = write!(text, "\n---\n\n{}\n\n<sub>Text from {}. Improve it there and this page follows.</sub>\n", links.join(" · "), sources.join(" and "));
        files.insert(format!("{}.md", page.slug()), text);
    }
    files.insert(HOME.into(), home(plan, &resolve)?);
    files.insert("_Sidebar.md".into(), sidebar(plan));
    files.insert("_Footer.md".into(), footer());
    Ok(files)
}

fn sources_of(page: &Page) -> Vec<&str> {
    let mut files: Vec<&str> = page.parts.iter().map(|p| p.file.as_str()).collect();
    files.dedup();
    files
}

fn home(plan: &Plan, resolve: &dyn Fn(&str, Target<'_>) -> Result<Option<String>>) -> Result<String> {
    let mut text = format!("{MARK} -->\n\n");
    // Its links are written as if the introduction sat beside the guides.
    text.push_str(&markdown::map_links(HOME_INTRO, &mut |target| resolve(INDEX, target))?);
    for group in &plan.groups {
        let _ = write!(text, "\n## {}\n\n| Page | What's in it |\n|---|---|\n", group.title);
        for page in &group.pages {
            let _ = writeln!(text, "| [{}]({}) | {} |", page.title, page.url(), page.about);
        }
    }
    Ok(text)
}

fn sidebar(plan: &Plan) -> String {
    let mut text = format!("{MARK} -->\n\n**[Home]({REPO}/wiki)**\n");
    for group in &plan.groups {
        let _ = write!(text, "\n<details{}>\n<summary><b>{}</b></summary>\n\n", if group.open { " open" } else { "" }, group.title);
        for page in &group.pages {
            let _ = writeln!(text, "- [{}]({})", page.title, page.url());
        }
        text.push_str("\n</details>\n");
    }
    text
}

fn footer() -> String {
    format!(
        "{MARK} -->\n\n[Website](https://mandara.sh/) · [Releases]({REPO}/releases) · [Report an issue]({REPO}/issues/new/choose) · [Discussions]({REPO}/discussions) · [Discord](https://discord.gg/kPBaS2reQ3)\n\n<sub>This wiki is built from the [guides in the repository]({REPO}/tree/main/docs). Changes made here are replaced; edit the guides instead.</sub>\n"
    )
}

/// Every guide has to be in the plan whole, so a new one can't be forgotten.
fn covers_every_guide(plan: &Plan, root: &Path) -> Result<()> {
    let whole: Vec<&str> = pages(plan).flat_map(|p| &p.parts).filter(|p| p.rest).map(|p| p.file.as_str()).collect();
    for entry in std::fs::read_dir(root.join("docs")).map_err(|e| format!("docs: {e}"))? {
        let name = format!("docs/{}", entry.map_err(|e| format!("docs: {e}"))?.file_name().to_string_lossy());
        if name.ends_with(".md") && name != INDEX && !whole.contains(&name.as_str()) {
            return Err(format!("{name} is missing from wiki/plan.toml"));
        }
    }
    Ok(())
}

/// Replaces the pages this command wrote before; any other file stays, and
/// one in the way of a page is an error before anything is written.
fn write(files: &BTreeMap<String, String>, out: &Path) -> Result<usize> {
    let err = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(out).map_err(|e| err(out, e))?;
    for name in files.keys().filter(|name| *name != HOME) {
        let path = out.join(name);
        if path.exists() && !std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with(MARK)) {
            return Err(format!("{} was written by hand: rename it, or move its text into the guides", path.display()));
        }
    }
    for entry in std::fs::read_dir(out).map_err(|e| err(out, e))?.flatten() {
        let path = entry.path();
        let gone = path.extension().is_some_and(|e| e == "md") && !files.contains_key(&*entry.file_name().to_string_lossy());
        if gone && std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with(MARK)) {
            std::fs::remove_file(&path).map_err(|e| err(&path, e))?;
        }
    }
    let mut changed = 0;
    for (name, text) in files {
        let path = out.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == *text) {
            continue;
        }
        std::fs::write(&path, text).map_err(|e| err(&path, e))?;
        changed += 1;
    }
    Ok(changed)
}

fn plan() -> Result<Plan> {
    toml::from_str(include_str!("wiki/plan.toml")).map_err(|e| format!("wiki/plan.toml: {e}"))
}

pub fn wiki(args: &[String]) -> Result<()> {
    let out = PathBuf::from(opt(args, "--out").ok_or("wiki needs --out DIR (a checkout of the wiki, or any folder)")?);
    let (plan, root) = (plan()?, crate::root());
    covers_every_guide(&plan, &root)?;
    let files = build(&plan, &root)?;
    let changed = write(&files, &out)?;
    println!("wiki: {} files in {}, {changed} changed", files.len(), out.display());
    Ok(())
}
