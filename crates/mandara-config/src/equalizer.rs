//! The equalizer's settings, presets and preset files,
//! `[plugins.settings.equalizer]` (Studio → Audio & media → Equalizer).
//!
//! The equalizer is a ten-band graphic equalizer: a low shelf at 31 Hz,
//! peaking filters an octave apart from 62 Hz to 8 kHz and a high shelf at
//! 16 kHz, each ±12 dB, after a preamp. PipeWire's `filter-chain` does the
//! processing (`mandara_services::equalizer`); this module only holds the
//! numbers, so it is pure and shared by the shell and Studio.
//!
//! * **Presets.** Built-in ones ([`BUILTINS`], never changed), your own
//!   ([`UserPreset`], saved, renamed, deleted, imported and exported) and
//!   *Custom*, where moving a band of a built-in preset lands. Moving a band
//!   of one of your presets changes that preset.
//! * **Per device.** Each output can have its own preset ([`EqualizerSettings::devices`],
//!   keyed by the device's stable node name); the others use the main one.
//! * **Clipping protection.** With automatic preamp on, the preamp is minus
//!   the curve's highest point ([`auto_preamp`]); off, each preset's own preamp.
//! * **Preset files** ([`file`]): a small TOML file, documented in
//!   `docs/plugins.md#equalizer`, bounded in size and checked strictly.
//!
//! Unknown keys are ignored and invalid values fall back to their defaults
//! one by one; [`EqualizerSettings::from_plugins`] returns sanitized values.

use std::collections::BTreeMap;

use mandara_i18n::{t, tf, tk};
use serde::{Deserialize, Serialize};

/// The plugin id, also the name of its settings table.
pub const EQUALIZER_ID: &str = "equalizer";
/// Number of bands.
pub const BAND_COUNT: usize = 10;
/// Band centre (peaking) or corner (shelf) frequencies, Hz.
pub const BANDS_HZ: [f32; BAND_COUNT] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// Band gain range, dB.
pub const GAIN_RANGE_DB: (f32, f32) = (-12.0, 12.0);
/// Manual preamp range, dB.
pub const PREAMP_RANGE_DB: (f32, f32) = (-24.0, 6.0);
/// Gains and preamps are kept to this step, dB (a tenth).
pub const GAIN_STEP_DB: f32 = 0.1;
/// Q of the shelves: a slope of one (no overshoot).
pub const SHELF_Q: f32 = 0.707;
/// Q of the peaking bands: about one octave wide, matching their spacing.
pub const PEAK_Q: f32 = 1.41;
/// The preset that band moves on a built-in preset land in.
pub const CUSTOM_ID: &str = "custom";
/// The preset used when nothing (or something unknown) is chosen.
pub const DEFAULT_PRESET: &str = "flat";
/// Longest preset name, in characters.
pub const MAX_NAME_CHARS: usize = 48;
/// Most user presets kept.
pub const MAX_PRESETS: usize = 64;
/// Most per-device choices kept.
pub const MAX_DEVICES: usize = 64;
/// Longest device key accepted (PipeWire node names are far shorter).
pub const MAX_DEVICE_CHARS: usize = 256;

/// Ten gains, dB, in band order.
pub type Gains = [f32; BAND_COUNT];

/// The kind of biquad a band uses, by PipeWire's builtin filter label.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    LowShelf,
    Peaking,
    HighShelf,
}

impl Filter {
    /// PipeWire's `filter-chain` builtin label.
    pub fn label(self) -> &'static str {
        match self {
            Filter::LowShelf => "bq_lowshelf",
            Filter::Peaking => "bq_peaking",
            Filter::HighShelf => "bq_highshelf",
        }
    }

    pub fn q(self) -> f32 {
        match self {
            Filter::Peaking => PEAK_Q,
            Filter::LowShelf | Filter::HighShelf => SHELF_Q,
        }
    }
}

/// The filter of band `i`: shelves at the ends, peaking in between.
pub fn band_filter(i: usize) -> Filter {
    match i {
        0 => Filter::LowShelf,
        i if i + 1 == BAND_COUNT => Filter::HighShelf,
        _ => Filter::Peaking,
    }
}

/// A gain (or preamp) clamped to `range` and snapped to [`GAIN_STEP_DB`];
/// `0` when it isn't a number.
pub fn clamp_db(v: f32, (lo, hi): (f32, f32)) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let snapped = (v.clamp(lo, hi) / GAIN_STEP_DB).round() * GAIN_STEP_DB;
    // `-0.0` reads as "-0.0 dB".
    if snapped == 0.0 { 0.0 } else { snapped }
}

/// How many points of the curve [`auto_preamp`] looks at (about 25 an octave).
const PEAK_POINTS: usize = 256;
/// How many points [`auto_preamp`] looks at between the neighbours of each
/// local maximum: the true peak can fall between two samples.
const PEAK_REFINE_POINTS: usize = 64;

/// How far below the highest sample a local maximum can sit and still hide
/// the true peak: far more than the curve can rise between two of the
/// [`PEAK_POINTS`] samples (checked by a test), so lower maxima are skipped
/// without missing a peak.
const PEAK_REFINE_WINDOW_DB: f32 = 0.5;

/// How far above a whole step [`auto_preamp`] still takes a peak for that
/// step: float error in the response, not a boost.
const PEAK_EPSILON_DB: f32 = 1e-4;

/// Sample rates PipeWire runs a graph at, from 32 kHz (the lowest that
/// holds the 16 kHz band) up. A biquad's curve shifts with the rate, most
/// at the low ones, so [`auto_preamp`] covers each of them.
const PEAK_RATES_HZ: [f32; 6] = [32_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0];

/// Clipping protection: minus the curve's highest point at any of
/// [`PEAK_RATES_HZ`], `0` when nothing is boosted. Neighbouring bands
/// overlap, so that point can be above the largest gain; never less than
/// that gain, which a shelf only reaches outside the curve's range.
/// Rounded up to [`GAIN_STEP_DB`].
pub fn auto_preamp(gains: &Gains) -> f32 {
    thread_local! {
        /// The last answer: the panel asks for it every frame.
        static LAST: std::cell::Cell<Option<([u32; BAND_COUNT], f32)>> = const { std::cell::Cell::new(None) };
    }
    let gains = gains.map(|g| clamp_db(g, GAIN_RANGE_DB));
    let key = gains.map(f32::to_bits);
    if let Some((last, preamp)) = LAST.get()
        && last == key
    {
        return preamp;
    }
    // The frequencies are the same at every rate: worked out once.
    let hz: [f32; PEAK_POINTS] = std::array::from_fn(|n| response::frequency(n, PEAK_POINTS));
    let peak = PEAK_RATES_HZ.into_iter().map(|rate| peak_at(&gains, &hz, rate)).chain(gains).fold(0.0_f32, f32::max);
    // Only float error is forgiven: a real boost of any size is covered.
    let steps = ((peak - PEAK_EPSILON_DB) / GAIN_STEP_DB).ceil();
    let preamp = if steps > 0.0 { clamp_db(-steps * GAIN_STEP_DB, PREAMP_RANGE_DB) } else { 0.0 };
    LAST.set(Some((key, preamp)));
    preamp
}

