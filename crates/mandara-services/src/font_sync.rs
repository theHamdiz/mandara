//! Push Mandara's typefaces to the desktop (opt-in): fontconfig aliases,
//! GTK / gsettings, Qt (qt5ct / qt6ct) and KDE (`kdeglobals`). Web browsers
//! on Linux follow fontconfig, so the browsers toggle shares that drop-in.
//!
//! Writes are recorded in `~/.config/mandara/generated/font-sync.json` and
//! restored when a target (or the master switch) is turned off, the same
//! way icon-theme apply works: a key someone changed since Mandara set it
//! is left alone.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::icons::apply::{ini_get, ini_set};

/// Record of what Mandara last wrote for system fonts.
const RECORD_FILE: &str = "font-sync.json";
/// Drop-in under `~/.config/fontconfig/conf.d/`.
const FONTCONFIG_REL: &str = "fontconfig/conf.d/50-mandara-fonts.conf";
/// Target prefix in `font-sync.json` for Flatpak per-app fontconfig drop-ins.
const FLATPAK_PREFIX: &str = "flatpak:";
/// Point size used for GTK / Qt / KDE desktop fonts (shell scale is separate).
const POINT_SIZE: u32 = 11;
const GSETTINGS_SCHEMA: &str = "org.gnome.desktop.interface";

/// Which desktop targets to write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub fontconfig: bool,
    pub gtk: bool,
    pub qt: bool,
    pub kde: bool,
    /// Same fontconfig aliases browsers honour on Linux.
    pub browsers: bool,
}

impl Targets {
    pub fn any(self) -> bool {
        self.fontconfig || self.gtk || self.qt || self.kde || self.browsers
    }

    pub fn wants_fontconfig(self) -> bool {
        self.fontconfig || self.browsers
    }
}

fn default_arabic() -> String {
    mandara_config::TypographyConfig::default().arabic_font
}

/// Families Mandara pushes to the desktop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Families {
    pub ui: String,
    pub display: String,
    #[serde(default = "default_arabic")]
    pub arabic: String,
    pub mono: String,
}

impl Families {
    pub fn from_typography(t: &mandara_config::TypographyConfig) -> Self {
        Self { ui: t.ui_font.clone(), display: t.display_font.clone(), arabic: t.arabic_font.clone(), mono: t.mono_font.clone() }
    }

    fn gtk_ui(&self) -> String {
        format!("{} {POINT_SIZE}", self.ui)
    }

    fn gtk_mono(&self) -> String {
        format!("{} {POINT_SIZE}", self.mono)
    }

    fn gtk_document(&self) -> String {
        format!("{} {POINT_SIZE}", self.display)
    }

    /// A qt5ct / qt6ct font string. qt5ct and qt6ct read their files with
    /// `QSettings`, which splits an unquoted value at every comma into a
    /// string list, so the whole Qt font string is written as one quoted
    /// INI string. (`kdeglobals` is read by KConfig, which keeps the commas:
    /// [`Self::kde_font`] stays unquoted.)
    fn qt_font(&self, family: &str) -> String {
        ini_quote(&format!("{family},{POINT_SIZE},-1,5,50,0,0,0,0,0"))
    }

    fn kde_font(&self, family: &str) -> String {
        format!("{family},{POINT_SIZE},-1,5,50,0,0,0,0,0")
    }
}

/// `value` as one quoted `QSettings` INI string: backslashes, quotes and line
/// breaks escaped so nothing in it can end the string or the line.
fn ini_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One file or gsettings key Mandara touched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    /// Relative config path, `fontconfig`, or a `gsettings:<key>` id.
    pub target: String,
    /// Which Studio target owns this write (`fontconfig` covers browsers).
    pub group: String,
    pub value: Option<String>,
    #[serde(default)]
    pub created: bool,
    /// What Mandara last successfully wrote here. Restore compares the
    /// target against this, not the current families, which may have moved
    /// on (or failed to land) since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub families: Option<Families>,
    pub before: Vec<Before>,
}

#[derive(Clone, Debug)]
pub struct ApplyEnv {
    pub config: PathBuf,
    pub record: PathBuf,
    /// Optional `~/.var/app` root so Flatpak apps inherit Mandara's fontconfig drop-in.
    pub flatpak_apps: Option<PathBuf>,
}

impl ApplyEnv {
    pub fn current() -> Self {
        Self {
            config: dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config")),
            record: mandara_config::paths::generated_dir().join(RECORD_FILE),
            flatpak_apps: dirs::home_dir().map(|h| h.join(".var/app")),
        }
    }

