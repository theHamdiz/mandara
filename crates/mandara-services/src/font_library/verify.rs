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
    pub italic: bool,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Checks the table directory at `at`: every table lies inside the file
/// and the needed ones are there.
fn directory(file: &File, at: u64, len: u64) -> Option<()> {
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
    let mut found = [false; REQUIRED.len()];
    for r in records.as_chunks::<TABLE_RECORD>().0 {
        if u64::from(u32_at(r, 8)) + u64::from(u32_at(r, 12)) > len {
            return None;
        }
        if let Some(i) = REQUIRED.iter().position(|tag| tag == &r[..4]) {
            found[i] = true;
        }
    }
    found.iter().all(|f| *f).then_some(())
}

fn structure(file: &File) -> Option<()> {
    let len = file.metadata().ok()?.len();
    let mut head = [0u8; OFFSET_TABLE];
    file.read_exact_at(&mut head, 0).ok()?;
    if head[..4] != COLLECTION {
        return directory(file, 0, len);
    }
    let faces = u32_at(&head, 8);
    if !(1..=MAX_FACES).contains(&faces) {
        return None;
    }
    let mut offsets = vec![0u8; faces as usize * 4];
    file.read_exact_at(&mut offsets, OFFSET_TABLE as u64).ok()?;
    offsets.as_chunks::<4>().0.iter().try_for_each(|o| directory(file, u64::from(u32::from_be_bytes(*o)), len))
}

/// The faces of the font file at `path`, or why it isn't usable. It is
/// read by the loader the shell draws with, so what passes here loads there.
pub fn faces(path: &Path) -> Result<Vec<Face>, String> {
    let broken = || t("This file isn't a font, or it is damaged").to_string();
    structure(&File::open(path).map_err(|e| e.to_string())?).ok_or_else(broken)?;
    // The parser is safe code, but a panic on a crafted file must not take
    // the queue down with it.
    let faces = std::panic::catch_unwind(|| {
        let mut db = fontdb::Database::new();
        db.load_font_file(path).ok()?;
        Some(db.faces().filter_map(|f| Some(Face { family: f.families.first()?.0.trim().to_owned(), weight: f.weight.0, italic: f.style != fontdb::Style::Normal })).collect::<Vec<_>>())
    })
    .ok()
    .flatten()
    .ok_or_else(broken)?;
    if faces.is_empty() || faces.iter().any(|f| f.family.is_empty() || f.family.len() > MAX_NAME || f.family.chars().any(char::is_control)) {
        return Err(broken());
    }
    Ok(faces)
}