/// The highest point of the curve of `gains` run at `rate`: at the
/// [`PEAK_POINTS`] frequencies `hz` over the audible range, then
/// [`PEAK_REFINE_POINTS`] between the neighbours of every local maximum
/// within [`PEAK_REFINE_WINDOW_DB`] of the highest, where the true peak can
/// fall. Two close peaks can swap places between
/// samples, so the highest sample alone can point at the wrong one (no
/// allocation).
fn peak_at(gains: &Gains, hz: &[f32; PEAK_POINTS], rate: f32) -> f32 {
    let bands = response::filters_at(gains, rate);
    let at = |hz: f32| response::total_db(&bands, hz, rate);
    let db: [f32; PEAK_POINTS] = std::array::from_fn(|n| at(hz[n]));
    let coarse = db.iter().copied().fold(f32::MIN, f32::max);
    let mut peak = coarse;
    for n in 0..PEAK_POINTS {
        let (before, after) = (db[n.saturating_sub(1)], db[(n + 1).min(PEAK_POINTS - 1)]);
        if db[n] < before || db[n] < after || db[n] < coarse - PEAK_REFINE_WINDOW_DB {
            continue;
        }
        let (lo, hi) = (hz[n.saturating_sub(1)], hz[(n + 1).min(PEAK_POINTS - 1)]);
        let step = (hi / lo).powf(1.0 / PEAK_REFINE_POINTS as f32);
        peak = std::iter::successors(Some(lo), |f| Some(f * step)).take(PEAK_REFINE_POINTS + 1).map(at).fold(peak, f32::max);
    }
    peak
}

/// The preamp in effect for `curve`: [`auto_preamp`] when `auto`, else
/// the curve's own.
pub fn preamp_for(curve: &Curve, auto: bool) -> f32 {
    if auto { auto_preamp(&curve.gains) } else { clamp_db(curve.preamp, PREAMP_RANGE_DB) }
}

/// A set of gains with its manual preamp.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    pub gains: Gains,
    /// Used when automatic preamp is off, dB.
    pub preamp: f32,
}

impl Default for Curve {
    fn default() -> Self {
        Self { gains: [0.0; BAND_COUNT], preamp: 0.0 }
    }
}

impl Curve {
    pub const fn new(gains: Gains) -> Self {
        Self { gains, preamp: 0.0 }
    }

    /// Every value in range.
    pub fn sanitized(mut self) -> Self {
        for g in &mut self.gains {
            *g = clamp_db(*g, GAIN_RANGE_DB);
        }
        self.preamp = clamp_db(self.preamp, PREAMP_RANGE_DB);
        self
    }
}

/// A preset shipped with Mandara.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuiltinPreset {
    /// Stable id (config, commands).
    pub id: &'static str,
    /// English name (`tk`; shown with `tr`).
    pub label: &'static str,
    pub gains: Gains,
}

/// The built-in presets.
pub const BUILTINS: &[BuiltinPreset] = &[
    BuiltinPreset { id: "flat", label: tk("Flat"), gains: [0.0; BAND_COUNT] },
    BuiltinPreset { id: "bass-boost", label: tk("Bass boost"), gains: [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0] },
    BuiltinPreset { id: "vocal", label: tk("Vocal"), gains: [-3.0, -2.0, -1.0, 0.5, 2.0, 3.0, 3.0, 2.0, 0.5, -1.0] },
    // Quiet listening: less rumble and hiss, voices kept clear.
    BuiltinPreset { id: "night", label: tk("Night"), gains: [-6.0, -4.5, -2.5, -1.0, 0.0, 1.0, 1.5, 0.0, -2.5, -4.5] },
    BuiltinPreset { id: "treble-boost", label: tk("Treble boost"), gains: [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 4.0, 5.0, 6.0] },
    // A loudness contour: lows and highs up, as quiet playback needs.
    BuiltinPreset { id: "loudness", label: tk("Loudness"), gains: [5.0, 4.0, 2.0, 0.0, -1.0, -1.0, 0.0, 1.5, 3.0, 4.0] },
    BuiltinPreset { id: "rock", label: tk("Rock"), gains: [5.0, 4.0, 3.0, 1.0, -1.0, -1.0, 1.0, 3.0, 4.0, 4.0] },
    // Small laptop speakers: no deep bass to push, more presence.
    BuiltinPreset { id: "laptop", label: tk("Laptop speakers"), gains: [-4.0, -2.0, 1.5, 2.5, 1.0, 0.0, 1.0, 2.5, 2.0, 1.0] },
];

/// The built-in preset with id `id`.
pub fn builtin(id: &str) -> Option<&'static BuiltinPreset> {
    BUILTINS.iter().find(|b| b.id == id)
}

/// One of your presets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserPreset {
    pub name: String,
    pub gains: Gains,
    #[serde(default)]
    pub preamp: f32,
}

impl UserPreset {
    pub fn curve(&self) -> Curve {
        Curve { gains: self.gains, preamp: self.preamp }.sanitized()
    }
}

/// Why a preset name was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    /// Control characters, path separators or a leading dot.
    BadCharacters,
    /// The id or name of a built-in preset, or "Custom".
    Reserved,
    Taken,
    /// Already [`MAX_PRESETS`] presets.
    TooMany,
}

impl NameError {
    pub fn message(self) -> String {
        match self {
            NameError::Empty => t("Give the preset a name").to_string(),
            NameError::TooLong => tf("Preset names are at most {count} characters", &[("count", &MAX_NAME_CHARS)]),
            NameError::BadCharacters => t("Preset names can't start with a dot or contain slashes or control characters").to_string(),
            NameError::Reserved => t("That name belongs to a built-in preset").to_string(),
            NameError::Taken => t("You already have a preset with that name").to_string(),
            NameError::TooMany => tf("At most {count} presets can be saved; delete one first", &[("count", &MAX_PRESETS)]),
        }
    }
}

/// Whether `name` is the id or English name of a built-in preset, or Custom.
fn reserved(name: &str) -> bool {
    name.eq_ignore_ascii_case(CUSTOM_ID) || name.eq_ignore_ascii_case("Custom") || BUILTINS.iter().any(|b| name.eq_ignore_ascii_case(b.id) || name.eq_ignore_ascii_case(b.label))
}

/// `name`, trimmed, when it may name a preset of yours. Names never reach a
/// path: export file names come from [`file::file_name`].
pub fn validate_name(name: &str) -> Result<String, NameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NameError::TooLong);
    }
    if name.starts_with('.') || name.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return Err(NameError::BadCharacters);
    }
    if reserved(name) {
        return Err(NameError::Reserved);
    }
    Ok(name.to_string())
}