    pub fn under(root: &Path) -> Self {
        Self { config: root.join("config"), record: root.join(RECORD_FILE), flatpak_apps: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub changed: Vec<String>,
    pub kept: Vec<String>,
}

/// Outcome of reading one gsettings key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GsettingsRead {
    /// Schema/key present with this value.
    Value(String),
    /// gsettings / schema unavailable — skip this target.
    Unavailable,
}

/// `gsettings` for the three interface font keys.
pub trait FontGsettings {
    fn get(&self, key: &str) -> Result<GsettingsRead, String>;
    fn set(&self, key: &str, value: &str) -> bool;
}

pub struct FontGsettingsCommand;

impl FontGsettings for FontGsettingsCommand {
    fn get(&self, key: &str) -> Result<GsettingsRead, String> {
        let out = match std::process::Command::new("gsettings")
            .args(["get", GSETTINGS_SCHEMA, key])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
        {
            Ok(out) => out,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(GsettingsRead::Unavailable),
            Err(e) => return Err(format!("gsettings get {GSETTINGS_SCHEMA} {key}: {e}")),
        };
        if out.status.success() {
            return Ok(GsettingsRead::Value(unquote(String::from_utf8_lossy(&out.stdout).trim())));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // Missing schema / key: treat as unavailable so apply/restore skip it.
        if err.contains("No such schema") || err.contains("does not contain") || err.contains("No such key") {
            return Ok(GsettingsRead::Unavailable);
        }
        Err(format!("gsettings get {GSETTINGS_SCHEMA} {key} failed: {}", err.trim()))
    }

    fn set(&self, key: &str, value: &str) -> bool {
        std::process::Command::new("gsettings")
            .args(["set", GSETTINGS_SCHEMA, key, value])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

fn unquote(s: &str) -> String {
    s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(s).to_string()
}

/// The ownership record; `Ok(None)` only when there is none. An unreadable
/// or corrupt record is an error, so its saved originals are never dropped.
fn load(path: &Path) -> Result<Option<Record>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    mandara_config::write_atomic(path, text.as_bytes()).map_err(|e| format!("{e:#}"))
}

fn save_record(env: &ApplyEnv, record: &Record) -> Result<(), String> {
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    write(&env.record, &text)
}

/// Unicode ranges covering the Arabic script (Arabic, Supplement, Extended-A/B,
/// and Presentation Forms A/B) so Fontconfig detects Arabic-character queries
/// independently of locale `lang=`.
const ARABIC_SCRIPT_RANGES: &[std::ops::RangeInclusive<u32>] = &[
    0x0600..=0x06FF,
    0x0750..=0x077F,
    0x0870..=0x08FF,
    0xFB50..=0xFBB1,
    0xFBD3..=0xFD3F,
    0xFD50..=0xFD8F,
    0xFD92..=0xFDC7,
    0xFDF0..=0xFDFF,
    0xFE70..=0xFEFC,
];

fn fontconfig_body(f: &Families) -> String {
    use std::fmt::Write as _;

    let ui = xml_escape(&f.ui);
    let display = xml_escape(&f.display);
    let mono = xml_escape(&f.mono);
    let arabic_trimmed = f.arabic.trim();
    let arabic = xml_escape(arabic_trimmed);
    let arabic_slot = if arabic.is_empty() { String::new() } else { format!("<family>{arabic}</family>") };

    let mut out = format!(
        concat!(
            "<?xml version=\"1.0\"?>\n",
            "<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n",
            "<!-- Mandara: Studio → Typography → System fonts. -->\n",
            "<fontconfig>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>sans-serif</family>\n",
            "    <prefer><family>{ui}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>serif</family>\n",
            "    <prefer><family>{display}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>monospace</family>\n",
            "    <prefer><family>{mono}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>system-ui</family>\n",
            "    <prefer><family>{ui}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
        ),
        ui = ui,
        display = display,
        mono = mono,
        arabic_slot = arabic_slot,
    );

    if !arabic_trimmed.is_empty() {
        // Trigger the Arabic override only when Arabic characters are actually
        // selected in `charset`, never on `lang=ar` alone (so Latin-only
        // requests such as monospace faces in Arabic locales stay intact, while
        // Arabic characters under any locale still prefer the configured
        // Arabic family ahead of covering Latin faces like DejaVu Sans).
        // Explicit Arabic calligraphy/scripture fonts keep priority.
        out.push_str(
            "  <match target=\"pattern\">\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Amiri</string></test>\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Amiri Quran</string></test>\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Scheherazade New</string></test>\n\
             \x20   <edit name=\"mandara_ar\" mode=\"assign\">\n\
             \x20     <or>\n",
        );
        for range in ARABIC_SCRIPT_RANGES {
            for cp in range.clone() {
                let _ = writeln!(out, "        <contains><name>charset</name><charset><int>0x{cp:04x}</int></charset></contains>");
            }
        }
        let _ = writeln!(
            out,
            concat!(
                "      </or>\n",
                "    </edit>\n",
                "  </match>\n",
                "  <match target=\"pattern\">\n",
                "    <test name=\"mandara_ar\"><bool>true</bool></test>\n",
                "    <edit name=\"family\" mode=\"prepend\" binding=\"strong\"><string>{arabic}</string></edit>\n",
                "  </match>"
            ),
            arabic = arabic,
        );

        // Append the Arabic fallback strongly to UI/display/common desktop faces
        // so queries without an explicit Arabic `charset` still fall back to it
        // when the primary face lacks Arabic glyphs.
        let mut seen: Vec<&str> = Vec::new();
        for fam in [f.ui.as_str(), f.display.as_str(), f.mono.as_str(), "Adwaita Sans", "Cantarell", "DejaVu Sans", "Noto Sans"] {
            let trimmed = fam.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(arabic_trimmed) || seen.iter().any(|s| s.eq_ignore_ascii_case(trimmed)) {
                continue;
            }
            seen.push(trimmed);
            let esc = xml_escape(trimmed);
            let _ = writeln!(
                out,
                "  <match target=\"pattern\">\n    <test name=\"family\" compare=\"eq\"><string>{esc}</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\"><string>{arabic}</string></edit>\n  </match>",
            );
        }
    }

    out.push_str("</fontconfig>\n");
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn remember(record: &mut Record, target: &str, group: &str, value: Option<String>, created: bool) {
    if !record.before.iter().any(|b| b.target == target) {
        record.before.push(Before { target: target.into(), group: group.into(), value, created, written: None });
    }
}

/// Records that `target` now holds `value` from Mandara; persists the
/// record when that changed what it says.
fn mark_written(env: &ApplyEnv, record: &mut Record, target: &str, value: &str) -> Result<(), String> {
    match record.before.iter_mut().find(|b| b.target == target) {
        Some(before) if before.written.as_deref() != Some(value) => {
            before.written = Some(value.into());
            checkpoint(env, record)
        }
        _ => Ok(()),
    }
}

fn only_headers(text: &str) -> bool {
    text.lines().map(str::trim).all(|l| l.is_empty() || (l.starts_with('[') && l.ends_with(']')))
}

struct IniWrite {
    file: &'static str,
    section: &'static str,
    key: &'static str,
    group: &'static str,
    only_existing: bool,
    value: String,
}

fn ini_target(file: &str, key: &str) -> String {
    format!("{file}::{key}")
}

/// Persist ownership after each successful mutation so a later failure still
/// leaves a restore record for what already landed.
fn checkpoint(env: &ApplyEnv, record: &Record) -> Result<(), String> {
    if record.before.is_empty() {
        match std::fs::remove_file(&env.record) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    } else {
        save_record(env, record)
    }
}

fn remove_file_ok(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn apply_ini(env: &ApplyEnv, record: &mut Record, report: &mut Report, w: IniWrite) -> Result<(), String> {
    let path = env.config.join(w.file);
    let current = std::fs::read_to_string(&path).ok();
    if current.is_none() && w.only_existing {
        return Ok(());
    }
    let text = current.clone().unwrap_or_default();
    let previous = ini_get(&text, w.section, w.key);
    let target = ini_target(w.file, w.key);
    remember(record, &target, w.group, previous.clone(), current.is_none());
    // Own the key before mutating so a write error still restores correctly.
    checkpoint(env, record)?;
    if previous.as_deref() != Some(w.value.as_str()) {
        write(&path, &ini_set(&text, w.section, w.key, Some(&w.value)))?;
        if !report.changed.iter().any(|c| c == w.file) {
            report.changed.push(w.file.into());
        }
    }
    mark_written(env, record, &target, &w.value)
}

fn apply_gsettings(env: &ApplyEnv, gs: &dyn FontGsettings, record: &mut Record, report: &mut Report, key: &str, value: &str) -> Result<(), String> {
    let target = format!("gsettings:{key}");
    let previous = match gs.get(key)? {
        GsettingsRead::Value(v) => v,
        GsettingsRead::Unavailable => return Ok(()),
    };
    remember(record, &target, "gtk", Some(previous.clone()), false);
    checkpoint(env, record)?;
    if previous != value {
        if !gs.set(key, value) {
            return Err(format!("gsettings set {GSETTINGS_SCHEMA} {key} failed"));
        }
        report.changed.push(target.clone());
    }
    mark_written(env, record, &target, value)
}

fn flatpak_fontconfig_targets(env: &ApplyEnv) -> Vec<(String, PathBuf)> {
    let Some(root) = env.flatpak_apps.as_ref() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() || !path.join("config").is_dir() {
                return None;
            }
            let app = entry.file_name().into_string().ok()?;
            if app.is_empty() || app.starts_with('.') {
                return None;
            }
            Some((format!("{FLATPAK_PREFIX}{app}"), path.join("config").join(FONTCONFIG_REL)))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn fontconfig_target_path(env: &ApplyEnv, target: &str) -> Option<PathBuf> {
    if target == FONTCONFIG_REL {
        return Some(env.config.join(FONTCONFIG_REL));
    }
    let app = target.strip_prefix(FLATPAK_PREFIX)?;
    env.flatpak_apps.as_ref().map(|root| root.join(app).join("config").join(FONTCONFIG_REL))
}

fn apply_fontconfig_at(env: &ApplyEnv, record: &mut Record, report: &mut Report, target: &str, path: &Path, body: &str) -> Result<(), String> {
    let current = std::fs::read_to_string(path).ok();
    remember(record, target, "fontconfig", current.clone(), current.is_none());
    checkpoint(env, record)?;
    if current.as_deref() != Some(body) {
        write(path, body)?;
        report.changed.push(target.into());
    }
    mark_written(env, record, target, body)
}

fn apply_fontconfig(env: &ApplyEnv, record: &mut Record, report: &mut Report, families: &Families, errors: &mut Vec<String>) {
    let body = fontconfig_body(families);
    if let Err(err) = apply_fontconfig_at(env, record, report, FONTCONFIG_REL, &env.config.join(FONTCONFIG_REL), &body) {
        errors.push(err);
    }
    for (target, path) in flatpak_fontconfig_targets(env) {
        if let Err(err) = apply_fontconfig_at(env, record, report, &target, &path, &body) {
            errors.push(err);
        }
    }
}

/// Writes the enabled targets; keeps the first record of what was there.
pub fn apply(families: &Families, targets: Targets, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    if !targets.any() {
        return restore_groups(env, gsettings, None);
    }
    let mut record = load(&env.record)?.unwrap_or_default();
    let mut report = Report::default();
    // So a mid-apply restore knows which values Mandara meant to own.
    record.families = Some(families.clone());
    checkpoint(env, &record)?;

    // Drop writes for groups the user turned off.
    let keep = |g: &str| match g {
        "fontconfig" => targets.wants_fontconfig(),
        "gtk" => targets.gtk,
        "qt" => targets.qt,
        "kde" => targets.kde,
        _ => false,
    };
    let off: Vec<String> = record.before.iter().map(|b| b.group.clone()).filter(|g| !keep(g)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if !off.is_empty() {
        match restore_groups_inner(env, gsettings, &mut record, Some(&off)) {
            Ok(partial) => {
                report.changed.extend(partial.changed);
                report.kept.extend(partial.kept);
                // Selective restore may clear `families` when that group held the
                // last entry — re-assert ownership metadata for the targets we keep.
                record.families = Some(families.clone());
                checkpoint(env, &record)?;
            }
            Err(err) => {
                record.families = Some(families.clone());
                let _ = persist_record(env, &record);
                return Err(err);
            }
        }
    }

    let mut errors: Vec<String> = Vec::new();
    if targets.wants_fontconfig() {
        apply_fontconfig(env, &mut record, &mut report, families, &mut errors);
    }
    if targets.gtk {
        for (file, value) in [("gtk-3.0/settings.ini", families.gtk_ui()), ("gtk-4.0/settings.ini", families.gtk_ui())] {
            if let Err(err) = apply_ini(
                env,
                &mut record,
                &mut report,
                IniWrite { file, section: "Settings", key: "gtk-font-name", group: "gtk", only_existing: false, value },
            ) {
                errors.push(err);
            }
        }
        for (key, value) in [
            ("font-name", families.gtk_ui()),
            ("document-font-name", families.gtk_document()),
            ("monospace-font-name", families.gtk_mono()),
        ] {
            if let Err(err) = apply_gsettings(env, gsettings, &mut record, &mut report, key, &value) {
                errors.push(err);
            }
        }
    }
    if targets.qt {
        let general = families.qt_font(&families.ui);
        let fixed = families.qt_font(&families.mono);
        for (file, key, value) in [
            ("qt5ct/qt5ct.conf", "general", general.as_str()),
            ("qt5ct/qt5ct.conf", "fixed", fixed.as_str()),
            ("qt6ct/qt6ct.conf", "general", general.as_str()),
            ("qt6ct/qt6ct.conf", "fixed", fixed.as_str()),
        ] {
            if let Err(err) = apply_ini(
                env,
                &mut record,
                &mut report,
                IniWrite { file, section: "Fonts", key, group: "qt", only_existing: true, value: value.into() },
            ) {
                errors.push(err);
            }
        }
    }
    if targets.kde {
        let ui = families.kde_font(&families.ui);
        let mono = families.kde_font(&families.mono);
        for (key, value) in [("font", ui.as_str()), ("menuFont", ui.as_str()), ("toolBarFont", ui.as_str()), ("smallestReadableFont", ui.as_str()), ("fixed", mono.as_str())] {
            if let Err(err) = apply_ini(env, &mut record, &mut report, IniWrite { file: "kdeglobals", section: "General", key, group: "kde", only_existing: false, value: value.into() }) {
                errors.push(err);
            }
        }
    }

    checkpoint(env, &record)?;
    if errors.is_empty() {
        Ok(report)
    } else {
        Err(errors.join("; "))
    }
}

/// Restores every recorded write (master switch off).
pub fn restore(env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    restore_groups(env, gsettings, None)
}

fn persist_record(env: &ApplyEnv, record: &Record) -> Result<(), String> {
    if record.before.is_empty() {
        remove_file_ok(&env.record)
    } else {
        save_record(env, record)
    }
}

fn restore_groups(env: &ApplyEnv, gsettings: &dyn FontGsettings, only: Option<&[String]>) -> Result<Report, String> {
    let mut record = load(&env.record)?.unwrap_or_default();
    if record.before.is_empty() {
        let _ = std::fs::remove_file(&env.record);
        return Ok(Report::default());
    }
    match restore_groups_inner(env, gsettings, &mut record, only) {
        Ok(report) => {
            persist_record(env, &record)?;
            Ok(report)
        }
        Err(err) => {
            // Keep remaining ownership so a retry can finish the restore.
            let _ = persist_record(env, &record);
            Err(err)
        }
    }
}

fn restore_groups_inner(env: &ApplyEnv, gsettings: &dyn FontGsettings, record: &mut Record, only: Option<&[String]>) -> Result<Report, String> {
    let mut report = Report::default();
    let applied = record.families.clone();
    let mut pending = std::mem::take(&mut record.before);
    let mut keep = Vec::new();
    let idx = 0;
    while idx < pending.len() {
        let before = &pending[idx];
        if only.is_some_and(|groups| !groups.iter().any(|g| g == &before.group)) {
            keep.push(pending.remove(idx));
            continue;
        }
        if before.target.starts_with("gsettings:") {
            let key = before.target.trim_start_matches("gsettings:").to_string();
            let target = before.target.clone();
            let previous = before.value.clone();
            let now = match gsettings.get(&key) {
                Ok(GsettingsRead::Value(v)) => v,
                Ok(GsettingsRead::Unavailable) => {
                    // Schema gone — nothing left to restore.
                    pending.remove(idx);
                    continue;
                }
                Err(err) => {
                    keep.push(pending.remove(idx));
                    keep.extend(pending.drain(idx..));
                    record.before = keep;
                    return Err(err);
                }
            };
            let mandara = before.written.clone().or_else(|| {
                applied.as_ref().map(|f| match key.as_str() {
                    "font-name" => f.gtk_ui(),
                    "document-font-name" => f.gtk_document(),
                    "monospace-font-name" => f.gtk_mono(),
                    _ => String::new(),
                })
            });
            if mandara.as_ref() == Some(&now) {
                match previous {
                    Some(ref old) if gsettings.set(&key, old) => {
                        report.changed.push(target);
                        pending.remove(idx);
                    }
                    Some(_) => {
                        keep.push(pending.remove(idx));
                        keep.extend(pending.drain(idx..));
                        record.before = keep;
                        return Err(format!("gsettings set {GSETTINGS_SCHEMA} {key} failed during restore"));
                    }
                    None => {
                        report.changed.push(target);
                        pending.remove(idx);
                    }
                }
            } else {
                report.kept.push(target);
                keep.push(pending.remove(idx));
            }
            continue;
        }
        if let Some(path) = fontconfig_target_path(env, &before.target) {
            let now = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    pending.remove(idx);
                    continue;
                }
                Err(e) => {
                    keep.push(pending.remove(idx));
                    keep.extend(pending.drain(idx..));
                    record.before = keep;
                    return Err(format!("{}: {e}", path.display()));
                }
            };
            let ours = before.written.clone().or_else(|| applied.as_ref().map(fontconfig_body));
            if ours.as_deref() != Some(now.as_str()) {
                report.kept.push(before.target.clone());
                keep.push(pending.remove(idx));
                continue;
            }
            let created = before.created;
            let old = before.value.clone();
            if let Err(err) = (|| -> Result<(), String> {
                if created {
                    remove_file_ok(&path)?;
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::remove_dir(dir);
                    }
                } else if let Some(old) = &old {
                    write(&path, old)?;
                } else {
                    remove_file_ok(&path)?;
                }
                Ok(())
            })() {
                keep.push(pending.remove(idx));
                keep.extend(pending.drain(idx..));
                record.before = keep;
                return Err(err);
            }
            report.changed.push(before.target.clone());
            pending.remove(idx);
            continue;
        }
        if before.target == FONTCONFIG_REL || before.target.starts_with(FLATPAK_PREFIX) {
            let target = before.target.clone();
            keep.push(pending.remove(idx));
            keep.extend(pending.drain(idx..));
            record.before = keep;
            return Err(format!("Cannot resolve fontconfig restore target: {target}"));
        }
        let Some((rel, section, key)) = ini_meta(&before.target) else {
            keep.push(pending.remove(idx));
            continue;
        };
        let path = env.config.join(rel);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                pending.remove(idx);
                continue;
            }
            Err(e) => {
                keep.push(pending.remove(idx));
                keep.extend(pending.drain(idx..));
                record.before = keep;
                return Err(format!("{}: {e}", path.display()));
            }
        };
        let now = ini_get(&text, section, key);
        let expected = before.written.clone().or_else(|| applied.as_ref().and_then(|f| expected_ini(rel, key, f)));
        if now != expected {
            report.kept.push(before.target.clone());
            keep.push(pending.remove(idx));
            continue;
        }
        let next = ini_set(&text, section, key, before.value.as_deref());
        let created = before.created;
        if let Err(err) = (|| -> Result<(), String> {
            if created && only_headers(&next) {
                remove_file_ok(&path)?;
                if let Some(dir) = path.parent().filter(|d| *d != env.config) {
                    let _ = std::fs::remove_dir(dir);
                }
            } else {
                write(&path, &next)?;
            }
            Ok(())
        })() {
            keep.push(pending.remove(idx));
            keep.extend(pending.drain(idx..));
            record.before = keep;
            return Err(err);
        }
        if !report.changed.iter().any(|c| c == rel) {
            report.changed.push(rel.into());
        }
        pending.remove(idx);
    }
    record.before = keep;
    if record.before.is_empty() {
        record.families = None;
    }
    Ok(report)
}

fn ini_meta(target: &str) -> Option<(&str, &'static str, &str)> {
    let (file, key) = target.split_once("::")?;
    let section = match (file, key) {
        ("gtk-3.0/settings.ini" | "gtk-4.0/settings.ini", "gtk-font-name") => "Settings",
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "general" | "fixed") => "Fonts",
        ("kdeglobals", "font" | "menuFont" | "toolBarFont" | "smallestReadableFont" | "fixed") => "General",
        _ => return None,
    };
    Some((file, section, key))
}

fn expected_ini(file: &str, key: &str, f: &Families) -> Option<String> {
    match (file, key) {
        ("gtk-3.0/settings.ini" | "gtk-4.0/settings.ini", "gtk-font-name") => Some(f.gtk_ui()),
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "general") => Some(f.qt_font(&f.ui)),
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "fixed") => Some(f.qt_font(&f.mono)),
        ("kdeglobals", "fixed") => Some(f.kde_font(&f.mono)),
        ("kdeglobals", "font" | "menuFont" | "toolBarFont" | "smallestReadableFont") => Some(f.kde_font(&f.ui)),
        _ => None,
    }
}

