//! Start a missing user config from MangoWM's system defaults, without replacing one.

use super::Target;
use crate::doctor::{self, CheckEnv, CheckerStatus, fix};
use anyhow::{Context as _, Result, ensure};
use mandara_theme::templates::{FileStamp, WriteLock};
use std::{cell::Cell, io::Read as _, path::Path};

/// Match the Config doctor's input bound before copying a system configuration.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

pub fn seed_user_config() -> Result<bool> {
    seed_in(
        &crate::paths::home(),
        Path::new("/etc/mango"),
        &CheckEnv::default(),
        &fix::Store::default(),
    )
}

pub(super) fn seed_in(
    home: &Path,
    system: &Path,
    env: &CheckEnv,
    store: &fix::Store,
) -> Result<bool> {
    let legacy = home.join(".config/mango/config.conf");
    let toml = legacy.with_extension("toml");
    // A broken symlink is still the user's configuration, not an invitation to replace it.
    if [&legacy, &toml]
        .iter()
        .any(|path| std::fs::symlink_metadata(path).is_ok())
    {
        return Ok(false);
    }
    let Some(source) = [system.join("config.conf"), system.join("config.toml")]
        .into_iter()
        .find(|path| path.is_file())
    else {
        return Ok(false);
    };
    let destination = legacy.with_extension(
        source
            .extension()
            .context("system configuration has no extension")?,
    );
    let lock = WriteLock::new(&destination)?;
    // Another setup process may have finished while this one waited for the directory.
    if [&legacy, &toml]
        .iter()
        .any(|path| std::fs::symlink_metadata(path).is_ok())
    {
        return Ok(false);
    }
    lock.check_stamp(None)?;
    let mut text = String::new();
    crate::regular::open(&source)?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= MAX_CONFIG_BYTES,
        "{}",
        mandara_i18n::t("MangoWM's system configuration is too large to copy safely.")
    );
    let original = text.clone();
    let text = without_rejected_drag_tile_small(&text);
    super::mango_includes::preserve_targets(&source, &destination, &text)?;
        let probe = if text == original {
            None
        } else {
            // The system directory is not writable for a normal user. The probe
            // lives in a private temporary directory, which is.
            let dir = tempfile::Builder::new()
                .prefix("mandara-seed-")
                .tempdir()
                .context(mandara_i18n::t(
                    "creating a private directory for the configuration check",
                ))?;
            let ext = source
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("conf");
            let path = dir.path().join("check").with_extension(ext);
            {
                use std::io::Write as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .context(mandara_i18n::t("creating the configuration check file"))?;
                let probe_text = anchor_relative_includes(&text, &source);
                file.write_all(probe_text.as_bytes())?;
            }
            Some((dir, path))
        };
        let mut before = match &probe {
            Some((_, path)) => doctor::check_with_cwd(Target::Mango, path, source.parent(), env),
            None => doctor::check_with(Target::Mango, &source, env),
        };
        drop(probe);
    ensure!(
        before.status == CheckerStatus::Ran && before.problems() == 0,
        "{}\n{}",
        mandara_i18n::t("MangoWM could not validate the configuration. Nothing was changed."),
        before.raw
    );
    before.root = destination.clone();
    fix::backup_files(
        Target::Mango,
        std::slice::from_ref(&destination),
        &store.backups,
    )?;
    let written = Cell::new(None);
    let result = fix::guarded_write_in(
        &before,
        env,
        &|| match crate::store::write_atomic_checked(&lock, None, text.as_bytes()) {
            Ok(stamp) => {
                written.set(Some(stamp));
                Ok(())
            }
            Err(error) => {
                written.set(crate::store::published_stamp(&error));
                Err(error)
            }
        },
        &destination,
        store,
    );
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            if let Some(stamp) = written.get() {
                remove_written(&lock, stamp).context(format!("{error:#}"))?;
            }
            return Err(error);
        }
    };
    ensure!(
        !outcome.rolled_back,
        "{}",
        mandara_i18n::t("MangoWM rejected the configuration change. Previous settings were kept.")
    );
    Ok(true)
}

/// Rewrites `./` includes so the probe resolves them beside the source file.
fn anchor_relative_includes(text: &str, source: &std::path::Path) -> String {
    let Some(dir) = source.parent() else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        out.push_str(&anchor_include_line(line, dir));
    }
    out
}

fn anchor_include_line(line: &str, dir: &std::path::Path) -> String {
    let trimmed = line.trim_start();
    let raw = trimmed
        .strip_prefix("source_optional")
        .or_else(|| trimmed.strip_prefix("source"))
        .map(str::trim_start);
    let Some(rest) = raw.and_then(|rest| rest.strip_prefix('=')) else {
        return line.to_string();
    };
    let value = rest.trim().trim_end_matches('\n').trim();
    let quoted = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value);
    let Some(relative) = quoted.strip_prefix("./") else {
        return line.to_string();
    };
    let absolute = dir.join(relative);
    let prefix_len = line.len() - trimmed.len();
    let newline = if line.ends_with('\n') { "\n" } else { "" };
    let key = if trimmed.starts_with("source_optional") {
        "source_optional"
    } else {
        "source"
    };
    format!(
        "{}{key}={}{newline}",
        &line[..prefix_len],
        absolute.display()
    )
}