/// Which preset a name stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PresetRef<'a> {
    Builtin(&'static BuiltinPreset),
    Custom,
    User(&'a UserPreset),
}

impl PresetRef<'_> {
    /// The canonical name stored in the settings.
    pub fn key(&self) -> &str {
        match self {
            PresetRef::Builtin(b) => b.id,
            PresetRef::Custom => CUSTOM_ID,
            PresetRef::User(u) => &u.name,
        }
    }

    /// The name to show, translated.
    pub fn display(&self) -> String {
        match self {
            PresetRef::Builtin(b) => mandara_i18n::tr(b.label),
            PresetRef::Custom => t("Custom").to_string(),
            PresetRef::User(u) => u.name.clone(),
        }
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self, PresetRef::Builtin(_))
    }
}

/// `[plugins.settings.equalizer]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqualizerSettings {
    /// The equalizer is running (while the plugin is on).
    pub on: bool,
    /// The preset for every output without its own.
    pub preset: String,
    /// Clipping protection: the preamp follows the curve's highest point.
    pub auto_preamp: bool,
    /// The Custom preset.
    pub custom: Curve,
    /// Your presets.
    pub presets: Vec<UserPreset>,
    /// Output device (stable node name) → its own preset.
    pub devices: BTreeMap<String, String>,
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self { on: false, preset: DEFAULT_PRESET.to_string(), auto_preamp: true, custom: Curve::default(), presets: Vec::new(), devices: BTreeMap::new() }
    }
}

impl EqualizerSettings {
    /// The settings in `[plugins.settings.equalizer]`, every value in range.
    pub fn from_plugins(plugins: &crate::PluginsConfig) -> Self {
        plugins.settings.get(EQUALIZER_ID).map(Self::from_table).unwrap_or_default()
    }

    /// [`Self::from_plugins`] for one table: an invalid value falls back on
    /// its own, never resetting its neighbours.
    pub fn from_table(table: &toml::Table) -> Self {
        let parse = |t: &toml::Table| toml::Value::Table(t.clone()).try_into::<Self>();
        if let Ok(s) = parse(table) {
            return s.sanitized();
        }
        let mut out = toml::Table::try_from(Self::default()).unwrap_or_default();
        for (key, value) in table {
            let mut trial = out.clone();
            trial.insert(key.clone(), value.clone());
            if parse(&trial).is_ok() {
                out = trial;
            }
        }
        parse(&out).unwrap_or_default().sanitized()
    }

    /// Writes these settings into `[plugins.settings.equalizer]`: only the
    /// values that differ from the defaults.
    pub fn store(&self, plugins: &mut crate::PluginsConfig) {
        let (Ok(table), Ok(base)) = (toml::Table::try_from(self), toml::Table::try_from(Self::default())) else { return };
        let table: toml::Table = table.into_iter().filter(|(k, v)| base.get(k) != Some(v)).collect();
        if table.is_empty() {
            plugins.settings.remove(EQUALIZER_ID);
        } else {
            plugins.settings.insert(EQUALIZER_ID.to_string(), table);
        }
    }

