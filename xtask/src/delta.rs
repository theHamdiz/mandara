//! Delta updates (format and patching in `tools/mandara-delta`):
//!
//! - `delta --old BIN --new BIN --out FILE`: a compressed patch, verified by
//!   applying it with the updater's pure-Rust decoder.
//! - `apply-delta --old BIN --patch FILE --out BIN [--sha256 HEX]`.
//! - `update-part --target <triple> [--variant NAME] [--out dist]
//!   [--previous OLD.tar.zst|OLD.tar.gz]…`: after `dist`, this target's `update.json`
//!   entry (`mandara-<v>-<target>.update-part.json`; the release job merges
//!   the parts) and, for each earlier release's tarball of the same target
//!   given (`--previous` repeats), the patch
//!   `mandara-<old>-to-<v>-<target>.patch.zst`, so an install that skipped
//!   releases still updates by patch. A companion's earlier archive beside
//!   one of those (`mandara-agent-<old>-<target>.tar.zst`) gives it a patch
//!   the same way.
//! - `plugin-delta --new <id>.mandara.tar.gz [--old PREVIOUS] --out DIR`:
//!   a plugin release's `update.json`, meta archive and patch.

use std::path::{Path, PathBuf};

use mandara_delta::{FileRef, Manifest, SCHEMA, SHELL_BINARY};
use mandara_version::companions::{GZ_SUFFIX, ZST_SUFFIX};

use crate::{Result, opt, opts, root, short_target, state};

/// Name of the shell in manifests and asset names.
const SHELL_NAME: &str = "mandara";
/// Largest binary read from a release tarball.
const MAX_BINARY: u64 = 1 << 30;
/// Suffix of a per-target manifest part.
const PART_SUFFIX: &str = ".update-part.json";

fn need(args: &[String], name: &str) -> Result<PathBuf> {
    opt(args, name).map(PathBuf::from).ok_or_else(|| format!("{name} is required"))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

fn percent(part: usize, whole: usize) -> f64 {
    const PERCENT: f64 = 100.0;
    part as f64 * PERCENT / whole.max(1) as f64
}

pub fn delta(args: &[String]) -> Result<()> {
    let (old, new) = (read(&need(args, "--old")?)?, read(&need(args, "--new")?)?);
    let patch = mandara_delta::create::diff_verified(&old, &new)?;
    write(&need(args, "--out")?, &patch)?;
    println!("patch: {} bytes for a {} byte binary ({:.2}%), sha256 {}", patch.len(), new.len(), percent(patch.len(), new.len()), mandara_delta::sha256_hex(&patch));
    Ok(())
}

pub fn apply_delta(args: &[String]) -> Result<()> {
    let (old, patch) = (read(&need(args, "--old")?)?, read(&need(args, "--patch")?)?);
    let new = mandara_delta::apply(&old, &patch, MAX_BINARY).map_err(|e| e.to_string())?;
    let sha = mandara_delta::sha256_hex(&new);
    if let Some(want) = opt(args, "--sha256")
        && !want.eq_ignore_ascii_case(&sha)
    {
        return Err(format!("result sha256 {sha} doesn't match {want}"));
    }
    write(&need(args, "--out")?, &new)?;
    println!("{} bytes, sha256 {sha}", new.len());
    Ok(())
}

fn tarball_binary(path: &Path, binary: &str) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    mandara_delta::archive::extract_file(std::io::BufReader::new(file), binary, MAX_BINARY).map_err(|e| format!("{}: {e}", path.display()))?.ok_or_else(|| format!("{}: no {binary}", path.display()))
}

/// `<stem>.tar.zst` in `out` as a manifest names it, once it was checked to
/// hold the same `binary` as the gzip archive (`bin`), read with the
/// updater's own decoder.
fn zst_ref(out: &Path, stem: &str, binary: &str, bin: &[u8]) -> Result<FileRef> {
    let file = format!("{stem}{ZST_SUFFIX}");
    let path = out.join(&file);
    if tarball_binary(&path, binary)? != bin {
        return Err(format!("{file} and {stem}{GZ_SUFFIX} hold different builds of {binary}"));
    }
    let bytes = read(&path)?;
    Ok(FileRef { file, sha256: mandara_delta::sha256_hex(&bytes), size: bytes.len() as u64 })
}

/// `(version, binary)` pairs as [`mandara_delta::create::target_entry`]
/// takes them.
fn borrowed(previous: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    previous.iter().map(|(v, b)| (v.as_str(), b.as_slice())).collect()
}

