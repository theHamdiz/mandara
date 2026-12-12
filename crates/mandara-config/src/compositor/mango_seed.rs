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
            let path = probe_path(dir.path(), &source);
            {
                use std::io::Write as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .context(mandara_i18n::t("creating the configuration check file"))?;
                file.write_all(text.as_bytes())?;
                mirror_relative_includes(&text, &source, dir.path())?;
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

/// The probe keeps the source filename so relative includes cannot replace it.
fn probe_path(dir: &Path, source: &Path) -> std::path::PathBuf {
    let name = source
        .file_name()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| std::ffi::OsStr::new("config.conf"));
    dir.join(name)
}

/// Copies `./` includes beside the probe so nested includes resolve as they do
/// beside the source file. Nested `./` paths are relative to the root config.
fn mirror_relative_includes(text: &str, source: &Path, probe_dir: &Path) -> Result<()> {
    let Some(root) = source.parent() else {
        return Ok(());
    };
    let mut pending = relative_includes(text, super::mango_toml(source, text));
    let mut seen = std::collections::BTreeSet::new();
    while let Some(relative) = pending.pop() {
        if !seen.insert(relative.clone()) {
            continue;
        }
        let from = root.join(&relative);
        if !from.is_file() {
            continue;
        }
        let to = probe_dir.join(&relative);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&from, &to)?;
        let nested = std::fs::read_to_string(&from).unwrap_or_default();
        pending.extend(relative_includes(
            &nested,
            super::mango_toml(&from, &nested),
        ));
    }
    Ok(())
}

fn relative_includes(text: &str, toml: bool) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let code = code_before_comment(line, toml);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed
            .split(['=', ' ', '\t'])
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .trim_matches('\'');
        if key != "source" && key != "source_optional" {
            continue;
        }
        for part in trimmed.split(['=', ',', '[', ']', ' ', '\t']) {
            let part = part.trim().trim_matches('"').trim_matches('\'');
            let Some(rest) = part.strip_prefix("./") else {
                continue;
            };
            let path = std::path::PathBuf::from(rest);
            if path
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
            {
                out.push(path);
            }
        }
    }
    out
}

/// Drops an inline comment. TOML treats `#` as a comment outside strings.
/// Legacy MangoWM treats `#` as a comment only at the start of a line or
/// when whitespace precedes it, so an embedded `#` stays part of the path.
fn code_before_comment(line: &str, toml: bool) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(mark) = quote {
            out.push(ch);
            if ch == '\\' && mark == '"' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
                continue;
            }
            if ch == mark {
                quote = None;
            }
            continue;
        }
        if ch == '#'
            && (toml
                || out.is_empty()
                || out.chars().last().is_some_and(char::is_whitespace))
        {
            break;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        }
        out.push(ch);
    }
    out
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
            if multiline_toggles(line, delim) {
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
    let syntax = syntax_outside_comments(line);
    ["\"\"\"", "'''"]
        .into_iter()
        .find(|&delim| delim_count(&syntax, delim) % 2 == 1)
}