    /// Every value in range: gains clamped, bad or duplicate preset names
    /// dropped, lists bounded, unknown preset choices back to the default.
    pub fn sanitized(mut self) -> Self {
        self.custom = self.custom.sanitized();
        self.rename_taken_names();
        let mut seen: Vec<String> = Vec::new();
        self.presets.retain_mut(|p| {
            let Ok(name) = validate_name(&p.name) else { return false };
            if seen.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                return false;
            }
            seen.push(name.clone());
            p.name = name;
            let c = p.curve();
            (p.gains, p.preamp) = (c.gains, c.preamp);
            true
        });
        self.presets.truncate(MAX_PRESETS);
        self.preset = self.canonical(&self.preset).unwrap_or(DEFAULT_PRESET).to_string();
        let devices = std::mem::take(&mut self.devices);
        self.devices = devices
            .into_iter()
            .filter(|(device, _)| !device.trim().is_empty() && device.chars().count() <= MAX_DEVICE_CHARS)
            .filter_map(|(device, preset)| self.canonical(&preset).map(|key| (device, key.to_string())))
            .take(MAX_DEVICES)
            .collect();
        self
    }

    /// A preset of yours whose name a newer built-in took (Rock) keeps its
    /// curve under the first free "Name 2", "Name 3"…, and so do the main
    /// and per-output choices that named it.
    fn rename_taken_names(&mut self) {
        for i in 0..self.presets.len() {
            let old = self.presets[i].name.trim().to_string();
            if validate_name(&old) != Err(NameError::Reserved) {
                continue;
            }
            let taken = |name: &str| self.presets.iter().any(|p| p.name.trim().eq_ignore_ascii_case(name));
            let Some(new) = (2..=MAX_PRESETS + 1).map(|n| format!("{old} {n}")).find(|c| validate_name(c).is_ok() && !taken(c)) else { continue };
            for choice in std::iter::once(&mut self.preset).chain(self.devices.values_mut()) {
                if choice.trim().eq_ignore_ascii_case(&old) {
                    choice.clone_from(&new);
                }
            }
            self.presets[i].name = new;
        }
    }

    /// The preset `name` stands for: a built-in's id or English or shown
    /// name, Custom, or one of yours (case-insensitive).
    pub fn find(&self, name: &str) -> Option<PresetRef<'_>> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if let Some(b) = BUILTINS.iter().find(|b| name.eq_ignore_ascii_case(b.id) || name.eq_ignore_ascii_case(b.label) || name == mandara_i18n::tr(b.label)) {
            return Some(PresetRef::Builtin(b));
        }
        if name.eq_ignore_ascii_case(CUSTOM_ID) || name == t("Custom") {
            return Some(PresetRef::Custom);
        }
        self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name)).map(PresetRef::User)
    }

    fn canonical(&self, name: &str) -> Option<&str> {
        self.find(name).map(|p| match p {
            PresetRef::Builtin(b) => b.id,
            PresetRef::Custom => CUSTOM_ID,
            PresetRef::User(u) => u.name.as_str(),
        })
    }

    /// Every preset in display order: built-ins, Custom, then yours.
    pub fn all(&self) -> impl Iterator<Item = PresetRef<'_>> {
        BUILTINS.iter().map(PresetRef::Builtin).chain(std::iter::once(PresetRef::Custom)).chain(self.presets.iter().map(PresetRef::User))
    }

    /// The curve of `preset`.
    pub fn curve_of(&self, preset: PresetRef<'_>) -> Curve {
        match preset {
            PresetRef::Builtin(b) => Curve::new(b.gains),
            PresetRef::Custom => self.custom,
            PresetRef::User(u) => u.curve(),
        }
    }

    /// The preset in effect on `device` (its own, else the main one).
    pub fn preset_for(&self, device: Option<&str>) -> PresetRef<'_> {
        let chosen = device.and_then(|d| self.devices.get(d)).map(String::as_str).unwrap_or(&self.preset);
        self.find(chosen).or_else(|| self.find(DEFAULT_PRESET)).unwrap_or(PresetRef::Builtin(&BUILTINS[0]))
    }

    /// The curve and preamp in effect on `device`.
    pub fn effective(&self, device: Option<&str>) -> (Curve, f32) {
        let curve = self.curve_of(self.preset_for(device));
        (curve, preamp_for(&curve, self.auto_preamp))
    }

    /// Chooses `name` for `device` when it has its own preset, else as the
    /// main preset. `None` as the name for a device returns it to the main
    /// preset.
    pub fn select(&mut self, name: &str, device: Option<&str>) -> Result<String, String> {
        let key = self.canonical(name).ok_or_else(|| tf("No equalizer preset named \"{name}\"; see `mandara msg equalizer presets`", &[("name", &name)]))?.to_string();
        match device.filter(|d| self.devices.contains_key(*d)) {
            Some(d) => {
                self.devices.insert(d.to_string(), key.clone());
            }
            None => self.preset = key.clone(),
        }
        Ok(key)
    }

    /// Gives `device` its own preset (`Some`) or returns it to the main one.
    pub fn set_device(&mut self, device: &str, preset: Option<&str>) -> Result<(), String> {
        let device = device.trim();
        if device.is_empty() || device.chars().count() > MAX_DEVICE_CHARS {
            return Err(t("Name an output device; see `mandara msg audio devices`").to_string());
        }
        match preset {
            None => {
                self.devices.remove(device);
            }
            Some(name) => {
                let key = self.canonical(name).ok_or_else(|| tf("No equalizer preset named \"{name}\"; see `mandara msg equalizer presets`", &[("name", &name)]))?.to_string();
                if !self.devices.contains_key(device) && self.devices.len() >= MAX_DEVICES {
                    return Err(tf("At most {count} outputs can have their own preset", &[("count", &MAX_DEVICES)]));
                }
                self.devices.insert(device.to_string(), key);
            }
        }
        Ok(())
    }

    /// Changes the curve in effect on `device` with `edit`: your presets
    /// change in place; a built-in one is copied into Custom first, which
    /// then becomes the choice (for `device` when it has its own preset).
    pub fn edit(&mut self, device: Option<&str>, edit: impl FnOnce(&mut Curve)) {
        let (key, mut curve) = {
            let p = self.preset_for(device);
            (p.key().to_string(), self.curve_of(p))
        };
        edit(&mut curve);
        let curve = curve.sanitized();
        match self.presets.iter_mut().find(|p| p.name == key) {
            Some(user) => (user.gains, user.preamp) = (curve.gains, curve.preamp),
            None => {
                self.custom = curve;
                if key != CUSTOM_ID {
                    let _ = self.select(CUSTOM_ID, device);
                }
            }
        }
    }

    /// Sets band `band` (0-based) to `gain` dB on `device`'s preset.
    pub fn set_band(&mut self, device: Option<&str>, band: usize, gain: f32) -> Result<(), String> {
        if band >= BAND_COUNT {
            return Err(tf("Bands are numbered 1 to {count}", &[("count", &BAND_COUNT)]));
        }
        self.edit(device, |c| c.gains[band] = gain);
        Ok(())
    }

    /// Saves `curve` as a new preset of yours named `name`.
    pub fn save_as(&mut self, name: &str, curve: Curve) -> Result<String, NameError> {
        let name = validate_name(name)?;
        if self.presets.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return Err(NameError::Taken);
        }
        if self.presets.len() >= MAX_PRESETS {
            return Err(NameError::TooMany);
        }
        let curve = curve.sanitized();
        self.presets.push(UserPreset { name: name.clone(), gains: curve.gains, preamp: curve.preamp });
        Ok(name)
    }

    /// Saves the curve `device` plays now (the main preset's when it has
    /// none of its own) as your preset `name`, and chooses it where that
    /// curve was chosen: for `device` when it has its own preset, else as
    /// the main one. `device` is the output being heard.
    pub fn save_heard(&mut self, name: &str, device: Option<&str>) -> Result<String, String> {
        let (curve, _) = self.effective(device);
        let saved = self.save_as(name, curve).map_err(NameError::message)?;
        self.select(&saved, device)
    }

    /// Renames your preset `from` to `to`, everywhere it is chosen.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<String, NameError> {
        let to = validate_name(to)?;
        let Some(index) = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(from.trim())) else { return Err(NameError::Empty) };
        if self.presets.iter().enumerate().any(|(i, p)| i != index && p.name.eq_ignore_ascii_case(&to)) {
            return Err(NameError::Taken);
        }
        let old = std::mem::replace(&mut self.presets[index].name, to.clone());
        for chosen in std::iter::once(&mut self.preset).chain(self.devices.values_mut()) {
            if *chosen == old {
                *chosen = to.clone();
            }
        }
        Ok(to)
    }

    /// Deletes your preset `name`; outputs that used it go back to Flat
    /// (the main preset) or to the main preset (an output's own).
    pub fn delete(&mut self, name: &str) -> bool {
        let Some(index) = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(name.trim())) else { return false };
        let old = self.presets.remove(index).name;
        if self.preset == old {
            self.preset = DEFAULT_PRESET.to_string();
        }
        self.devices.retain(|_, p| *p != old);
        true
    }

    /// Adds the preset in a preset file's `text`; a name you already use
    /// gets a number. Returns the name it was saved under.
    pub fn import(&mut self, text: &str) -> Result<String, String> {
        let preset = file::parse(text).map_err(|e| e.message())?;
        let mut name = preset.name.clone();
        let mut n = 2;
        while self.presets.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            let suffix = format!(" {n}");
            let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
            name = format!("{}{suffix}", preset.name.chars().take(room).collect::<String>().trim_end());
            n += 1;
        }
        self.save_as(&name, preset.curve()).map_err(NameError::message)
    }
}

/// Preset files: a small TOML document, e.g.
///
/// ```toml
/// format = "mandara-equalizer-preset"
/// version = 1
/// name = "Warm speakers"
/// preamp_db = -3.0
/// bands_hz = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
/// gains_db = [3.0, 2.5, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, -2.0, -3.0]
/// ```
///
/// `bands_hz` is optional; when present it must be Mandara's ten bands.
/// Gains are −12 … 12 dB, the preamp −24 … 6 dB. Files over
/// [`file::MAX_BYTES`] are refused.
pub mod file {
    use super::*;

    /// The `format` value.
    pub const FORMAT: &str = "mandara-equalizer-preset";
    /// The only version so far.
    pub const VERSION: u32 = 1;
    /// Largest file read, bytes.
    pub const MAX_BYTES: usize = 16 * 1024;
    /// The extension used for exports.
    pub const EXTENSION: &str = "toml";

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Doc {
        format: String,
        version: u32,
        name: String,
        #[serde(default)]
        preamp_db: f32,
        #[serde(default)]
        bands_hz: Option<Vec<f32>>,
        gains_db: Vec<f32>,
    }

    /// Why a preset file was refused.
    #[derive(Clone, Debug, PartialEq)]
    pub enum FileError {
        TooBig,
        NotToml(String),
        NotAPreset,
        Version(u32),
        Name(NameError),
        BandCount(usize),
        Bands,
        OutOfRange,
    }