/// Drops `drag_tile_small`, including a doctor-commented copy. Current
/// MangoWM rejects the key, and a new installation should not receive it.
fn without_rejected_drag_tile_small(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_var = false;
    let mut multiline: Option<&'static str> = None;
    let mut drop_multiline = false;
    for line in text.split_inclusive('\n') {
        if let Some(delim) = multiline {
            if !drop_multiline || in_var {
                out.push_str(line);
            }
            if line.matches(delim).count() % 2 == 1 {
                multiline = None;
                drop_multiline = false;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            let header = trimmed.split('#').next().unwrap_or(trimmed).trim();
            let name = header
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim();
            in_var = name.trim_matches(|c: char| c == '"' || c == '\'') == "var";
        }
        let opening = multiline_delim(line);
        if !in_var && is_drag_tile_small_line(line) {
            if let Some(delim) = opening {
                multiline = Some(delim);
                drop_multiline = true;
            }
            continue;
        }
        if let Some(delim) = opening {
            multiline = Some(delim);
            drop_multiline = false;
        }
        out.push_str(line);
    }
    out
}

fn multiline_delim(line: &str) -> Option<&'static str> {
    ["\"\"\"", "'''"]
        .into_iter()
        .find(|&delim| line.matches(delim).count() % 2 == 1)
}

fn is_drag_tile_small_line(line: &str) -> bool {
    let trimmed = line.trim();
    let body = trimmed.strip_prefix('#').map(str::trim).unwrap_or(trimmed);
    let body = body
        .strip_prefix("mandara-doctor:")
        .map(str::trim)
        .unwrap_or(body);
    let body = body.trim();
    let body = body
        .strip_prefix('"')
        .and_then(|rest| rest.strip_prefix("drag_tile_small"))
        .and_then(|rest| rest.strip_prefix('"'))
        .or_else(|| {
            body.strip_prefix('\'')
                .and_then(|rest| rest.strip_prefix("drag_tile_small"))
                .and_then(|rest| rest.strip_prefix('\''))
        })
        .unwrap_or(body);
    let rest = if let Some(rest) = body.strip_prefix("drag_tile_small") {
        rest
    } else if body.trim_start().starts_with('=') {
        body.trim_start()
    } else {
        return false;
    };
    let rest = rest.trim_start();
    rest.starts_with('=') || rest.is_empty()
}

fn remove_written(lock: &WriteLock, stamp: FileStamp) -> Result<()> {
    lock.check_stamp(Some(stamp))?;
    std::fs::remove_file(lock.target())?;
    std::fs::File::open(
        lock.target()
            .parent()
            .context("configuration has no parent")?,
    )?
    .sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_drag_tile_small_lines_are_not_seeded() {
        let input = "border_radius=6\n# mandara-doctor: drag_tile_small=1\ndrag_tile_small=1\n# drag_tile_small = 0\nanimations=1\ndrag_tile_small_extra=1\n";
        assert_eq!(
            without_rejected_drag_tile_small(input),
            "border_radius=6\nanimations=1\ndrag_tile_small_extra=1\n"
        );
        assert_eq!(
            without_rejected_drag_tile_small("border_radius=6\n"),
            "border_radius=6\n"
        );
        let toml = "[var]\ndrag_tile_small = 1\n[global]\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(toml),
            "[var]\ndrag_tile_small = 1\n[global]\n"
        );
        let commented = "[var] # names\ndrag_tile_small = 1\n[global]\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(commented),
            "[var] # names\ndrag_tile_small = 1\n[global]\n"
        );
        let quoted = "[\"var\"]\ndrag_tile_small = 1\n[global]\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(quoted),
            "[\"var\"]\ndrag_tile_small = 1\n[global]\n"
        );
        let single = "['var']\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(single),
            "['var']\ndrag_tile_small = 1\n"
        );
        let quoted = "[global]\n\"drag_tile_small\" = 1\n'something' = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(quoted),
            "[global]\n'something' = 1\n"
        );
        let multiline = "[var]\nnote = \"\"\"\n[global]\ndrag_tile_small=1\n\"\"\"\ndrag_tile_small = 1\n[global]\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(multiline),
            "[var]\nnote = \"\"\"\n[global]\ndrag_tile_small=1\n\"\"\"\ndrag_tile_small = 1\n[global]\n"
        );
        let anchored = anchor_relative_includes(
            "source=./shared.conf\nborder_radius=6\n",
            std::path::Path::new("/etc/mango/config.conf"),
        );
        assert_eq!(anchored, "source=/etc/mango/shared.conf\nborder_radius=6\n");
    }
}