pub fn update_part(args: &[String]) -> Result<()> {
    let target = opt(args, "--target").unwrap_or_else(|| format!("{}-unknown-linux-gnu", std::env::consts::ARCH));
    let out = root().join(opt(args, "--out").unwrap_or_else(|| "dist".into()));
    let version = state().record.get("mandara-app").map(|r| r.version.clone()).unwrap_or_else(|| "0.0.0".into());
    let key = format!("{}{}", short_target(&target), opt(args, "--variant").map(|v| format!("-{v}")).unwrap_or_default());
    let stem = format!("{SHELL_NAME}-{version}-{key}");
    let archive_name = format!("{stem}{GZ_SUFFIX}");
    let archive_path = out.join(&archive_name);
    let archive = (archive_name.clone(), read(&archive_path).map_err(|e| format!("{e} — run `cargo xtask dist` first"))?);
    let new_bin = tarball_binary(&archive_path, SHELL_BINARY)?;
    // Earlier releases' tarballs of the same target: each one's version is
    // in its name (`mandara-<old>-<key>.tar.zst`, or `.tar.gz`).
    let mut previous = Vec::new();
    let mut earlier: Vec<(String, PathBuf)> = Vec::new();
    for p in opts(args, "--previous").into_iter().map(PathBuf::from) {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let old_version = name.strip_prefix(&format!("{SHELL_NAME}-")).and_then(|n| n.strip_suffix(ZST_SUFFIX).or_else(|| n.strip_suffix(GZ_SUFFIX))).and_then(|n| n.strip_suffix(&format!("-{key}"))).ok_or_else(|| format!("{name} is not a {key} release tarball"))?.to_string();
        if old_version == version {
            println!("{name} is {version} itself (a rebuild): no patch from it");
        } else {
            previous.push((old_version.clone(), tarball_binary(&p, SHELL_BINARY)?));
            earlier.push((old_version, p.parent().map(Path::to_path_buf).unwrap_or_default()));
        }
    }
    let (mut entry, patches) = mandara_delta::create::target_entry(SHELL_NAME, &version, Some(&key), &archive, SHELL_BINARY, &new_bin, &borrowed(&previous))?;
    drop(previous);
    entry.zst = Some(zst_ref(&out, &stem, SHELL_BINARY, &new_bin)?);
    for (file, data) in &patches {
        write(&out.join(file), data)?;
        println!("{file}: {} bytes ({:.2}% of the {} byte tarball)", data.len(), percent(data.len(), archive.1.len()), archive.1.len());
    }
    if patches.is_empty() {
        println!("no earlier {key} release: full update only");
    }
    let mut part = Manifest { schema: SCHEMA, name: SHELL_NAME.into(), version: version.clone(), ..Default::default() };
    part.targets.insert(key.clone(), entry);
    // Companion archives (`cargo xtask dist`), with patches from the
    // earlier releases' builds of each.
    for c in mandara_version::companions::ALL {
        let stem = c.archive_stem(&version, &key);
        let name = format!("{stem}{GZ_SUFFIX}");
        let path = out.join(&name);
        if !path.is_file() {
            println!("no {name}: this release has no {} for {key}", c.binary);
            continue;
        }
        let bin = tarball_binary(&path, &c.archive_binary())?;
        let bytes = read(&path)?;
        let mut previous = Vec::new();
        for (old_version, dir) in &earlier {
            let stem = c.archive_stem(old_version, &key);
            if let Some(old) = [ZST_SUFFIX, GZ_SUFFIX].iter().map(|suffix| dir.join(format!("{stem}{suffix}"))).find(|p| p.is_file()) {
                previous.push((old_version.clone(), tarball_binary(&old, &c.archive_binary())?));
            }
        }
        let (mut entry, patches) = mandara_delta::create::target_entry(c.binary, &version, Some(&key), &(name.clone(), bytes), &c.archive_binary(), &bin, &borrowed(&previous))?;
        for (file, data) in &patches {
            write(&out.join(file), data)?;
            println!("{file}: {} bytes", data.len());
        }
        entry.zst = Some(zst_ref(&out, &stem, &c.archive_binary(), &bin)?);
        part.companions.entry(c.id.to_string()).or_default().insert(key.clone(), entry);
        println!("{name}: companion {}", c.id);
    }
    let part_path = out.join(format!("{SHELL_NAME}-{version}-{key}{PART_SUFFIX}"));
    write(&part_path, part.to_json().as_bytes())?;
    println!("{}", part_path.display());
    Ok(())
}

pub fn plugin_delta(args: &[String]) -> Result<()> {
    let new_path = need(args, "--new")?;
    let name = new_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let new = (name, read(&new_path)?);
    let old = opt(args, "--old").map(|p| read(Path::new(&p))).transpose()?;
    let out = need(args, "--out")?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let (manifest, assets) = mandara_delta::create::plugin_release(&new, old.as_deref())?;
    for (file, data) in &assets {
        write(&out.join(file), data)?;
        println!("{} ({} bytes)", out.join(file).display(), data.len());
    }
    write(&out.join(mandara_delta::MANIFEST_FILE), manifest.to_json().as_bytes())?;
    println!("{}", out.join(mandara_delta::MANIFEST_FILE).display());
    Ok(())
}
