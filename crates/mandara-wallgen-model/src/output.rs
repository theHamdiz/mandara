//! Files: formats, atomic writes, the recipe sidecar that marks a file as
//! generated (and lets it be re-rendered or remixed), and pruning of old
//! generated files. Encoding happens in the engine (`mandara-wallgen`).
//!
//! Sidecars live next to their image as `.<file name>.recipe.toml`
//! (hidden, so wallpaper pickers don't list them). Only files with a
//! sidecar are ever pruned.

use std::io::Write;
use std::path::{Path, PathBuf};

use mandara_i18n::{tf, tk};
use serde::{Deserialize, Serialize};

use crate::recipe::Recipe;
use crate::resolution::Resolution;

/// Default JPEG quality: visually lossless for smooth gradients.
pub const DEFAULT_JPEG_QUALITY: u8 = 92;
/// Sidecar file name: `.` + image file name + this suffix.
const SIDECAR_SUFFIX: &str = ".recipe.toml";

/// Image file format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    /// Exact pixels in the smallest file: encodes lossless WebP and PNG
    /// side by side and keeps the smaller (which one wins depends on the
    /// picture). [`Generated::path`]'s extension says which it was.
    #[default]
    Lossless,
    /// Lossless WebP: exact pixels.
    WebpLossless,
    /// PNG at maximum compression with adaptive filtering.
    Png,
    /// Baseline JPEG at `quality` (1–100).
    Jpeg { quality: u8 },
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Lossless, Format::WebpLossless, Format::Png, Format::Jpeg { quality: DEFAULT_JPEG_QUALITY }];

    /// File extension. [`Format::Lossless`] is only known after encoding;
    /// before, it names the usual winner, WebP.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Lossless | Format::WebpLossless => "webp",
            Format::Png => "png",
            Format::Jpeg { .. } => "jpg",
        }
    }

    /// Stable id: `lossless`, `webp`, `png`, `jpeg` or `jpeg-<quality>`.
    pub fn id(self) -> String {
        match self {
            Format::Lossless => "lossless".into(),
            Format::WebpLossless => "webp".into(),
            Format::Png => "png".into(),
            Format::Jpeg { quality } if quality == DEFAULT_JPEG_QUALITY => "jpeg".into(),
            Format::Jpeg { quality } => format!("jpeg-{quality}"),
        }
    }

    pub fn from_id(id: &str) -> Option<Format> {
        match id {
            "lossless" => Some(Format::Lossless),
            "webp" => Some(Format::WebpLossless),
            "png" => Some(Format::Png),
            "jpeg" | "jpg" => Some(Format::Jpeg { quality: DEFAULT_JPEG_QUALITY }),
            _ => {
                let q: u8 = id.strip_prefix("jpeg-").or_else(|| id.strip_prefix("jpg-"))?.parse().ok()?;
                (1..=100).contains(&q).then_some(Format::Jpeg { quality: q })
            }
        }
    }

    /// English label, marked for translation.
    pub fn label(self) -> &'static str {
        match self {
            Format::Lossless => tk("Lossless, smallest"),
            Format::WebpLossless => tk("WebP (lossless)"),
            Format::Png => tk("PNG (lossless)"),
            Format::Jpeg { .. } => tk("JPEG"),
        }
    }

    /// Whether decoding gives back exactly the rendered pixels.
    pub fn is_lossless(self) -> bool {
        !matches!(self, Format::Jpeg { .. })
    }
}

/// Where and how a still is written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputOptions {
    pub resolution: Resolution,
    pub format: Format,
    #[serde(with = "mandara_version::wire_path")]
    pub dir: PathBuf,
    /// File stem; default `<style>-<short seed>-<W>x<H>`. A clash gets
    /// `-2`, `-3`, … appended.
    pub name: Option<String>,
}

/// A written wallpaper (image or video).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Generated {
    #[serde(with = "mandara_version::wire_path")]
    pub path: PathBuf,
    /// The recipe sidecar.
    #[serde(with = "mandara_version::wire_path")]
    pub recipe_path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Size of the written file.
    pub bytes: u64,
}

/// What a sidecar records besides the recipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SidecarMeta {
    pub engine: String,
    pub file: String,
    pub width: u32,
    pub height: u32,
    /// `"image"` or `"video"`.
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub generated: SidecarMeta,
    pub recipe: Recipe,
}

/// The sidecar path of a generated file.
pub fn sidecar_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}{SIDECAR_SUFFIX}"))
}

fn read_sidecar(path: &Path) -> Option<Sidecar> {
    let text = std::fs::read_to_string(sidecar_path(path)).ok()?;
    let mut s: Sidecar = toml::from_str(&text).ok()?;
    s.recipe.sanitize();
    (s.generated.file == path.file_name()?.to_string_lossy()).then_some(s)
}

