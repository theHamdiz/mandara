//! The status lines a dwl without patches writes.
//!
//! After every change dwl writes one block per output, a line per fact, each
//! starting with the output's name:
//!
//! ```text
//! eDP-1 title ~
//! eDP-1 appid foot
//! eDP-1 fullscreen 0
//! eDP-1 floating 0
//! eDP-1 selmon 1
//! eDP-1 tags 5 1 1 0
//! eDP-1 layout []=
//! ```
//!
//! `tags` has four masks: tags with windows, tags shown, the focused
//! window's tags and tags with an urgent window. Without a focused window
//! the first four facts are empty.
//!
//! dwl writes without waiting (0.7 and later), so a full pipe can cost it
//! lines or the end of one, and a window's title may itself contain line
//! breaks and imitate a status line. A line that doesn't parse is skipped,
//! and an output's block counts only with its closing `layout` line: dwl's
//! own lines always come after the title, so they have the last word.
//!
//! A title can also invent outputs. When too many names pile up the newest
//! one goes, so the outputs known before keep their place.
//! Mandara's own [`Status::seen`] line passes on the highest tag seen, which
//! dwl never says.

use std::collections::BTreeMap;

use super::{MAX_TAGS, Output, Tag, View};

/// Outputs remembered: far past any real desk, so invented names can't pile
/// up. One more takes the place of the one added last.
const MAX_OUTPUTS: usize = 32;
/// The longest title or symbol kept, in bytes.
const MAX_TEXT: usize = 4096;

/// The four masks of a `tags` line, as tags from 1 to the highest in use.
fn tags(text: &str) -> Option<Vec<Tag>> {
    let mut masks = text.split(' ').map(str::parse::<u32>);
    let mut next = || masks.next()?.ok().filter(|m| m >> MAX_TAGS == 0);
    let (occupied, shown, focused, urgent) = (next()?, next()?, next()?, next()?);
    if masks.next().is_some() {
        return None;
    }
    let highest = u32::BITS - (occupied | shown | focused | urgent).leading_zeros();
    Some(
        (0..highest)
            .map(|i| {
                let has = |mask: u32| mask >> i & 1 == 1;
                Tag { active: has(shown), occupied: has(occupied), urgent: has(urgent), clients: 0, focused: has(focused) }
            })
            .collect(),
    )
}

/// `0`, `1`, or nothing without a focused window.
fn flag(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" | "" => Some(false),
        _ => None,
    }
}

/// A name and fact dwl never writes, for [`Status::seen`].
const SEEN: (&str, &str) = ("mandara", "seen-tags");

/// As much of a title or symbol as is kept.
pub fn kept(value: &str) -> &str {
    &value[..value.floor_char_boundary(MAX_TEXT)]
}

fn text(value: &str) -> String {
    kept(value).to_string()
}

/// The lines dwl writes for `o`; its `tags` and closing `layout` only when
/// asked for.
fn write(output: &str, o: &Output, tags: bool, layout: bool) -> String {
    let mask = |of: fn(&Tag) -> bool| o.tags.iter().enumerate().filter(|(_, t)| of(t)).fold(0u32, |mask, (i, _)| mask | 1 << i);
    let mut lines = format!(
        "{output} title {}\n{output} appid {}\n{output} fullscreen {}\n{output} floating {}\n{output} selmon {}\n",
        o.title,
        o.app_id,
        u8::from(o.fullscreen),
        u8::from(o.floating),
        u8::from(o.selected),
    );
    if tags {
        lines += &format!("{output} tags {} {} {} {}\n", mask(|t| t.occupied), mask(|t| t.active), mask(|t| t.focused), mask(|t| t.urgent));
    }
    if layout {
        lines += &format!("{output} layout {}\n", o.symbol);
    }
    lines
}

#[derive(Default)]
struct Block {
    pending: Output,
    /// A `tags` line arrived since the last `layout`.
    tags: bool,
    current: Option<Output>,
    /// Its place in the order the outputs were first named in.
    added: u64,
}

/// Folds status lines into each output's state.
#[derive(Default)]
pub struct Status {
    blocks: BTreeMap<String, Block>,
    /// The highest tag seen in use.
    tags: usize,
    /// Outputs added so far.
    added: u64,
    /// An output was forgotten since [`Self::take_forgot`].
    forgot: bool,
}