    impl FileError {
        pub fn message(&self) -> String {
            match self {
                FileError::TooBig => tf("Preset files are at most {count} KiB", &[("count", &(MAX_BYTES / 1024))]),
                FileError::NotToml(e) => tf("Not a readable preset file: {error}", &[("error", &e)]),
                FileError::NotAPreset => t("Not a Mandara equalizer preset").to_string(),
                FileError::Version(v) => tf("This preset is version {version}; update Mandara to read it", &[("version", &v)]),
                FileError::Name(e) => e.message(),
                FileError::BandCount(n) => tf("The preset has {count} bands; Mandara's equalizer has 10", &[("count", &n)]),
                FileError::Bands => t("The preset's band frequencies aren't Mandara's ten bands").to_string(),
                FileError::OutOfRange => t("A gain or the preamp is out of range (bands −12 … 12 dB, preamp −24 … 6 dB)").to_string(),
            }
        }
    }

    /// Reads a preset file.
    pub fn parse(text: &str) -> Result<UserPreset, FileError> {
        if text.len() > MAX_BYTES {
            return Err(FileError::TooBig);
        }
        let doc: Doc = toml::from_str(text).map_err(|e| FileError::NotToml(e.message().to_string()))?;
        if doc.format != FORMAT {
            return Err(FileError::NotAPreset);
        }
        if doc.version != VERSION {
            return Err(FileError::Version(doc.version));
        }
        let name = match validate_name(&doc.name) {
            Ok(n) => n,
            // A built-in's name in a file: keep it, marked as yours.
            Err(NameError::Reserved) => validate_name(&format!("{} ({})", doc.name.trim(), t("imported"))).map_err(FileError::Name)?,
            Err(e) => return Err(FileError::Name(e)),
        };
        if doc.gains_db.len() != BAND_COUNT {
            return Err(FileError::BandCount(doc.gains_db.len()));
        }
        if let Some(hz) = &doc.bands_hz
            && (hz.len() != BAND_COUNT || hz.iter().zip(BANDS_HZ).any(|(a, b)| (a - b).abs() > 0.5))
        {
            return Err(FileError::Bands);
        }
        let in_range = |v: f32, (lo, hi): (f32, f32)| v.is_finite() && v >= lo && v <= hi;
        if !doc.gains_db.iter().all(|g| in_range(*g, GAIN_RANGE_DB)) || !in_range(doc.preamp_db, PREAMP_RANGE_DB) {
            return Err(FileError::OutOfRange);
        }
        let mut gains = [0.0; BAND_COUNT];
        gains.copy_from_slice(&doc.gains_db);
        let curve = Curve { gains, preamp: doc.preamp_db }.sanitized();
        Ok(UserPreset { name, gains: curve.gains, preamp: curve.preamp })
    }

    /// The file for preset `name` with `curve`.
    pub fn write(name: &str, curve: &Curve) -> String {
        use std::fmt::Write as _;
        let list = |values: &mut dyn Iterator<Item = String>| values.collect::<Vec<_>>().join(", ");
        let mut out = String::with_capacity(320);
        let _ = writeln!(out, "# Mandara equalizer preset (docs/plugins.md#equalizer)");
        let _ = writeln!(out, "format = \"{FORMAT}\"");
        let _ = writeln!(out, "version = {VERSION}");
        let _ = writeln!(out, "name = {}", toml::Value::String(name.to_string()));
        let _ = writeln!(out, "preamp_db = {:.1}", curve.preamp);
        let _ = writeln!(out, "bands_hz = [{}]", list(&mut BANDS_HZ.iter().map(|h| format!("{h:.0}"))));
        let _ = writeln!(out, "gains_db = [{}]", list(&mut curve.gains.iter().map(|g| format!("{g:.1}"))));
        out
    }

    /// A safe file name for an export of preset `name`: lowercase letters,
    /// digits and dashes only (never a path), with the extension.
    pub fn file_name(name: &str) -> String {
        let mut slug = String::with_capacity(name.len());
        for c in name.chars() {
            if c.is_alphanumeric() {
                slug.extend(c.to_lowercase());
            } else if !slug.ends_with('-') && !slug.is_empty() {
                slug.push('-');
            }
        }
        let slug: String = slug.trim_end_matches('-').chars().take(MAX_NAME_CHARS).collect();
        let slug = if slug.is_empty() { "preset".to_string() } else { slug };
        format!("{slug}.equalizer.{EXTENSION}")
    }
}

/// The response of the equalizer, for drawing its curve: biquad
/// coefficients as PipeWire's builtin filters compute them (the RBJ
/// cookbook; the shelves at a slope of one).
pub mod response {
    use super::*;

    /// The sample rate the curve is drawn for.
    pub const RATE_HZ: f32 = 48000.0;
    /// The frequencies the curve spans, Hz.
    pub const LOW_HZ: f32 = 20.0;
    pub const HIGH_HZ: f32 = 20000.0;

    /// Normalized biquad coefficients `[b0, b1, b2, a1, a2]` (`a0 = 1`).
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Biquad([f64; 5]);

    impl Biquad {
        pub fn new(filter: Filter, freq: f32, q: f32, gain_db: f32, rate: f32) -> Self {
            let a = 10f64.powf(f64::from(gain_db) / 40.0);
            let w0 = std::f64::consts::TAU * f64::from(freq) / f64::from(rate);
            let (sin, cos) = w0.sin_cos();
            let alpha = sin / (2.0 * f64::from(q));
            let (b0, b1, b2, a0, a1, a2) = match filter {
                Filter::Peaking => (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a),
                Filter::LowShelf => {
                    let k = 2.0 * a.sqrt() * alpha;
                    (a * ((a + 1.0) - (a - 1.0) * cos + k), 2.0 * a * ((a - 1.0) - (a + 1.0) * cos), a * ((a + 1.0) - (a - 1.0) * cos - k), (a + 1.0) + (a - 1.0) * cos + k, -2.0 * ((a - 1.0) + (a + 1.0) * cos), (a + 1.0) + (a - 1.0) * cos - k)
                }
                Filter::HighShelf => {
                    let k = 2.0 * a.sqrt() * alpha;
                    (a * ((a + 1.0) + (a - 1.0) * cos + k), -2.0 * a * ((a - 1.0) + (a + 1.0) * cos), a * ((a + 1.0) + (a - 1.0) * cos - k), (a + 1.0) - (a - 1.0) * cos + k, 2.0 * ((a - 1.0) - (a + 1.0) * cos), (a + 1.0) - (a - 1.0) * cos - k)
                }
            };
            Self([b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0])
        }

        /// Gain at `freq`, dB.
        pub fn gain_db(&self, freq: f32, rate: f32) -> f32 {
            total_db(std::slice::from_ref(self), freq, rate)
        }

        /// Power gain (not dB) at the angle whose `[cos w, sin w, cos 2w, sin 2w]` is `at`.
        fn power(&self, [c1, s1, c2, s2]: [f64; 4]) -> f64 {
            let [b0, b1, b2, a1, a2] = self.0;
            let num = (b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2);
            let den = (1.0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2);
            num / den.max(f64::MIN_POSITIVE)
        }
    }

