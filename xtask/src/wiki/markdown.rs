//! The little Markdown the wiki needs: headings with GitHub's anchors, and
//! links outside code.

use std::collections::BTreeMap;

use crate::Result;

#[derive(Debug, PartialEq)]
pub struct Heading {
    pub line: usize,
    pub level: usize,
    /// Without its markup.
    pub text: String,
    /// GitHub's anchor, numbered when the words repeat.
    pub slug: String,
}

/// A link or picture address found in the text.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub url: &'a str,
    /// It is drawn, not followed.
    pub picture: bool,
}

/// Follows fenced code from line to line.
#[derive(Default)]
struct Fence(Option<(char, usize)>);

impl Fence {
    /// Whether this line is code or a fence.
    fn holds(&mut self, line: &str) -> bool {
        let line = line.trim();
        let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |mark| line.chars().take_while(|c| *c == mark).count());
        match (self.0, mark) {
            (Some((open, length)), Some(mark)) if mark == open && run >= length && line.len() == run => {
                self.0 = None;
                true
            }
            (Some(_), _) => true,
            // Backticks after the run would make it inline code.
            (None, Some(mark)) if run >= 3 && !(mark == '`' && line[run..].contains('`')) => {
                self.0 = Some((mark, run));
                true
            }
            (None, _) => false,
        }
    }
}

fn level(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    ((1..=6).contains(&level) && line[level..].starts_with(' ')).then_some(level)
}

/// `Side bars (`[side_bars]`)` → `Side bars ([side_bars])`; a link keeps its words.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text.trim();
    while let Some(c) = rest.chars().next() {
        if c == '[' && let Some((words, after)) = rest[1..].split_once("](") && !words.contains(']') && let Some((_, after)) = after.split_once(')') {
            out.push_str(&plain(words));
            rest = after;
            continue;
        }
        if !matches!(c, '`' | '*') {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn slug(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || matches!(c, '-' | '_') => Some(c),
            _ => None,
        })
        .collect()
}

pub fn headings(text: &str) -> Vec<Heading> {
    let (mut fence, mut seen) = (Fence::default(), BTreeMap::<String, usize>::new());
    let mut out = Vec::new();
    for (line, content) in text.lines().enumerate() {
        if fence.holds(content) {
            continue;
        }
        let Some(level) = level(content) else { continue };
        let words = plain(&content[level..]);
        let base = slug(&words);
        let mut slug = base.clone();
        while seen.contains_key(&slug) {
            let count = seen.entry(base.clone()).or_default();
            *count += 1;
            slug = format!("{base}-{count}");
        }
        seen.insert(slug.clone(), 0);
        out.push(Heading { line, level, text: words, slug });
    }
    out
}

pub fn shift_headings(text: &str, by: isize) -> String {
    let mut fence = Fence::default();
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        // The fence has to see every line, not only those that look like headings.
        let code = fence.holds(line);
        match level(line).filter(|_| !code) {
            Some(level) => {
                out.push_str(&"#".repeat(level.saturating_add_signed(by).clamp(2, 6)));
                out.push_str(&line[level..]);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// Rewrites the address of every link and picture outside code. `map`
/// returns `None` to leave one as it is.
pub fn map_links(text: &str, map: &mut dyn FnMut(Target<'_>) -> Result<Option<String>>) -> Result<String> {
    let mut fence = Fence::default();
    let mut out = String::with_capacity(text.len());
    let mut open = String::new();
    // Links may wrap over lines, fences may not: rewrite the text between them.
    for line in text.split_inclusive('\n') {
        if fence.holds(line) {
            links(&open, &mut out, map)?;
            open.clear();
            out.push_str(line);
        } else {
            open.push_str(line);
        }
    }
    links(&open, &mut out, map)?;
    Ok(out)
}

fn links(text: &str, out: &mut String, map: &mut dyn FnMut(Target<'_>) -> Result<Option<String>>) -> Result<()> {
    const ATTRIBUTES: [(&str, bool); 3] = [(" href=\"", false), (" src=\"", true), (" srcset=\"", true)];
    let mut rest = text;
    // Whether each open bracket began a picture.
    let mut brackets: Vec<bool> = Vec::new();
    let mut last = ' ';
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            let run = rest.bytes().take_while(|b| *b == b'`').count();
            // Code spans end at a run of the same length, in the same paragraph.
            let paragraph = rest.find("\n\n").unwrap_or(rest.len());
            let end = closing(&rest[run..paragraph.max(run)], run).map_or(run, |end| run + end + run);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            last = '`';
            continue;
        }
        if c == '[' {
            brackets.push(last == '!');
        }
        let found = if c == ']' {
            let picture = brackets.pop().unwrap_or(false);
            rest.starts_with("](").then_some((2, ')', picture))
        } else {
            ATTRIBUTES.iter().find(|(name, _)| rest.starts_with(name)).map(|(name, picture)| (name.len(), '"', *picture))
        };
        if let Some((skip, close, picture)) = found && let Some(end) = rest[skip..].find(close) {
            let inside = &rest[skip..skip + end];
            // An address may carry a title or a size after a space.
            let url = inside.split_whitespace().next().unwrap_or_default();
            out.push_str(&rest[..skip]);
            match map(Target { url, picture })? {
                Some(new) => out.push_str(&inside.replacen(url, &new, 1)),
                None => out.push_str(inside),
            }
            rest = &rest[skip + end..];
            last = ' ';
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
        last = c;
    }
    Ok(())
}

fn closing(text: &str, run: usize) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = text[at..].find('`') {
        let start = at + found;
        let length = text[start..].bytes().take_while(|b| *b == b'`').count();
        if length == run {
            return Some(start);
        }
        at = start + length;
    }
    None
}

/// No more than one empty line between paragraphs, code left alone.
pub fn tidy(text: &str) -> String {
    let mut fence = Fence::default();
    let mut out = String::with_capacity(text.len());
    let mut empty = false;
    for line in text.lines() {
        let blank = !fence.holds(line) && line.trim().is_empty();
        if !(blank && empty) {
            out.push_str(line);
            out.push('\n');
        }
        empty = blank;
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}
