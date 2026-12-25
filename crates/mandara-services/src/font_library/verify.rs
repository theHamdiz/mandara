//! Is this really a font? Checked before a file reaches the font folder,
//! where every program on the desktop would read it.

use std::fs::File;
use std::os::unix::fs::FileExt as _;
use std::path::Path;

use mandara_i18n::t;

/// Container and outline formats of a font file.
const TRUETYPE: [u8; 4] = [0, 1, 0, 0];
const TRUETYPE_APPLE: [u8; 4] = *b"true";
const OPENTYPE: [u8; 4] = *b"OTTO";
const COLLECTION: [u8; 4] = *b"ttcf";
/// Tables no usable font is without.
const REQUIRED: [[u8; 4]; 5] = [*b"cmap", *b"head", *b"hhea", *b"maxp", *b"name"];
/// The table of a variable font's ranges.
const VARIATIONS: [u8; 4] = *b"fvar";
/// How the font formats that are plain text begin.
const TEXT_FONTS: [&[u8]; 2] = [b"%!", b"STARTFONT"];
/// Real fonts have far fewer tables and faces than this.
const MAX_TABLES: u16 = 128;
const MAX_FACES: u32 = 64;
const TABLE_RECORD: usize = 16;
const OFFSET_TABLE: usize = 12;
/// Longest family name accepted from a font.
const MAX_NAME: usize = 200;

/// One face in a font file.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    /// The family name other programs list it under.
    pub family: String,
    pub weight: u16,
    /// 1 (ultra-condensed) to 9 (ultra-expanded).
    pub width: u16,
    /// Upright, italic or oblique: programs tell all three apart.
    pub style: fontdb::Style,
    /// One of many: the file holds a range of weights, widths or slants.
    pub variable: bool,
}

impl Face {
    /// Whether programs would take either of the two for the other, so that
    /// with both installed chance decides which one is drawn. A variable
    /// font's one weight doesn't stand in for the whole range.
    pub fn replaces(&self, old: &Self) -> bool {
        (&self.family, self.weight, self.width, self.style) == (&old.family, old.weight, old.width, old.style) && (self.variable || !old.variable)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Checks the table directory at `at`: every table lies inside the file
/// and the needed ones are there. Says whether the font is variable.
fn directory(file: &File, at: u64, len: u64) -> Option<bool> {
    let mut head = [0u8; OFFSET_TABLE];
    file.read_exact_at(&mut head, at).ok()?;
    if ![TRUETYPE, TRUETYPE_APPLE, OPENTYPE].contains(&head[..4].try_into().ok()?) {
        return None;
    }
    let tables = u16_at(&head, 4);
    if !(REQUIRED.len() as u16..=MAX_TABLES).contains(&tables) {
        return None;
    }
    let mut records = vec![0u8; usize::from(tables) * TABLE_RECORD];
    file.read_exact_at(&mut records, at + OFFSET_TABLE as u64).ok()?;
    let (mut found, mut variable) = ([false; REQUIRED.len()], false);
    for r in records.as_chunks::<TABLE_RECORD>().0 {
        if u64::from(u32_at(r, 8)) + u64::from(u32_at(r, 12)) > len {
            return None;
        }
        if let Some(i) = REQUIRED.iter().position(|tag| tag == &r[..4]) {
            found[i] = true;
        }
        variable |= r[..4] == VARIATIONS;
    }
    found.iter().all(|f| *f).then_some(variable)
}

/// Checks the whole file, and says of each face whether it is variable.
fn structure(file: &File) -> Option<Vec<bool>> {
    let len = file.metadata().ok()?.len();
    let mut head = [0u8; OFFSET_TABLE];
    file.read_exact_at(&mut head, 0).ok()?;
    if head[..4] != COLLECTION {
        return Some(vec![directory(file, 0, len)?]);
    }
    let faces = u32_at(&head, 8);
    if !(1..=MAX_FACES).contains(&faces) {
        return None;
    }
    let mut offsets = vec![0u8; faces as usize * 4];
    file.read_exact_at(&mut offsets, OFFSET_TABLE as u64).ok()?;
    offsets.as_chunks::<4>().0.iter().map(|o| directory(file, u64::from(u32::from_be_bytes(*o)), len)).collect()
}

/// The faces of the font file at `path`, or why it isn't usable. It is
/// read by the loader the shell draws with, so what passes here loads there.
pub fn faces(path: &Path) -> Result<Vec<Face>, String> {
    let broken = || t("This file isn't a font, or it is damaged").to_string();
    let variable = structure(&File::open(path).map_err(|e| e.to_string())?).ok_or_else(broken)?;
    // The parser is safe code, but a panic on a crafted file must not take
    // the queue down with it.
    let faces = std::panic::catch_unwind(|| {
        let mut db = fontdb::Database::new();
        db.load_font_file(path).ok()?;
        let face = |f: &fontdb::FaceInfo| {
            let variable = variable.get(f.index as usize).copied().unwrap_or_default();
            Some(Face { family: f.families.first()?.0.trim().to_owned(), weight: f.weight.0, width: f.stretch.to_number(), style: f.style, variable })
        };
        Some(db.faces().filter_map(face).collect::<Vec<_>>())
    })
    .ok()
    .flatten()
    .ok_or_else(broken)?;
    if faces.is_empty() || faces.iter().any(|f| f.family.is_empty() || f.family.len() > MAX_NAME || f.family.chars().any(char::is_control)) {
        return Err(broken());
    }
    Ok(faces)
}

/// Whether the file at `path` is a text to read, as a licence is. Programs
/// look into every file in a font folder, whatever its name: one that comes
/// as a licence must not be a font nobody checked.
pub fn is_text(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|text| !text.contains(&0) && !TEXT_FONTS.iter().any(|font| text.trim_ascii_start().starts_with(font)))
}