/// Keeps string syntax and drops `#` comments, including quotes written in them.
fn syntax_outside_comments(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(mark) = quote {
            out.push(ch);
            if ch == '\\' && mark == '"' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
                continue;
            }
            if ch == mark {
                quote = None;
            }
            continue;
        }
        if ch == '#' {
            break;
        }
        if ch == '"' || ch == '\'' {
            let mut lookahead = chars.clone();
            let triple = lookahead.next() == Some(ch) && lookahead.next() == Some(ch);
            if triple {
                out.push(ch);
                out.push(ch);
                out.push(ch);
                chars.next();
                chars.next();
                // The rest of a multiline opener stays visible to the delimiter count.
                out.extend(chars.by_ref());
                break;
            }
            while let Some(inner) = chars.next() {
                if inner == '\\' && ch == '"' {
                    chars.next();
                    continue;
                }
                if inner == ch {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Whether a continuation line leaves the multiline string, ignoring comments after it closes.
fn multiline_toggles(line: &str, delim: &str) -> bool {
    let bytes = line.as_bytes();
    let needle = delim.as_bytes();
    let mut inside = true;
    let mut toggles = 0;
    let mut index = 0;
    while index < bytes.len() {
        if !inside && bytes[index] == b'#' {
            break;
        }
        if index + needle.len() <= bytes.len() && &bytes[index..index + needle.len()] == needle {
            let mut slashes = 0;
            let mut cursor = index;
            while delim == "\"\"\"" && cursor > 0 && bytes[cursor - 1] == b'\\' {
                slashes += 1;
                cursor -= 1;
            }
            if slashes % 2 == 0 {
                inside = !inside;
                toggles += 1;
                index += needle.len();
                continue;
            }
        }
        index += 1;
    }
    toggles % 2 == 1
}

fn delim_count(line: &str, delim: &str) -> usize {
    let bytes = line.as_bytes();
    let needle = delim.as_bytes();
    let mut count = 0;
    let mut index = 0;
    while index + needle.len() <= bytes.len() {
        if &bytes[index..index + needle.len()] == needle {
            let mut slashes = 0;
            let mut cursor = index;
            while delim == "\"\"\"" && cursor > 0 && bytes[cursor - 1] == b'\\' {
                slashes += 1;
                cursor -= 1;
            }
            if slashes % 2 == 1 {
                index += 1;
                continue;
            }
            count += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    count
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
        let quoted_marks = "[global]\ndrag_tile_small = '\"\"\"'\nborder_radius = 6\n";
        assert_eq!(
            without_rejected_drag_tile_small(quoted_marks),
            "[global]\nborder_radius = 6\n"
        );
        let after_close = "note = \"\"\"\ntext\n\"\"\" # \"\"\"\nborder_radius = 6\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(after_close),
            "note = \"\"\"\ntext\n\"\"\" # \"\"\"\nborder_radius = 6\n"
        );
        let commented = "[global]\n# drag_tile_small = 1 # \"\"\"\nborder_radius = 6\n";
        assert_eq!(
            without_rejected_drag_tile_small(commented),
            "[global]\nborder_radius = 6\n"
        );
        let escaped = "note = \"\"\"\ntext \\\"\"\"\n[global]\ndrag_tile_small=1\n\"\"\"\ndrag_tile_small = 1\n";
        assert_eq!(
            without_rejected_drag_tile_small(escaped),
            "note = \"\"\"\ntext \\\"\"\"\n[global]\ndrag_tile_small=1\n\"\"\"\n"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shared.conf"), "source=./leaf.conf\n").unwrap();
        std::fs::write(dir.path().join("leaf.conf"), "border_radius=6\n").unwrap();
        std::fs::write(dir.path().join("private.dat"), "secret\n").unwrap();
        let probe = tempfile::tempdir().unwrap();
        mirror_relative_includes(
            "[var]\nsource_file = './private.dat'\n[global]\nsource_optional = ['./shared.conf']\n",
            &dir.path().join("config.toml"),
            probe.path(),
        )
        .unwrap();
        assert!(probe.path().join("shared.conf").is_file());
        assert!(probe.path().join("leaf.conf").is_file());
        assert!(!probe.path().join("private.dat").exists());
        let named = probe_path(probe.path(), std::path::Path::new("/etc/mango/config.conf"));
        assert_eq!(named.file_name().and_then(|name| name.to_str()), Some("config.conf"));
        std::fs::write(&named, "candidate\n").unwrap();
        std::fs::create_dir(dir.path().join("check.conf")).unwrap();
        std::fs::write(dir.path().join("check.conf/leaf.conf"), "border_radius=4\n").unwrap();
        mirror_relative_includes(
            "source=./check.conf/leaf.conf\n",
            &dir.path().join("config.conf"),
            probe.path(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&named).unwrap(), "candidate\n");
        assert!(probe.path().join("check.conf/leaf.conf").is_file());
        std::fs::remove_dir_all(dir.path().join("check.conf")).unwrap();
        std::fs::remove_dir_all(probe.path().join("check.conf")).unwrap();
        std::fs::write(dir.path().join("check.conf"), "included\n").unwrap();
        mirror_relative_includes(
            "source=./check.conf\n",
            &dir.path().join("config.conf"),
            probe.path(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&named).unwrap(), "candidate\n");
        assert_eq!(
            std::fs::read_to_string(probe.path().join("check.conf")).unwrap(),
            "included\n"
        );
        std::fs::write(dir.path().join("config.toml"), "unfiltered\n").unwrap();
        let toml_probe = probe_path(probe.path(), std::path::Path::new("/etc/mango/config.toml"));
        std::fs::write(&toml_probe, "filtered\n").unwrap();
        mirror_relative_includes(
            "[global]\nsource = \"/etc/mango/shared.conf\" # ./config.toml\ndrag_tile_small = 1\n",
            &dir.path().join("config.toml"),
            probe.path(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&toml_probe).unwrap(), "filtered\n");
        std::fs::write(dir.path().join("shared#name.conf"), "hashed\n").unwrap();
        mirror_relative_includes(
            "source=./shared#name.conf\n",
            &dir.path().join("config.conf"),
            probe.path(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(probe.path().join("shared#name.conf")).unwrap(),
            "hashed\n"
        );
        assert!(!probe.path().join("shared").exists());
    }
}