/// Reconcile config → desktop: apply when enabled, restore when not.
pub fn reconcile(cfg: &mandara_config::ShellConfig, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    let sync = &cfg.typography.sync;
    if !sync.enabled {
        return restore(env, gsettings);
    }
    let targets = Targets {
        fontconfig: sync.fontconfig,
        gtk: sync.gtk,
        qt: sync.qt,
        kde: sync.kde,
        browsers: sync.browsers,
    };
    apply(&Families::from_typography(&cfg.typography), targets, env, gsettings)
}

/// Whether Mandara currently owns a system-font record.
pub fn active(env: &ApplyEnv) -> bool {
    // An unreadable record may still own writes: report them as active.
    match load(&env.record) {
        Ok(record) => record.is_some_and(|r| !r.before.is_empty()),
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeGs(RefCell<std::collections::BTreeMap<String, String>>);

    impl FontGsettings for FakeGs {
        fn get(&self, key: &str) -> Result<GsettingsRead, String> {
            Ok(match self.0.borrow().get(key) {
                Some(v) => GsettingsRead::Value(v.clone()),
                None => GsettingsRead::Unavailable,
            })
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.0.borrow_mut().insert(key.into(), value.into());
            true
        }
    }

    fn gs_value(gs: &impl FontGsettings, key: &str) -> Option<String> {
        match gs.get(key).ok()? {
            GsettingsRead::Value(v) => Some(v),
            GsettingsRead::Unavailable => None,
        }
    }

    fn families() -> Families {
        Families { ui: "Inter".into(), display: "Alexandria".into(), arabic: "Alexandria".into(), mono: "CaskaydiaCove Nerd Font Mono".into() }
    }

    #[test]
    fn qt_fonts_are_one_quoted_string_and_kde_fonts_are_not() {
        let f = families();
        assert_eq!(f.qt_font(&f.ui), "\"Inter,11,-1,5,50,0,0,0,0,0\"");
        assert_eq!(f.kde_font(&f.ui), "Inter,11,-1,5,50,0,0,0,0,0");
        assert_eq!(ini_quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        // What is written is what `expected_ini` expects back.
        assert_eq!(expected_ini("qt6ct/qt6ct.conf", "general", &f), Some(f.qt_font(&f.ui)));
        assert_eq!(expected_ini("qt5ct/qt5ct.conf", "fixed", &f), Some(f.qt_font(&f.mono)));
    }

    #[test]
    fn apply_and_restore_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        std::fs::create_dir_all(cfg.join("gtk-3.0")).unwrap();
        std::fs::create_dir_all(cfg.join("qt6ct")).unwrap();
        std::fs::write(cfg.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        std::fs::write(cfg.join("qt6ct/qt6ct.conf"), "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n").unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        gs.0.borrow_mut().insert("document-font-name".into(), "OldDoc 10".into());
        gs.0.borrow_mut().insert("monospace-font-name".into(), "OldMono 10".into());

        let targets = Targets { fontconfig: true, gtk: true, qt: true, kde: true, browsers: true };
        let report = apply(&families(), targets, &env, &gs).unwrap();
        assert!(report.changed.iter().any(|c| c.contains("fontconfig")));
        assert!(cfg.join(FONTCONFIG_REL).exists());
        assert!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap().contains("Inter 11"));
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        let qt = std::fs::read_to_string(cfg.join("qt6ct/qt6ct.conf")).unwrap();
        assert!(qt.contains("general=\"Inter,11,-1,5,50,0,0,0,0,0\"\n"), "{qt}");
        assert!(active(&env));

        let back = restore(&env, &gs).unwrap();
        assert!(back.changed.iter().any(|c| c.contains("gtk-3.0")));
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(!cfg.join(FONTCONFIG_REL).exists());
        assert_eq!(std::fs::read_to_string(cfg.join("qt6ct/qt6ct.conf")).unwrap(), "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n", "the quoted value is recognised as Mandara's and undone");
        assert!(!active(&env));
    }

    #[test]
    fn master_off_via_reconcile_restores() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        reconcile(&cfg, &env, &gs).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists());
        cfg.typography.sync.enabled = false;
        reconcile(&cfg, &env, &gs).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists());
    }

    #[test]
    fn turning_off_one_target_restores_only_that_group() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let all = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), all, &env, &gs).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists());
        assert!(env.config.join("gtk-3.0/settings.ini").exists());
        let no_fc = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), no_fc, &env, &gs).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists(), "fontconfig taken back");
        assert!(env.config.join("gtk-3.0/settings.ini").exists(), "gtk stays");
    }

    /// gsettings that refuse every set — used to prove ownership is retained.
    struct FailSetGs(FakeGs);

    impl FontGsettings for FailSetGs {
        fn get(&self, key: &str) -> Result<GsettingsRead, String> {
            self.0.get(key)
        }
        fn set(&self, _key: &str, _value: &str) -> bool {
            false
        }
    }

    struct FailGetGs(FakeGs);

    impl FontGsettings for FailGetGs {
        fn get(&self, _key: &str) -> Result<GsettingsRead, String> {
            Err("gsettings temporarily unavailable".into())
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.0.set(key, value)
        }
    }

    #[test]
    fn apply_checkpoints_before_later_target_fails() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FailSetGs(FakeGs::default());
        gs.0.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&families(), targets, &env, &gs).is_err());
        assert!(env.config.join(FONTCONFIG_REL).exists(), "fontconfig already written");
        assert!(active(&env), "ownership persisted for restore");
        let record = load(&env.record).unwrap().expect("record");
        assert!(record.before.iter().any(|b| b.target == FONTCONFIG_REL));
        assert!(record.before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    #[test]
    fn gsettings_restore_failure_keeps_ownership() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        let failing = FailSetGs(FakeGs(RefCell::new(gs.0.borrow().clone())));
        assert!(restore(&env, &failing).is_err());
        assert!(active(&env), "failed restore must keep the record");
        let record = load(&env.record).unwrap().expect("record");
        assert!(record.before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    #[test]
    fn selective_restore_reasserts_family_metadata() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let fc_only = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        apply(&families(), fc_only, &env, &gs).unwrap();
        let gtk_only = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), gtk_only, &env, &gs).unwrap();
        let record = load(&env.record).unwrap().expect("record");
        assert_eq!(record.families.as_ref(), Some(&families()), "gtk apply after dropping fontconfig keeps family metadata");
        assert!(record.before.iter().any(|b| b.group == "gtk"));
        assert!(!record.before.iter().any(|b| b.group == "fontconfig"));
    }

    #[test]
    fn gsettings_read_failure_keeps_ownership() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let failing = FailGetGs(FakeGs(RefCell::new(gs.0.borrow().clone())));
        assert!(restore(&env, &failing).is_err());
        assert!(active(&env));
        assert!(load(&env.record).unwrap().unwrap().before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    #[test]
    fn an_unreadable_or_corrupt_record_is_never_discarded() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        assert_eq!(load(&env.record), Ok(None), "absent is not an error");
        std::fs::write(&env.record, b"{ not json").unwrap();
        assert!(restore(&env, &gs).is_err());
        assert!(apply(&families(), Targets { fontconfig: true, ..Targets::default() }, &env, &gs).is_err());
        assert_eq!(std::fs::read(&env.record).unwrap(), b"{ not json", "the corrupt record stays for the user to recover");
        assert!(active(&env));
        std::fs::remove_file(&env.record).unwrap();
        std::fs::create_dir(&env.record).unwrap();
        assert!(restore(&env, &gs).is_err(), "a record that can't be read is an error");
        assert!(env.record.is_dir());
    }

    #[test]
    fn restore_compares_against_what_each_target_last_got() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        std::fs::create_dir_all(env.config.join("gtk-3.0")).unwrap();
        std::fs::write(env.config.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        let both = Targets { fontconfig: true, gtk: true, ..Targets::default() };
        apply(&families(), both, &env, &gs).unwrap();
        // The family changes while GTK is switched off: GTK still holds the
        // old Mandara value and must be undone, not kept as a user edit.
        let moved = Families { ui: "Cairo".into(), ..families() };
        let report = apply(&moved, Targets { fontconfig: true, ..Targets::default() }, &env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(env.config.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert!(!report.kept.iter().any(|k| k.contains("gtk-3.0")), "{report:?}");
        assert!(std::fs::read_to_string(env.config.join(FONTCONFIG_REL)).unwrap().contains("Cairo"));
        let record = load(&env.record).unwrap().expect("record");
        let fc = record.before.iter().find(|b| b.target == FONTCONFIG_REL).unwrap();
        assert_eq!(fc.written.as_deref(), Some(fontconfig_body(&moved).as_str()));
    }

    #[test]
    fn fontconfig_includes_arabic_rules_and_flatpak_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.rufin.rufin/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let f = families();
        let body = fontconfig_body(&f);
        assert!(body.contains("<edit name=\"mandara_ar\" mode=\"assign\">"));
        assert!(body.contains("<int>0x0600</int>"));
        assert!(!body.contains("<test name=\"lang\""));
        assert!(body.contains("<string>Alexandria</string>"));
        assert!(body.contains("<string>Adwaita Sans</string>"));
        assert!(body.contains("<string>Inter</string>"));

        let targets = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        let report = apply(&f, targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.rufin.rufin/config").join(FONTCONFIG_REL);
        assert!(fp_conf.exists(), "flatpak app receives fontconfig drop-in");
        assert!(report.changed.iter().any(|c| c == "flatpak:app.rufin.rufin"));

        restore(&env, &gs).unwrap();
        assert!(!fp_conf.exists(), "flatpak fontconfig drop-in cleanly removed on restore");
    }

    fn build_minimal_ttf(family: &str, ranges: &[(u16, u16)], fixed_pitch: bool) -> Vec<u8> {
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();

        // OS/2 (78 bytes)
        let mut os2 = vec![0u8; 78];
        os2[0..2].copy_from_slice(&1u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
        os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
        os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes()); // firstChar
        os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes()); // lastChar
        tables.push((*b"OS/2", os2));

        // cmap format 4 (Platform 3, Encoding 1)
        let seg_count = ranges.len() + 1;
        let seg_bytes = seg_count * 2;
        let search_range = (1usize << (seg_count.ilog2() as usize)) * 2;
        let entry_selector = seg_count.ilog2() as u16;
        let range_shift = ((seg_count * 2) - search_range) as u16;

        let mut fmt4 = Vec::new();
        fmt4.extend_from_slice(&4u16.to_be_bytes()); // format
        let fmt4_len = (16 + seg_bytes * 4) as u16;
        fmt4.extend_from_slice(&fmt4_len.to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes()); // language
        fmt4.extend_from_slice(&((seg_count * 2) as u16).to_be_bytes());
        fmt4.extend_from_slice(&(search_range as u16).to_be_bytes());
        fmt4.extend_from_slice(&entry_selector.to_be_bytes());
        fmt4.extend_from_slice(&range_shift.to_be_bytes());
        for &(_, end) in ranges {
            fmt4.extend_from_slice(&end.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
        for &(start, _) in ranges {
            fmt4.extend_from_slice(&start.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        for &(start, _) in ranges {
            let delta = (1i32 - i32::from(start)) as i16;
            fmt4.extend_from_slice(&delta.to_be_bytes());
        }
        fmt4.extend_from_slice(&1i16.to_be_bytes());
        for _ in 0..seg_count {
            fmt4.extend_from_slice(&0u16.to_be_bytes());
        }

        let mut cmap = Vec::new();
        cmap.extend_from_slice(&0u16.to_be_bytes()); // version
        cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
        cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID: Windows
        cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID: Unicode BMP
        cmap.extend_from_slice(&12u32.to_be_bytes()); // offset
        cmap.extend_from_slice(&fmt4);
        tables.push((*b"cmap", cmap));

        // glyf (4 bytes empty glyph data)
        tables.push((*b"glyf", vec![0u8; 4]));

        // head (54 bytes)
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
        head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
        head[40..42].copy_from_slice(&1000i16.to_be_bytes()); // xMax
        head[42..44].copy_from_slice(&1000i16.to_be_bytes()); // yMax
        tables.push((*b"head", head));

        // hhea (36 bytes)
        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&2u16.to_be_bytes()); // numberOfHMetrics
        tables.push((*b"hhea", hhea));

        // hmtx (2 glyphs * 4 bytes)
        let mut hmtx = Vec::new();
        hmtx.extend_from_slice(&500u16.to_be_bytes());
        hmtx.extend_from_slice(&0i16.to_be_bytes());
        hmtx.extend_from_slice(&500u16.to_be_bytes());
        hmtx.extend_from_slice(&0i16.to_be_bytes());
        tables.push((*b"hmtx", hmtx));

        // loca (short format: 3 u16 entries = 6 bytes)
        tables.push((*b"loca", vec![0u8; 6]));

        // maxp (6 bytes v0.5 or 32 bytes v1.0)
        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&2u16.to_be_bytes()); // numGlyphs
        tables.push((*b"maxp", maxp));

        // name (NameID 1, 2, 4, 6 in UTF-16BE)
        let records = [(1u16, family), (2, "Regular"), (4, family), (6, family)];
        let mut strings = Vec::new();
        let mut recs = Vec::new();
        for (id, val) in records {
            let off = strings.len() as u16;
            for code in val.encode_utf16() {
                strings.extend_from_slice(&code.to_be_bytes());
            }
            let len = (strings.len() as u16) - off;
            recs.push((id, len, off));
        }
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes()); // format
        name.extend_from_slice(&(recs.len() as u16).to_be_bytes());
        name.extend_from_slice(&((6 + recs.len() * 12) as u16).to_be_bytes());
        for (id, len, off) in recs {
            name.extend_from_slice(&3u16.to_be_bytes()); // platformID
            name.extend_from_slice(&1u16.to_be_bytes()); // encodingID
            name.extend_from_slice(&0x0409u16.to_be_bytes()); // en-US
            name.extend_from_slice(&id.to_be_bytes());
            name.extend_from_slice(&len.to_be_bytes());
            name.extend_from_slice(&off.to_be_bytes());
        }
        name.extend_from_slice(&strings);
        tables.push((*b"name", name));

        // post (32 bytes v3.0)
        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        post[12..16].copy_from_slice(&(if fixed_pitch { 1u32 } else { 0u32 }).to_be_bytes());
        tables.push((*b"post", post));

        tables.sort_by_key(|(tag, _)| *tag);
        let num_tables = tables.len() as u16;
        let entry_sel = num_tables.ilog2() as u16;
        let search_r = (1u16 << entry_sel) * 16;
        let range_s = num_tables * 16 - search_r;

        let mut sfnt = Vec::new();
        sfnt.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        sfnt.extend_from_slice(&num_tables.to_be_bytes());
        sfnt.extend_from_slice(&search_r.to_be_bytes());
        sfnt.extend_from_slice(&entry_sel.to_be_bytes());
        sfnt.extend_from_slice(&range_s.to_be_bytes());

        let header_size = 12 + tables.len() * 16;
        let mut offset = header_size;
        for (tag, data) in &tables {
            sfnt.extend_from_slice(tag);
            sfnt.extend_from_slice(&0u32.to_be_bytes());
            sfnt.extend_from_slice(&(offset as u32).to_be_bytes());
            sfnt.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            sfnt.extend_from_slice(&data);
            while sfnt.len() % 4 != 0 {
                sfnt.push(0);
            }
        }
        sfnt
    }

    #[test]
    fn fontconfig_prefers_arabic_only_for_arabic_codepoints() {
        let Ok(probe) = std::process::Command::new("fc-match").arg("--version").output() else {
            return;
        };
        if !probe.status.success() {
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let fonts_dir = root.path().join("fonts");
        let cache_dir = root.path().join("fc-cache");
        let home_dir = root.path().join("home");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();

        // Simulate DejaVu Sans (covers both Latin and Arabic), TestMono (Latin),
        // TestArabic (Arabic), and Amiri (explicit Arabic calligraphy).
        std::fs::write(fonts_dir.join("DejaVuSans.ttf"), build_minimal_ttf("DejaVu Sans", &[(0x0020, 0x007E), (0x0600, 0x06FF)], false)).unwrap();
        std::fs::write(fonts_dir.join("TestMono.ttf"), build_minimal_ttf("TestMono", &[(0x0020, 0x007E)], true)).unwrap();
        std::fs::write(fonts_dir.join("TestArabic.ttf"), build_minimal_ttf("TestArabic", &[(0x0600, 0x06FF)], false)).unwrap();
        std::fs::write(fonts_dir.join("Amiri.ttf"), build_minimal_ttf("Amiri", &[(0x0600, 0x06FF)], false)).unwrap();

        let f = Families {
            ui: "DejaVu Sans".into(),
            display: "DejaVu Sans".into(),
            mono: "TestMono".into(),
            arabic: "TestArabic".into(),
        };
        let rules_path = root.path().join("mandara.conf");
        std::fs::write(&rules_path, fontconfig_body(&f)).unwrap();

        let fc_conf = root.path().join("fonts.conf");
        std::fs::write(
            &fc_conf,
            format!(
                "<?xml version=\"1.0\"?>\n\
                 <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
                 <fontconfig>\n\
                   <dir>{}</dir>\n\
                   <cachedir>{}</cachedir>\n\
                   <include>{}</include>\n\
                 </fontconfig>\n",
                fonts_dir.display(),
                cache_dir.display(),
                rules_path.display(),
            ),
        )
        .unwrap();

        let fc_match = |pat: &str| -> String {
            let out = std::process::Command::new("fc-match")
                .env("FONTCONFIG_FILE", &fc_conf)
                .env("HOME", &home_dir)
                .args(["-f", "%{family}", pat])
                .output()
                .expect("fc-match runs");
            assert!(out.status.success(), "fc-match failed for {pat}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };

        // Latin UI font stays primary under en and ar locales when no Arabic codepoint is queried.
        assert_eq!(fc_match("DejaVu Sans:lang=en"), "DejaVu Sans");
        assert_eq!(fc_match("DejaVu Sans:lang=en:charset=0041"), "DejaVu Sans");
        assert_eq!(fc_match("TestMono:lang=ar"), "TestMono");
        assert_eq!(fc_match("TestMono:lang=ar:charset=0041"), "TestMono");

        // Arabic codepoints under any locale switch to the configured Arabic face even if UI covers Arabic.
        assert_eq!(fc_match("DejaVu Sans:lang=en:charset=0627"), "TestArabic");
        assert_eq!(fc_match("TestMono:lang=ar:charset=0627"), "TestArabic");
        assert_eq!(fc_match("sans-serif:lang=en:charset=0627"), "TestArabic");

        // Explicit calligraphy fonts remain unaffected.
        assert_eq!(fc_match("Amiri:lang=ar:charset=0627"), "Amiri");
    }

    #[test]
    fn fontconfig_write_error_does_not_skip_later_targets() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        // Block `env.config/fontconfig` by placing a regular file where its directory goes.
        std::fs::create_dir_all(&env.config).unwrap();
        std::fs::write(env.config.join("fontconfig"), b"not a directory").unwrap();
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&families(), targets, &env, &gs).is_err(), "failed fontconfig target is still reported");
        assert!(env.config.join("gtk-3.0/settings.ini").exists(), "GTK still updated despite fontconfig failure");
        assert!(env.config.join("gtk-4.0/settings.ini").exists(), "GTK4 still updated despite fontconfig failure");
    }

    #[test]
    fn unresolved_flatpak_restore_returns_error_and_preserves_record() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.example.App/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.example.App/config").join(FONTCONFIG_REL);
        assert!(fp_conf.exists());

        env.flatpak_apps = None;
        let err = restore(&env, &gs).expect_err("unresolved flatpak target must fail restore");
        assert!(err.contains("flatpak:app.example.App"), "unexpected error: {err}");
        let rec = load(&env.record).unwrap().expect("record preserved");
        assert!(rec.before.iter().any(|b| b.target == "flatpak:app.example.App"), "flatpak entry kept in record");
        assert!(fp_conf.exists(), "file untouched while flatpak root unavailable");

        env.flatpak_apps = Some(flatpak);
        restore(&env, &gs).unwrap();
        assert!(!fp_conf.exists(), "once root returns, restore removes the drop-in cleanly");
    }

    #[test]
    fn selective_restore_in_apply_persists_partial_progress_on_error() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.example.App/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.example.App/config").join(FONTCONFIG_REL);
        let user_conf = env.config.join(FONTCONFIG_REL);
        assert!(fp_conf.exists() && user_conf.exists());

        // Turn off fontconfig while its flatpak root is gone: the local user drop-in restores,
        // flatpak fails, and the saved record must keep only the unresolved entries plus GTK.
        env.flatpak_apps = None;
        let next_targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        let err = apply(&families(), next_targets, &env, &gs).expect_err("unresolved flatpak must abort apply");
        assert!(err.contains("flatpak:app.example.App"), "unexpected error: {err}");
        assert!(!user_conf.exists(), "user drop-in restored and dropped from record");
        let rec = load(&env.record).unwrap().expect("record preserved");
        assert!(rec.before.iter().any(|b| b.target == "flatpak:app.example.App"), "unresolved flatpak kept");
        assert!(rec.before.iter().all(|b| b.target == "flatpak:app.example.App" || b.group == "gtk"), "resolved fontconfig entry removed: {:?}", rec.before);
        assert!(rec.families.is_some(), "ownership families kept for retry");
    }
}