    /// The gain of `bands` in a row at `freq`, dB: one sine, cosine and
    /// logarithm for all of them.
    pub fn total_db(bands: &[Biquad], freq: f32, rate: f32) -> f32 {
        let w = std::f64::consts::TAU * f64::from(freq) / f64::from(rate);
        let (s1, c1) = w.sin_cos();
        let at = [c1, s1, c1 * c1 - s1 * s1, 2.0 * s1 * c1];
        let power = bands.iter().map(|b| b.power(at)).product::<f64>();
        (10.0 * power.max(f64::MIN_POSITIVE).log10()) as f32
    }

    /// The ten filters of `gains`.
    pub fn filters(gains: &Gains) -> [Biquad; BAND_COUNT] {
        filters_at(gains, RATE_HZ)
    }

    /// The ten filters of `gains` as a graph running at `rate` builds them.
    pub fn filters_at(gains: &Gains, rate: f32) -> [Biquad; BAND_COUNT] {
        std::array::from_fn(|i| {
            let f = band_filter(i);
            Biquad::new(f, BANDS_HZ[i], f.q(), gains[i], rate)
        })
    }

    /// The `n`-th of `count` frequencies spread evenly on a log scale over
    /// [`LOW_HZ`] … [`HIGH_HZ`].
    pub fn frequency(n: usize, count: usize) -> f32 {
        let x = n as f32 / count.saturating_sub(1).max(1) as f32;
        LOW_HZ * (HIGH_HZ / LOW_HZ).powf(x)
    }