impl Status {
    /// The output whose state changed with this line, if any.
    pub fn line<'a>(&mut self, line: &'a str) -> Option<&'a str> {
        let (name, rest) = line.split_once(' ')?;
        // An empty value may arrive without the space before it.
        let (fact, value) = rest.split_once(' ').unwrap_or((rest, ""));
        if (name, fact) == SEEN {
            self.tags = self.tags.max(value.parse().ok().filter(|tags| *tags <= MAX_TAGS as usize)?);
            return None;
        }
        if name.is_empty() || !matches!(fact, "title" | "appid" | "fullscreen" | "floating" | "selmon" | "tags" | "layout") {
            return None;
        }
        if !self.blocks.contains_key(name) {
            if self.blocks.len() >= MAX_OUTPUTS {
                let newest = self.blocks.iter().max_by_key(|(_, block)| block.added).map(|(name, _)| name.clone())?;
                self.blocks.remove(&newest);
                self.forgot = true;
            }
            self.added += 1;
            self.blocks.insert(name.to_string(), Block { added: self.added, ..Block::default() });
        }
        let block = self.blocks.get_mut(name)?;
        let o = &mut block.pending;
        match fact {
            "title" => o.title = text(value),
            "appid" => o.app_id = text(value),
            "fullscreen" => o.fullscreen = flag(value)?,
            "floating" => o.floating = flag(value)?,
            "selmon" => o.selected = flag(value)?,
            "tags" => {
                o.tags = tags(value)?;
                block.tags = true;
            }
            _ => {
                if !std::mem::take(&mut block.tags) {
                    return None;
                }
                o.symbol = text(value);
                if block.current.as_ref() == Some(o) {
                    return None;
                }
                self.tags = self.tags.max(o.tags.len());
                block.current = Some(o.clone());
                return Some(name);
            }
        }
        None
    }

    /// The highest tag seen in use.
    pub fn highest_tag(&self) -> usize {
        self.tags
    }

    /// Whether any output's state is known.
    pub fn knows_any(&self) -> bool {
        self.outputs().next().is_some()
    }

    /// Whether an output was forgotten since the last call.
    pub fn take_forgot(&mut self) -> bool {
        std::mem::take(&mut self.forgot)
    }

    /// A line that tells another [`Status`] the highest tag seen, which the
    /// outputs' current masks may no longer show.
    pub fn seen(&self) -> String {
        format!("{} {} {}\n", SEEN.0, SEEN.1, self.tags)
    }

    /// Every output's state, as lines.
    pub fn all(&self) -> String {
        std::iter::once(self.seen()).chain(self.in_order().into_iter().filter_map(|(output, _)| self.block(output))).collect()
    }

    /// The outputs in the order they were added, so another [`Status`] told
    /// of them forgets the same one next.
    fn in_order(&self) -> Vec<(&String, &Block)> {
        let mut blocks: Vec<_> = self.blocks.iter().collect();
        blocks.sort_unstable_by_key(|(_, block)| block.added);
        blocks
    }

    /// The names of the outputs known.
    pub fn outputs(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().filter(|(_, b)| b.current.is_some()).map(|(name, _)| name.as_str())
    }

    /// `output`'s state as dwl would write it.
    pub fn block(&self, output: &str) -> Option<String> {
        self.blocks.get(output)?.current.as_ref().map(|o| write(output, o, true, true))
    }

    /// Everything read so far, as lines that bring another [`Status`] to the
    /// same point: also the blocks still missing their last line.
    pub fn lines(&self) -> String {
        let begun = |block: &Block| block.tags || block.current.as_ref() != Some(&block.pending);
        let blocks = self
            .in_order()
            .into_iter()
            .flat_map(|(name, block)| {
                let whole = block.current.as_ref().map(|o| write(name, o, true, true));
                let rest = begun(block).then(|| write(name, &block.pending, block.tags, false));
                whole.into_iter().chain(rest)
            });
        std::iter::once(self.seen()).chain(blocks).collect()
    }

    /// The outputs that exist (`known`), as the bar sees them.
    pub fn view(&self, known: impl Fn(&str) -> bool) -> View {
        View {
            outputs: self.blocks.iter().filter(|(name, _)| known(name)).filter_map(|(name, b)| Some((name.clone(), b.current.clone()?))).collect(),
            layouts: Vec::new(),
            control: false,
            tags: self.tags,
        }
    }
}