/// The recipe a generated file was made from (`None` for any other file).
pub fn recipe_for(path: &Path) -> Option<Recipe> {
    read_sidecar(path).map(|s| s.recipe)
}

/// Whether this engine wrote `path` (it has a matching sidecar).
pub fn is_generated(path: &Path) -> bool {
    read_sidecar(path).is_some()
}

/// Writes `bytes` to `path` through a temporary file in the same
/// directory and a rename, so a reader never sees a partial file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = temp_path(path);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A hidden temporary name next to `path`, unique per process.
pub fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.tmp-{}", std::process::id()))
}

/// Only letters, digits, `-`, `_` and `.` survive in a file stem.
fn clean_stem(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let s = s.trim_matches(|c| c == '.' || c == '-').to_string();
    if s.is_empty() { "wallpaper".into() } else { s }
}

/// A free path `dir/<stem>.<ext>`, suffixing `-2`, `-3`, … on clashes.
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let stem = clean_stem(stem);
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..).map(|i| dir.join(format!("{stem}-{i}.{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Most names tried for one file (`<stem>`, `<stem>-2`, …).
const PUBLISH_TRIES: u32 = 10_000;

/// The first name [`publish`] tries: `dir/<stem>.<ext>`.
pub fn first_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    dir.join(format!("{}.{ext}", clean_stem(stem)))
}

/// A hidden name in `dir` for a file that will be published as
/// `<stem>…<ext>` ([`publish`]), unique per process.
pub fn staging_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    temp_path(&first_path(dir, stem, ext))
}

/// Puts the finished file `tmp` (complete, in `dir`) in place under the
/// first free name `dir/<stem>.<ext>`, `<stem>-2.<ext>`, …, then writes its
/// sidecar, and only then calls `announce` with both paths. The name is
/// taken with a hard link that fails if anything has it, so a file another
/// job (or you) put there is never replaced, and once `announce` runs
/// both files are this job's own. Where hard links aren't supported it
/// falls back to a rename onto a name that was free a moment before.
pub fn publish(tmp: &Path, dir: &Path, stem: &str, ext: &str, recipe: &Recipe, (width, height): (u32, u32), kind: &str, engine: &str, announce: &dyn Fn(&Path, &Path) -> Result<(), String>) -> Result<(PathBuf, PathBuf), String> {
    let stem = clean_stem(stem);
    let mut taken = None;
    for n in 1..=PUBLISH_TRIES {
        let path = if n == 1 { dir.join(format!("{stem}.{ext}")) } else { dir.join(format!("{stem}-{n}.{ext}")) };
        if std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        match std::fs::hard_link(tmp, &path) {
            Ok(()) => {
                let _ = std::fs::remove_file(tmp);
                taken = Some(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // No hard links here (some removable drives).
            Err(_) => {
                std::fs::rename(tmp, &path).map_err(|e| io_error(&path, &e))?;
                taken = Some(path);
            }
        }
        break;
    }
    let Some(path) = taken else {
        let _ = std::fs::remove_file(tmp);
        return Err(io_error(&first_path(dir, &stem, ext), &std::io::Error::from(std::io::ErrorKind::AlreadyExists)));
    };
    // The name is this job's: a sidecar left there by a file that is gone
    // is replaced.
    let recipe_path = match write_sidecar(&path, recipe, width, height, kind, engine) {
        Ok(recipe_path) => recipe_path,
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    };
    announce(&path, &recipe_path)?;
    Ok((path, recipe_path))
}

/// The default file stem for a recipe at a size.
pub fn default_stem(recipe: &Recipe, width: u32, height: u32) -> String {
    format!("{}-{}-{width}x{height}", recipe.style.id(), recipe.short_seed())
}

/// Writes the sidecar for a generated file (`engine`: the engine's name and
/// version).
pub fn write_sidecar(path: &Path, recipe: &Recipe, width: u32, height: u32, kind: &str, engine: &str) -> Result<PathBuf, String> {
    let sidecar = Sidecar {
        generated: SidecarMeta { engine: engine.into(), file: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), width, height, kind: kind.into() },
        recipe: recipe.clone(),
    };
    let text = toml::to_string_pretty(&sidecar).map_err(|e| e.to_string())?;
    let sp = sidecar_path(path);
    write_atomic(&sp, text.as_bytes()).map_err(|e| io_error(&sp, &e))?;
    Ok(sp)
}

pub fn io_error(path: &Path, e: &std::io::Error) -> String {
    tf("Could not write {path}: {error}", &[("path", &path.display().to_string()), ("error", &e.to_string())])
}

/// Deletes the oldest generated files in `dir` beyond the newest `keep`
/// (by modification time), with their sidecars, plus sidecars whose file
/// is gone. Files without a sidecar are never touched. Returns the
/// removed wallpaper paths.
pub fn prune(dir: &Path, keep: usize) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(dir, &e)),
    };
    let mut generated: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(file) = name.strip_prefix('.').and_then(|n| n.strip_suffix(SIDECAR_SUFFIX)) else { continue };
        let path = dir.join(file);
        // Not ours, or our sidecar for a file that's gone (deleted by you):
        // a sidecar is only ever written once its file is in place.
        if read_sidecar(&path).is_none() || std::fs::symlink_metadata(&path).is_err() {
            if !path.exists() && toml::from_str::<Sidecar>(&std::fs::read_to_string(entry.path()).unwrap_or_default()).is_ok() {
                let _ = std::fs::remove_file(entry.path());
            }
            continue;
        }
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        generated.push((modified, path));
    }
    // Newest first; ties broken by name so the order is stable.
    generated.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut removed = Vec::new();
    for (_, path) in generated.into_iter().skip(keep) {
        std::fs::remove_file(&path).map_err(|e| io_error(&path, &e))?;
        let _ = std::fs::remove_file(sidecar_path(&path));
        removed.push(path);
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_ids() {
        for f in Format::ALL {
            assert_eq!(Format::from_id(&f.id()), Some(f));
        }
        assert_eq!(Format::from_id("jpeg-80"), Some(Format::Jpeg { quality: 80 }));
        assert_eq!(Format::from_id("jpeg-0"), None);
        assert_eq!(Format::from_id("gif"), None);
        assert!(Format::WebpLossless.is_lossless() && !Format::Jpeg { quality: 90 }.is_lossless());
        assert!(Format::Lossless.is_lossless());
        assert_eq!(Format::default(), Format::Lossless);
        assert_eq!(Format::from_id("lossless"), Some(Format::Lossless));
    }

    fn recipe() -> Recipe {
        Recipe::random(Some(crate::Style::Mesh), 3)
    }

    /// A finished file takes the first free name and never replaces one
    /// that is there (another job's, or yours); only then is it announced,
    /// with its sidecar in place.
    #[test]
    fn publishing_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let staged = |body: &[u8]| {
            let tmp = staging_path(dir.path(), "x", "webp");
            std::fs::write(&tmp, body).unwrap();
            tmp
        };
        let heard = std::cell::RefCell::new(Vec::new());
        let announce = |p: &Path, r: &Path| {
            assert!(p.is_file() && r.is_file(), "announced once both are in place");
            heard.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        // Another job published x.webp (with its sidecar) after this one
        // picked its name: this one takes x-2.webp.
        std::fs::write(dir.path().join("x.webp"), b"theirs").unwrap();
        let (path, recipe_path) = publish(&staged(b"mine"), dir.path(), "x", "webp", &recipe(), (4, 2), "image", "test", &announce).unwrap();
        assert_eq!((path.file_name().unwrap(), recipe_path.file_name().unwrap()), ("x-2.webp".as_ref(), ".x-2.webp.recipe.toml".as_ref()));
        assert_eq!(std::fs::read(dir.path().join("x.webp")).unwrap(), b"theirs");
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(recipe_for(&path), Some(recipe()));
        assert_eq!(*heard.borrow(), std::slice::from_ref(&path));
        // A sidecar left by a file that's gone doesn't keep a name taken.
        std::fs::remove_file(&path).unwrap();
        let (again, _) = publish(&staged(b"again"), dir.path(), "x", "webp", &recipe(), (4, 2), "image", "test", &announce).unwrap();
        assert_eq!(again, path);
        assert_eq!(recipe_for(&again).map(|_| std::fs::read(&again).unwrap()), Some(b"again".to_vec()));
        // Nothing hidden is left behind.
        let hidden: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".tmp-")).collect();
        assert!(hidden.is_empty(), "{hidden:?}");
    }

    /// A sidecar whose own file you deleted is pruned, and pruning goes on.
    #[test]
    fn a_sidecar_whose_file_is_gone_is_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let keep = dir.path().join("keep.png");
        std::fs::write(&keep, b"p").unwrap();
        write_sidecar(&keep, &recipe(), 4, 2, "image", "test").unwrap();
        let gone = dir.path().join("gone.png");
        let orphan = write_sidecar(&gone, &recipe(), 4, 2, "image", "test").unwrap();
        assert_eq!(prune(dir.path(), 1).unwrap(), Vec::<PathBuf>::new());
        assert!(!orphan.exists() && keep.exists() && sidecar_path(&keep).exists());
    }

    #[test]
    fn stems_are_clean_and_unique() {
        assert_eq!(clean_stem("../evil/name"), "evil-name");
        assert_eq!(clean_stem("..."), "wallpaper");
        let dir = tempfile::tempdir().unwrap();
        let a = unique_path(dir.path(), "x", "webp");
        std::fs::write(&a, b"1").unwrap();
        let b = unique_path(dir.path(), "x", "webp");
        assert_eq!(b.file_name().unwrap(), "x-2.webp");
        assert_eq!(sidecar_path(&a).file_name().unwrap(), ".x.webp.recipe.toml");
    }
}