    /// Where `hz` sits on that scale, `0..=1`.
    pub fn position(hz: f32) -> f32 {
        ((hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()).clamp(0.0, 1.0)
    }

    /// Fills `out` with the total gain, dB, at [`frequency`]`(n, out.len())`
    /// (no allocation).
    pub fn fill(gains: &Gains, preamp: f32, out: &mut [f32]) {
        let bands = filters(gains);
        let count = out.len();
        for (n, slot) in out.iter_mut().enumerate() {
            let hz = frequency(n, count);
            *slot = preamp + total_db(&bands, hz, RATE_HZ);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_what_you_hear_keeps_an_outputs_own_curve_and_the_main_preset() {
        let mut s = EqualizerSettings::default();
        s.set_device("headphones", Some("night")).unwrap();
        let main = s.preset.clone();
        let night = s.effective(Some("headphones")).0;
        let saved = s.save_heard("Late", Some("headphones")).unwrap();
        assert_eq!(s.devices.get("headphones"), Some(&saved), "the output that was heard now plays it");
        assert_eq!(s.preset, main, "the main preset stays");
        assert_eq!(s.effective(Some("headphones")).0.gains, night.gains, "the curve that was heard");
        // An output without its own preset saves and chooses the main one.
        let saved = s.save_heard("Desk", Some("speakers")).unwrap();
        assert_eq!((s.preset.as_str(), s.devices.contains_key("speakers")), (saved.as_str(), false));
        assert!(s.save_heard("Desk", None).is_err(), "names stay unique");
    }

    #[test]
    fn auto_preamp_is_minus_the_highest_point_of_the_curve() {
        assert_eq!(auto_preamp(&[0.0; BAND_COUNT]), 0.0);
        assert_eq!(auto_preamp(&[-3.0, -6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0]), 0.0, "cuts never raise the preamp");
        assert_eq!(auto_preamp(&[0.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0]), -6.0, "one band: its gain");
        assert_eq!(auto_preamp(&[6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), -6.0, "a shelf: its gain, below 20 Hz");
        assert!((auto_preamp(&[6.0; BAND_COUNT]) + 8.9).abs() < 0.01, "neighbours add up");
        let close = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 11.4, 11.5, 0.0];
        let mut dense = [0.0; 20_000];
        response::fill(&close, auto_preamp(&close), &mut dense);
        assert!(dense.iter().all(|&db| db <= 0.0), "a peak between two samples is covered too");
        for rate in PEAK_RATES_HZ {
            let preamp = auto_preamp(&close);
            let bands: [response::Biquad; BAND_COUNT] = std::array::from_fn(|i| response::Biquad::new(band_filter(i), BANDS_HZ[i], band_filter(i).q(), close[i], rate));
            let worst = (0..dense.len()).map(|n| response::frequency(n, dense.len())).map(|hz| preamp + bands.iter().map(|b| b.gain_db(hz, rate)).sum::<f32>()).fold(f32::MIN, f32::max);
            assert!(worst <= 0.0, "at {rate} Hz too: {worst}");
        }
        let junk = [f32::NAN, 0.0, 0.0, 0.0, 2.5, 0.0, 0.0, 0.0, 0.0, f32::INFINITY];
        assert_eq!(auto_preamp(&junk), -2.5, "non-numbers are ignored");
        let curve = Curve { gains: [0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0], preamp: -9.0 };
        assert_eq!(preamp_for(&curve, true), -3.0);
        assert_eq!(preamp_for(&curve, false), -9.0, "off: the preset's own");
        assert_eq!(preamp_for(&Curve { preamp: -99.0, ..curve }, false), PREAMP_RANGE_DB.0, "clamped");
    }

    #[test]
    fn a_preset_of_yours_named_like_a_new_built_in_is_kept_under_a_free_name() {
        let gains = [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mine = |name: &str| UserPreset { name: name.to_string(), gains, preamp: -4.0 };
        let mut s = EqualizerSettings { preset: "rock".to_string(), presets: vec![mine("Rock"), mine("rock 2")], ..Default::default() };
        s.devices.insert("headphones".to_string(), "ROCK".to_string());
        let s = s.sanitized();
        let names: Vec<&str> = s.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Rock 3", "rock 2"], "first free name; nothing dropped");
        assert_eq!((s.preset.as_str(), s.devices["headphones"].as_str()), ("Rock 3", "Rock 3"));
        assert_eq!(s.effective(None).0, Curve { gains, preamp: -4.0 }, "its own curve, not the built-in's");
        assert_eq!(s.clone().sanitized().presets, s.presets, "stable once renamed");
    }

    #[test]
    fn the_preamp_keeps_the_whole_curve_at_or_under_unity() {
        let full = [
            [GAIN_RANGE_DB.1; BAND_COUNT],
            [6.0; BAND_COUNT],
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 11.4, 11.5, 0.0],
            // A peak a hair above a whole step (+2.909 dB at 192 kHz).
            [2.0; BAND_COUNT],
            // Above 0 dB at 32 kHz only, near 3.9 kHz.
            [6.0, -6.0, -11.8, -11.1, 11.5, -0.9, 8.8, 11.5, -6.0, -6.0],
            // Two close peaks: the highest sample sits near 242 Hz, the true peak near 128 Hz.
            [0.0, 0.0, 12.0, 12.0, 0.0, 0.0, 0.0, 0.0, -12.0, 0.0],
        ];
        // The rates in between are covered too.
        for rate in PEAK_RATES_HZ.into_iter().chain([176_400.0]) {
            for gains in BUILTINS.iter().map(|b| b.gains).chain(full) {
                let preamp = auto_preamp(&gains);
                let bands = response::filters_at(&gains, rate);
                let peak = (0..20_000).map(|n| preamp + response::total_db(&bands, response::frequency(n, 20_000), rate)).fold(f32::MIN, f32::max);
                assert!(peak <= PEAK_EPSILON_DB, "{gains:?} at {rate} Hz: {peak}");
            }
        }
    }

    #[test]
    fn the_curve_rises_far_less_between_two_samples_than_the_refine_window() {
        let hz: [f32; PEAK_POINTS] = std::array::from_fn(|n| response::frequency(n, PEAK_POINTS));
        let extremes = [[GAIN_RANGE_DB.1; BAND_COUNT], [GAIN_RANGE_DB.0; BAND_COUNT], std::array::from_fn(|b| if b % 2 == 0 { GAIN_RANGE_DB.1 } else { GAIN_RANGE_DB.0 })];
        let mut worst = 0.0_f32;
        for rate in PEAK_RATES_HZ {
            for gains in BUILTINS.iter().map(|b| b.gains).chain(extremes) {
                let bands = response::filters_at(&gains, rate);
                for pair in hz.windows(2) {
                    let ends = response::total_db(&bands, pair[0], rate).max(response::total_db(&bands, pair[1], rate));
                    let step = (pair[1] / pair[0]).powf(1.0 / PEAK_REFINE_POINTS as f32);
                    let inside = std::iter::successors(Some(pair[0]), |f| Some(f * step)).take(PEAK_REFINE_POINTS).map(|f| response::total_db(&bands, f, rate)).fold(f32::MIN, f32::max);
                    worst = worst.max(inside - ends);
                }
            }
        }
        assert!(worst * 4.0 < PEAK_REFINE_WINDOW_DB, "the curve rose {worst} dB between two samples");
    }

    #[test]
    fn the_automatic_preamp_is_remembered_per_curve() {
        let (a, b) = ([0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0]);
        assert_eq!((auto_preamp(&a), auto_preamp(&a), auto_preamp(&b), auto_preamp(&a)), (-4.0, -4.0, -5.0, -4.0), "a new curve is never answered with the last one's preamp");
    }

    #[test]
    fn the_total_of_the_bands_is_the_sum_of_each_band() {
        let gains = [5.0, -4.0, 3.0, 1.0, -1.0, 6.0, 1.0, -3.0, 4.0, 12.0];
        let bands = response::filters(&gains);
        for n in 0..200 {
            let hz = response::frequency(n, 200);
            let each: f32 = bands.iter().map(|b| b.gain_db(hz, response::RATE_HZ)).sum();
            assert!((response::total_db(&bands, hz, response::RATE_HZ) - each).abs() < 1e-3, "{hz} Hz");
        }
    }

    #[test]
    fn builtins_are_valid_and_distinct() {
        for (i, b) in BUILTINS.iter().enumerate() {
            assert!(b.gains.iter().all(|g| (GAIN_RANGE_DB.0..=GAIN_RANGE_DB.1).contains(g)), "{}", b.id);
            assert!(BUILTINS[..i].iter().all(|o| o.id != b.id && o.gains != b.gains));
            assert!(validate_name(b.label).is_err() && validate_name(b.id).is_err(), "built-in names are reserved");
        }
        assert_eq!(BUILTINS[0].id, DEFAULT_PRESET);
        assert_eq!((band_filter(0), band_filter(5), band_filter(9)), (Filter::LowShelf, Filter::Peaking, Filter::HighShelf));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(validate_name("  Warm  "), Ok("Warm".into()));
        assert_eq!(validate_name(""), Err(NameError::Empty));
        assert_eq!(validate_name("../etc/passwd"), Err(NameError::BadCharacters));
        assert_eq!(validate_name("a/b"), Err(NameError::BadCharacters));
        assert_eq!(validate_name("a\\b"), Err(NameError::BadCharacters));
        assert_eq!(validate_name(".hidden"), Err(NameError::BadCharacters));
        assert_eq!(validate_name("a\nb"), Err(NameError::BadCharacters));
        assert_eq!(validate_name(&"x".repeat(MAX_NAME_CHARS + 1)), Err(NameError::TooLong));
        assert_eq!(validate_name("custom"), Err(NameError::Reserved));
        assert_eq!(validate_name("BASS BOOST"), Err(NameError::Reserved));
    }

    #[test]
    fn preset_files_round_trip() {
        let curve = Curve { gains: [3.0, 2.5, 1.0, 0.0, -0.3, 0.0, 0.0, -1.0, -2.0, -3.0], preamp: -3.5 };
        let text = file::write("Warm \"speakers\"", &curve);
        let back = file::parse(&text).unwrap();
        assert_eq!(back.name, "Warm \"speakers\"");
        assert_eq!(back.curve(), curve);
        // Without the optional band list, and a built-in's name.
        let text = "format = \"mandara-equalizer-preset\"\nversion = 1\nname = \"Flat\"\ngains_db = [0,0,0,0,0,0,0,0,0,1]\n";
        let p = file::parse(text).unwrap();
        assert!(p.name.starts_with("Flat (") && validate_name(&p.name).is_ok(), "{}", p.name);
        assert_eq!(p.gains[9], 1.0);
    }

    #[test]
    fn bad_preset_files_are_refused() {
        let good = file::write("Ok", &Curve::default());
        let with = |from: &str, to: &str| good.replace(from, to);
        assert_eq!(file::parse(&format!("{good}# {}", "x".repeat(file::MAX_BYTES))), Err(file::FileError::TooBig));
        assert!(matches!(file::parse("not = [toml"), Err(file::FileError::NotToml(_))));
        assert_eq!(file::parse(&with("mandara-equalizer-preset", "other")), Err(file::FileError::NotAPreset));
        assert_eq!(file::parse(&with("version = 1", "version = 2")), Err(file::FileError::Version(2)));
        assert_eq!(file::parse(&with("name = \"Ok\"", "name = \"../../.ssh/key\"")), Err(file::FileError::Name(NameError::BadCharacters)));
        assert_eq!(file::parse(&with("name = \"Ok\"", "name = \"\"")), Err(file::FileError::Name(NameError::Empty)));
        assert_eq!(file::parse(&with("gains_db = [0.0, ", "gains_db = [")), Err(file::FileError::BandCount(9)));
        assert_eq!(file::parse(&with("bands_hz = [31, ", "bands_hz = [30, 40, ")), Err(file::FileError::Bands));
        assert_eq!(file::parse(&with("gains_db = [0.0, ", "gains_db = [12.5, ")), Err(file::FileError::OutOfRange));
        assert_eq!(file::parse(&with("preamp_db = 0.0", "preamp_db = 7.0")), Err(file::FileError::OutOfRange));
        assert!(matches!(file::parse(&format!("{good}extra = 1\n")), Err(file::FileError::NotToml(_))), "unknown keys are refused");
        assert!(matches!(file::parse(&with("gains_db = [0.0, ", "gains_db = [nan, ")), Err(file::FileError::OutOfRange)));
    }

    #[test]
    fn export_names_are_never_paths() {
        assert_eq!(file::file_name("Warm speakers"), "warm-speakers.equalizer.toml");
        assert_eq!(file::file_name("../../etc/passwd"), "etc-passwd.equalizer.toml");
        assert_eq!(file::file_name("///"), "preset.equalizer.toml");
        assert_eq!(file::file_name("سماعات"), "سماعات.equalizer.toml");
        assert!(!file::file_name("a/../b").contains('/'));
    }

    #[test]
    fn per_device_presets_win_over_the_main_one() {
        let mut s = EqualizerSettings::default();
        s.save_as("Headphones", Curve::new([1.0; BAND_COUNT])).unwrap();
        s.select("vocal", None).unwrap();
        s.set_device("bluez_output.AA_BB", Some("headphones")).unwrap();
        assert_eq!(s.preset_for(Some("bluez_output.AA_BB")).key(), "Headphones");
        assert_eq!(s.preset_for(Some("alsa_output.speakers")).key(), "vocal", "others use the main preset");
        assert_eq!(s.preset_for(None).key(), "vocal");
        assert_eq!(s.effective(Some("bluez_output.AA_BB")).1, -1.5);
        // Choosing a preset while on that device changes its own choice.
        s.select("night", Some("bluez_output.AA_BB")).unwrap();
        assert_eq!((s.devices["bluez_output.AA_BB"].as_str(), s.preset.as_str()), ("night", "vocal"));
        s.select("flat", Some("alsa_output.speakers")).unwrap();
        assert_eq!(s.preset, "flat", "a device without its own changes the main one");
        s.set_device("bluez_output.AA_BB", None).unwrap();
        assert_eq!(s.preset_for(Some("bluez_output.AA_BB")).key(), "flat");
        assert!(s.select("nope", None).is_err());
        assert!(s.set_device("x", Some("nope")).is_err());
        // An unknown choice falls back to Flat.
        s.preset = "gone".into();
        assert_eq!(s.preset_for(None).key(), "flat");
    }

    #[test]
    fn moving_a_band_of_a_builtin_lands_in_custom() {
        let mut s = EqualizerSettings::default();
        s.select("bass-boost", None).unwrap();
        s.set_band(None, 9, 4.04).unwrap();
        assert_eq!(s.preset, CUSTOM_ID);
        assert_eq!(s.custom.gains[0], 6.0, "copied from Bass boost");
        assert_eq!(s.custom.gains[9], 4.0, "snapped to a tenth");
        assert!(s.set_band(None, BAND_COUNT, 1.0).is_err());
        s.save_as("Mine", s.custom).unwrap();
        s.select("mine", None).unwrap();
        s.set_band(None, 0, 99.0).unwrap();
        assert_eq!((s.preset.as_str(), s.presets[0].gains[0]), ("Mine", GAIN_RANGE_DB.1), "your preset changes in place, clamped");
    }

    #[test]
    fn rename_delete_and_import() {
        let mut s = EqualizerSettings::default();
        s.save_as("Desk", Curve::default()).unwrap();
        assert_eq!(s.save_as("desk", Curve::default()), Err(NameError::Taken));
        s.select("Desk", None).unwrap();
        s.set_device("hdmi", Some("Desk")).unwrap();
        assert_eq!(s.rename("desk", "Studio monitors"), Ok("Studio monitors".into()));
        assert_eq!((s.preset.as_str(), s.devices["hdmi"].as_str()), ("Studio monitors", "Studio monitors"));
        assert_eq!(s.rename("nope", "x"), Err(NameError::Empty));
        let text = file::write("Studio monitors", &Curve::new([2.0; BAND_COUNT]));
        assert_eq!(s.import(&text), Ok("Studio monitors 2".into()), "a name in use gets a number");
        assert!(s.import("garbage").is_err());
        assert!(s.delete("studio monitors"));
        assert_eq!(s.preset, DEFAULT_PRESET);
        assert!(!s.devices.contains_key("hdmi"));
        assert!(!s.delete("studio monitors"));
    }

    #[test]
    fn settings_round_trip_and_sanitize() {
        let mut s = EqualizerSettings { on: true, auto_preamp: false, ..Default::default() };
        s.save_as("Mine", Curve { gains: [1.5; BAND_COUNT], preamp: -2.0 }).unwrap();
        s.set_device("alsa_output.usb", Some("Mine")).unwrap();
        s.select("night", None).unwrap();
        let mut plugins = crate::PluginsConfig::default();
        s.store(&mut plugins);
        let text = toml::to_string(&plugins.settings[EQUALIZER_ID]).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(EqualizerSettings::from_table(&table), s);
        EqualizerSettings::default().store(&mut plugins);
        assert!(!plugins.settings.contains_key(EQUALIZER_ID), "defaults store nothing");
        // Bad values fall back one by one.
        let table: toml::Table = toml::from_str("on = true\nauto_preamp = \"yes\"\npreset = \"gone\"\npresets = [{ name = \"../x\", gains = [0,0,0,0,0,0,0,0,0,0] }, { name = \"Ok\", gains = [40,0,0,0,0,0,0,0,0,0] }]\n[devices]\nhdmi = \"nope\"\nusb = \"ok\"\n").unwrap();
        let s = EqualizerSettings::from_table(&table);
        assert!(s.on && s.auto_preamp, "the bad switch keeps its default, the good one stays");
        assert_eq!(s.preset, DEFAULT_PRESET);
        assert_eq!(s.presets.len(), 1);
        assert_eq!(s.presets[0].gains[0], GAIN_RANGE_DB.1);
        assert_eq!(s.devices.len(), 1);
        assert_eq!(s.devices["usb"], "Ok");
    }

    #[test]
    fn the_response_matches_the_gains_at_band_centres() {
        let gains = [0.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0];
        let f = response::filters(&gains);
        assert!((f[5].gain_db(1000.0, response::RATE_HZ) - 6.0).abs() < 0.01);
        assert!(f[5].gain_db(100.0, response::RATE_HZ).abs() < 0.5, "an octave-wide peak leaves the bass alone");
        let shelf = response::Biquad::new(Filter::LowShelf, 31.0, SHELF_Q, -6.0, response::RATE_HZ);
        assert!((shelf.gain_db(20.0, response::RATE_HZ) + 5.0).abs() < 1.5);
        assert!(shelf.gain_db(1000.0, response::RATE_HZ).abs() < 0.1);
        let mut out = [0.0; 32];
        response::fill(&[0.0; BAND_COUNT], -3.0, &mut out);
        assert!(out.iter().all(|v| (v + 3.0).abs() < 1e-4), "flat plus the preamp");
        assert!((response::frequency(0, 32) - 20.0).abs() < 1e-3 && (response::frequency(31, 32) - 20000.0).abs() < 1.0);
        assert!((response::position(response::frequency(10, 32)) - 10.0 / 31.0).abs() < 1e-4);
    }
}
