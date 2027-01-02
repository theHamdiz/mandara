//! What the launcher can answer on its own: arithmetic, numbers in other
//! bases, units, colors, dates, the time elsewhere and money. Each is read from the whole query, so a search
//! for an app is never taken for a question.

mod money;
mod when;

use mandara_i18n::tk;
use mandara_theme::Color;

use crate::apps::calculate;

pub use money::{BASE as RATES_BASE, wants_rates};

/// What kind of question an [`Answer`] replies to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Math,
    Number,
    Units,
    Color,
    Time,
    Date,
    Currency,
}

impl Kind {
    /// Its heading (`tk` text).
    pub fn label(self) -> &'static str {
        match self {
            Kind::Math | Kind::Number => tk("Calculator"),
            Kind::Units | Kind::Currency => tk("Conversion"),
            Kind::Color => tk("Color"),
            Kind::Time => tk("Time"),
            Kind::Date => tk("Date"),
        }
    }

    /// Its name in `launcher search`.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Math => "calc",
            Kind::Number => "number",
            Kind::Units => "conversion",
            Kind::Color => "color",
            Kind::Time => "time",
            Kind::Date => "date",
            Kind::Currency => "currency",
        }
    }
}

/// A direct answer to a query.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub kind: Kind,
    /// The question as it was understood (`10 km`).
    pub asked: String,
    /// What Enter copies.
    pub value: String,
    /// The answer written other ways, each copied by a click.
    pub also: Vec<String>,
    pub swatch: Option<Color>,
    /// A word about the answer, beside the question.
    pub note: Option<String>,
    /// Whether `value` is the answer, and not word that there is none yet.
    pub ready: bool,
}

/// What some answers depend on besides the question.
#[derive(Clone, Debug, Default)]
pub struct World {
    pub h24: bool,
    /// The day's rates against [`RATES_BASE`], once asked for.
    pub rates: Option<Result<mandara_services::desktop_feeds::Rates, String>>,
}

impl Answer {
    fn new(kind: Kind, asked: impl Into<String>, value: impl Into<String>) -> Self {
        Self { kind, asked: asked.into(), value: value.into(), also: Vec::new(), swatch: None, note: None, ready: true }
    }
}

/// The answer to `query`. `asked`: the query was put as a sum (`=`), where a
/// lone number counts too.
pub fn answer(query: &str, asked: bool) -> Option<Answer> {
    let q = plain(query);
    let q = q.trim();
    if q.is_empty() || q.len() > MAX_QUERY {
        return None;
    }
    color(q).or_else(|| bases(q)).or_else(|| units(q)).or_else(|| math(q, asked))
}

/// [`answer`], and what depends on the clock and on the day's rates.
pub fn answer_now(query: &str, asked: bool, world: &World) -> Option<Answer> {
    let q = plain(query);
    let q = q.trim();
    if q.is_empty() || q.len() > MAX_QUERY {
        return None;
    }
    when::answer(q, chrono::Local::now(), world.h24).or_else(|| money::answer(q, world.rates.as_ref())).or_else(|| answer(q, asked))
}

/// The longest query read as a question.
const MAX_QUERY: usize = 160;
/// Other ways to write an answer that are offered at once.
const ALSO_MAX: usize = 3;

/// `text` with Arabic and Persian digits as the ones sums are written in.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٫' => '.',
            '٬' => ',',
            c => c,
        })
        .collect()
}

// ── Arithmetic ──────────────────────────────────────────────────────────

fn math(q: &str, asked: bool) -> Option<Answer> {
    let sum = q.chars().any(|c| "+-*/^%(×÷!".contains(c));
    let named = q.bytes().any(|b| b.is_ascii_digit()) && q.bytes().any(|b| b.is_ascii_alphabetic());
    if !(asked || sum || named) {
        return None;
    }
    let value = calculate(&without_grouping(q)).filter(|v| v.is_finite())?;
    Some(Answer::new(Kind::Math, q, number(value)))
}

/// `1,234,567` as `1234567`; any other comma stays.
fn without_grouping(q: &str) -> String {
    let b = q.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut out = String::with_capacity(q.len());
    for (i, c) in q.char_indices() {
        let groups = c == ',' && i > 0 && b[i - 1].is_ascii_digit() && digits(i + 1) == GROUP;
        if !groups {
            out.push(c);
        }
    }
    out
}

/// Digits between two separators.
const GROUP: usize = 3;
/// From this many digits on, a whole part is read in groups.
const GROUP_FROM: usize = 5;
/// Significant digits of a converted value.
const SIGNIFICANT: i32 = 6;

/// A number as sums show and copy it.
pub fn number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    if v.abs() >= 1e15 || v.abs() < 1e-6 {
        return format!("{v:.5e}");
    }
    trimmed(format!("{v:.6}"))
}

fn trimmed(text: String) -> String {
    if !text.contains('.') {
        return text;
    }
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `v` to a handful of significant digits.
fn measured(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let digits = v.abs().log10().floor() as i32;
    if !(-6..15).contains(&digits) {
        return format!("{v:.4e}");
    }
    trimmed(format!("{v:.*}", (SIGNIFICANT - 1 - digits).max(0) as usize))
}

/// `value` as it is shown: a long whole part in groups of three, a narrow
/// space between them.
pub fn grouped(value: &str) -> String {
    let start = usize::from(value.starts_with('-'));
    let whole = value[start..].bytes().take_while(u8::is_ascii_digit).count();
    let next = value[start + whole..].chars().next();
    if whole < GROUP_FROM || next.is_some_and(|c| c.is_alphanumeric()) {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + whole);
    for (i, c) in value.chars().enumerate() {
        let at = i.wrapping_sub(start);
        if i > start && at < whole && (whole - at).is_multiple_of(GROUP) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

// ── Number bases ────────────────────────────────────────────────────────

/// `0xff`, `0b1010`, `0o17`, and `255 in hex`.
fn bases(q: &str) -> Option<Answer> {
    let low = q.to_ascii_lowercase();
    let (number, to) = match split(&low).find_map(|(from, to)| Some((integer(from)?, base(to)?))) {
        Some((number, to)) => (number, to),
        None if low.starts_with("0x") || low.starts_with("0b") || low.starts_with("0o") => (integer(&low)?, 10),
        None => return None,
    };
    let mut out = Answer::new(Kind::Number, q, in_base(number, to));
    out.also = [10, 16, 2, 8].into_iter().filter(|b| *b != to).map(|b| in_base(number, b)).collect();
    Some(out)
}

fn integer(text: &str) -> Option<u64> {
    for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).ok();
        }
    }
    text.parse().ok()
}

fn base(name: &str) -> Option<u32> {
    Some(match name {
        "hex" | "hexadecimal" => 16,
        "bin" | "binary" => 2,
        "oct" | "octal" => 8,
        "dec" | "decimal" => 10,
        _ => return None,
    })
}

fn in_base(n: u64, base: u32) -> String {
    match base {
        16 => format!("0x{n:X}"),
        2 => format!("0b{n:b}"),
        8 => format!("0o{n:o}"),
        _ => n.to_string(),
    }
}

// ── Colors ──────────────────────────────────────────────────────────────

fn color(q: &str) -> Option<Answer> {
    let parsed = mandara_services::clipboard::color::parse(q)?;
    let [r, g, b, a] = parsed.rgba;
    let color = Color::from_rgba8(r, g, b, a);
    let hex = if a == u8::MAX { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") };
    let (h, s, l) = hsl(r, g, b);
    let mut out = Answer::new(Kind::Color, q, hex);
    let alpha = if a == u8::MAX { String::new() } else { format!(" / {}", trimmed(format!("{:.3}", f32::from(a) / 255.0))) };
    out.also = vec![
        format!("rgb({r} {g} {b}{alpha})"),
        format!("hsl({h:.0} {s:.0}% {l:.0}%{alpha})"),
        format!("oklch({:.3} {:.3} {:.1}{alpha})", color.lightness(), color.chroma(), if color.is_achromatic() { 0.0 } else { color.hue() }),
    ];
    // Asked in hex, the answer is the next best known way to write it.
    if matches!(parsed.notation, "hex" | "hyprland") {
        let hex = std::mem::replace(&mut out.value, out.also.remove(0));
        out.also.insert(0, hex);
    }
    out.swatch = Some(color);
    Some(out)
}

/// Hue in degrees, saturation and lightness in percent.
fn hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d == 0.0 {
        return (0.0, 0.0, l * 100.0);
    }
    let h = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    (h * 60.0, d / (1.0 - (2.0 * l - 1.0).abs()) * 100.0, l * 100.0)
}

// ── Units ───────────────────────────────────────────────────────────────

/// A unit: how many of its kind's base units it is (temperatures also start
/// elsewhere), its symbol, the names it goes by, and the unit a value given
/// without one is turned into.
struct Unit {
    of: Of,
    factor: f64,
    offset: f64,
    symbol: &'static str,
    names: &'static [&'static str],
    pair: &'static str,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Of {
    Length,
    Mass,
    Temperature,
    Volume,
    Speed,
    Area,
    Data,
    Time,
    Energy,
    Power,
    Pressure,
    Angle,
}

const fn unit(of: Of, factor: f64, symbol: &'static str, names: &'static [&'static str], pair: &'static str) -> Unit {
    Unit { of, factor, offset: 0.0, symbol, names, pair }
}

const KIB: f64 = 1024.0;

static UNITS: &[Unit] = &[
    unit(Of::Length, 1e-9, "nm", &["nanometer", "nanometre", "nanometers", "nanometres"], ""),
    unit(Of::Length, 1e-6, "µm", &["um", "micron", "microns", "micrometer", "micrometre", "micrometers", "micrometres"], ""),
    unit(Of::Length, 0.001, "mm", &["millimeter", "millimetre", "millimeters", "millimetres", "ملم", "مم"], "in"),
    unit(Of::Length, 0.01, "cm", &["centimeter", "centimetre", "centimeters", "centimetres", "سم", "سنتيمتر"], "in"),
    unit(Of::Length, 1.0, "m", &["meter", "metre", "meters", "metres", "متر", "م"], "ft"),
    unit(Of::Length, 1000.0, "km", &["kilometer", "kilometre", "kilometers", "kilometres", "kms", "كم", "كيلومتر"], "mi"),
    unit(Of::Length, 0.0254, "in", &["inch", "inches", "\"", "″", "بوصة"], "cm"),
    unit(Of::Length, 0.3048, "ft", &["foot", "feet", "'", "′", "قدم"], "m"),
    unit(Of::Length, 0.9144, "yd", &["yard", "yards", "ياردة"], "m"),
    unit(Of::Length, 1609.344, "mi", &["mile", "miles", "ميل"], "km"),
    unit(Of::Length, 1852.0, "nmi", &["nautical mile", "nautical miles"], "km"),
    unit(Of::Length, 9.4607304725808e15, "ly", &["light year", "light years", "lightyear", "lightyears"], "km"),
    unit(Of::Mass, 1e-6, "mg", &["milligram", "milligrams", "مجم"], ""),
    unit(Of::Mass, 0.001, "g", &["gram", "grams", "gramme", "grammes", "جرام", "غرام"], "oz"),
    unit(Of::Mass, 1.0, "kg", &["kilo", "kilos", "kilogram", "kilograms", "كجم", "كغ", "كيلو", "كيلوجرام"], "lb"),
    unit(Of::Mass, 1000.0, "t", &["tonne", "tonnes", "ton", "tons", "طن"], "lb"),
    unit(Of::Mass, 0.028349523125, "oz", &["ounce", "ounces", "أونصة"], "g"),
    unit(Of::Mass, 0.45359237, "lb", &["lbs", "pound", "pounds", "رطل"], "kg"),
    unit(Of::Mass, 6.35029318, "st", &["stone", "stones"], "kg"),
    Unit { of: Of::Temperature, factor: 1.0, offset: 273.15, symbol: "°C", names: &["c", "celsius", "degc", "مئوية"], pair: "°F" },
    Unit { of: Of::Temperature, factor: 5.0 / 9.0, offset: 459.67 * 5.0 / 9.0, symbol: "°F", names: &["f", "fahrenheit", "degf", "فهرنهايت"], pair: "°C" },
    Unit { of: Of::Temperature, factor: 1.0, offset: 0.0, symbol: "K", names: &["kelvin"], pair: "°C" },
    unit(Of::Volume, 0.001, "ml", &["milliliter", "millilitre", "milliliters", "millilitres", "مل"], "fl oz"),
    unit(Of::Volume, 0.01, "cl", &["centiliter", "centilitre", "centiliters", "centilitres"], ""),
    unit(Of::Volume, 1.0, "l", &["liter", "litre", "liters", "litres", "لتر"], "gal"),
    unit(Of::Volume, 1000.0, "m³", &["m3", "cubic meter", "cubic metre", "cubic meters", "cubic metres"], ""),
    unit(Of::Volume, 0.00492892159375, "tsp", &["teaspoon", "teaspoons"], "ml"),
    unit(Of::Volume, 0.01478676478125, "tbsp", &["tablespoon", "tablespoons"], "ml"),
    unit(Of::Volume, 0.0295735295625, "fl oz", &["floz", "fluid ounce", "fluid ounces"], "ml"),
    unit(Of::Volume, 0.2365882365, "cup", &["cups"], "ml"),
    unit(Of::Volume, 0.473176473, "pt", &["pint", "pints"], "l"),
    unit(Of::Volume, 3.785411784, "gal", &["gallon", "gallons", "جالون"], "l"),
    unit(Of::Speed, 1.0, "m/s", &["mps", "meters per second", "metres per second"], "km/h"),
    unit(Of::Speed, 1.0 / 3.6, "km/h", &["kmh", "kph", "kmph", "kilometers per hour", "kilometres per hour", "كم/س"], "mph"),
    unit(Of::Speed, 0.44704, "mph", &["mi/h", "miles per hour"], "km/h"),
    unit(Of::Speed, 1852.0 / 3600.0, "kn", &["knot", "knots"], "km/h"),
    unit(Of::Area, 0.0001, "cm²", &["cm2", "square centimeters", "square centimetres"], ""),
    unit(Of::Area, 1.0, "m²", &["m2", "sqm", "square meter", "square metre", "square meters", "square metres", "متر مربع"], "ft²"),
    unit(Of::Area, 1e6, "km²", &["km2", "square kilometer", "square kilometre", "square kilometers", "square kilometres"], "mi²"),
    unit(Of::Area, 10_000.0, "ha", &["hectare", "hectares", "هكتار"], "ac"),
    unit(Of::Area, 0.09290304, "ft²", &["ft2", "sqft", "sq ft", "square foot", "square feet"], "m²"),
    unit(Of::Area, 4046.8564224, "ac", &["acre", "acres", "فدان"], "ha"),
    unit(Of::Area, 2_589_988.110336, "mi²", &["mi2", "square mile", "square miles"], "km²"),
    unit(Of::Data, 0.125, "bit", &["bits"], ""),
    unit(Of::Data, 1.0, "B", &["byte", "bytes"], ""),
    unit(Of::Data, 1e3, "KB", &["kilobyte", "kilobytes"], "KiB"),
    unit(Of::Data, 1e6, "MB", &["megabyte", "megabytes"], "MiB"),
    unit(Of::Data, 1e9, "GB", &["gigabyte", "gigabytes"], "GiB"),
    unit(Of::Data, 1e12, "TB", &["terabyte", "terabytes"], "TiB"),
    unit(Of::Data, 125.0, "Kbit", &["kilobit", "kilobits"], "KB"),
    unit(Of::Data, 125_000.0, "Mbit", &["megabit", "megabits"], "MB"),
    unit(Of::Data, 125_000_000.0, "Gbit", &["gigabit", "gigabits"], "GB"),
    unit(Of::Data, KIB, "KiB", &["kibibyte", "kibibytes"], "KB"),
    unit(Of::Data, KIB * KIB, "MiB", &["mebibyte", "mebibytes"], "MB"),
    unit(Of::Data, KIB * KIB * KIB, "GiB", &["gibibyte", "gibibytes"], "GB"),
    unit(Of::Data, KIB * KIB * KIB * KIB, "TiB", &["tebibyte", "tebibytes"], "TB"),
    unit(Of::Time, 0.001, "ms", &["millisecond", "milliseconds"], ""),
    unit(Of::Time, 1.0, "s", &["sec", "secs", "second", "seconds", "ثانية"], ""),
    unit(Of::Time, 60.0, "min", &["mins", "minute", "minutes", "دقيقة"], ""),
    unit(Of::Time, 3600.0, "h", &["hr", "hrs", "hour", "hours", "ساعة"], ""),
    unit(Of::Time, 86_400.0, "d", &["day", "days", "يوم"], ""),
    unit(Of::Time, 604_800.0, "wk", &["week", "weeks", "أسبوع"], ""),
    unit(Of::Time, 31_556_952.0, "yr", &["year", "years", "سنة"], ""),
    unit(Of::Energy, 1.0, "J", &["joule", "joules"], ""),
    unit(Of::Energy, 1000.0, "kJ", &["kilojoule", "kilojoules"], "kcal"),
    unit(Of::Energy, 4.184, "cal", &["calorie", "calories"], "J"),
    unit(Of::Energy, 4184.0, "kcal", &["kilocalorie", "kilocalories"], "kJ"),
    unit(Of::Energy, 3600.0, "Wh", &["watt hour", "watt hours"], ""),
    unit(Of::Energy, 3_600_000.0, "kWh", &["kilowatt hour", "kilowatt hours"], "kJ"),
    unit(Of::Power, 1.0, "W", &["watt", "watts"], ""),
    unit(Of::Power, 1000.0, "kW", &["kilowatt", "kilowatts"], "hp"),
    unit(Of::Power, 745.699_871_582_270_2, "hp", &["horsepower"], "kW"),
    unit(Of::Pressure, 100.0, "hPa", &["mbar", "millibar", "hectopascal"], ""),
    unit(Of::Pressure, 1000.0, "kPa", &["kilopascal", "kilopascals"], "psi"),
    unit(Of::Pressure, 100_000.0, "bar", &["bars"], "psi"),
    unit(Of::Pressure, 101_325.0, "atm", &["atmosphere", "atmospheres"], "bar"),
    unit(Of::Pressure, 6_894.757_293_168, "psi", &[], "bar"),
    unit(Of::Angle, 1.0, "°", &["deg", "degree", "degrees", "درجة"], "rad"),
    unit(Of::Angle, 180.0 / std::f64::consts::PI, "rad", &["radian", "radians"], "°"),
];

/// What stands between a value and the unit it is wanted in, in the
/// languages of the shell.
const TO: [&str; 15] = ["to", "in", "as", "into", "->", "→", "=", "إلى", "الى", "à", "en", "nach", "в", "a", "ile"];

/// Every way to read `q` as something wanted in something else.
fn split(q: &str) -> impl Iterator<Item = (&str, &str)> {
    TO.iter().flat_map(move |word| {
        q.match_indices(word).filter_map(move |(i, _)| {
            let (from, to) = (&q[..i], &q[i + word.len()..]);
            let apart = !word.chars().all(char::is_alphabetic) || (from.ends_with(' ') && to.starts_with(' '));
            let (from, to) = (from.trim(), to.trim());
            (apart && !from.is_empty() && !to.is_empty()).then_some((from, to))
        })
    })
}

fn units(q: &str) -> Option<Answer> {
    if let Some(found) = split(q).find_map(|(from, to)| {
        let (value, a) = measure(from)?;
        let b = find(to)?;
        if a.of == b.of { converted(value, a, b) } else { None }
    }) {
        return Some(found);
    }
    let (value, a) = measure(q).filter(|_| q.chars().next().is_some_and(|c| c.is_ascii_digit() || "-.(".contains(c)))?;
    converted(value, a, find(a.pair)?)
}

/// `10 km`, `(2+3) kg`, `km` (one of it).
fn measure(text: &str) -> Option<(f64, &'static Unit)> {
    if let Some(unit) = find(text) {
        return Some((1.0, unit));
    }
    text.char_indices().skip(1).find_map(|(i, _)| {
        let (value, name) = text.split_at(i);
        let unit = find(name)?;
        Some((calculate(&decimal(value.trim()))?, unit))
    })
}

/// `1,5` as `1.5`, and `1,500` as `1500`.
fn decimal(value: &str) -> String {
    let whole = without_grouping(value);
    if whole.contains('.') { whole } else { whole.replacen(',', ".", 1) }
}

/// The unit called `name`: by its symbol as it is written (`MB` is not `Mb`),
/// then by any name in any case. A small `b` after a capital is a bit.
fn find(name: &str) -> Option<&'static Unit> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let name = match name {
        "b" => "bit",
        "Kb" => "Kbit",
        "Mb" => "Mbit",
        "Gb" => "Gbit",
        "Tb" => return None,
        other => other,
    };
    let low = name.to_lowercase();
    let low = low.strip_prefix('°').filter(|rest| !rest.is_empty()).unwrap_or(&low);
    UNITS
        .iter()
        .find(|u| u.symbol == name)
        .or_else(|| UNITS.iter().find(|u| u.names.contains(&low)))
        .or_else(|| UNITS.iter().find(|u| u.symbol.to_lowercase() == low))
}

/// `value` of `a` in `b`.
fn convert(value: f64, a: &Unit, b: &Unit) -> f64 {
    (value * a.factor + a.offset - b.offset) / b.factor
}

fn written(value: f64, u: &Unit) -> String {
    let tight = matches!(u.symbol, "°" | "°C" | "°F");
    format!("{}{}{}", measured(value), if tight { "" } else { "\u{a0}" }, u.symbol)
}

fn converted(value: f64, a: &'static Unit, b: &'static Unit) -> Option<Answer> {
    let result = Some(convert(value, a, b)).filter(|v| v.is_finite())?;
    let mut out = Answer::new(Kind::Units, written(value, a), written(result, b));
    // The same in units that suit its size.
    let mut near: Vec<(f64, &Unit)> = UNITS
        .iter()
        .filter(|u| u.of == a.of && u.symbol != a.symbol && u.symbol != b.symbol)
        .map(|u| (convert(value, a, u), u))
        .filter(|(v, _)| v.is_finite() && (a.of == Of::Temperature || (0.01..100_000.0).contains(&v.abs())))
        .collect();
    near.sort_by(|(x, _), (y, _)| fit(*x).total_cmp(&fit(*y)));
    near.truncate(ALSO_MAX);
    out.also = near.into_iter().map(|(v, u)| written(v, u)).collect();
    Some(out)
}

/// How far `v` is from a size that is easy to read (about ten).
fn fit(v: f64) -> f64 {
    (v.abs().max(f64::MIN_POSITIVE).log10() - 1.0).abs()
}

// ── The fetch card ──────────────────────────────────────────────────────

/// Whether `query` asks for the system's card, as in a terminal.
pub fn wants_system(query: &str) -> bool {
    let q = query.trim().trim_start_matches(['>', '/']).trim();
    ["fetch", "fastfetch", "neofetch", "sysinfo"].iter().any(|name| q.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(q: &str) -> Option<String> {
        answer(q, false).map(|a| a.value.replace('\u{a0}', " "))
    }

    #[test]
    fn sums_are_answered_and_searches_are_not() {
        assert_eq!(value("2+3*4").as_deref(), Some("14"));
        assert_eq!(value("sqrt 16").as_deref(), Some("4"));
        assert_eq!(value("1,234,567 * 2").as_deref(), Some("2469134"));
        assert_eq!(value("٢+٣").as_deref(), Some("5"));
        assert_eq!(value("1/3").as_deref(), Some("0.333333"));
        for search in ["firefox", "7zip", "e", "pi", "2048", "f", "c", "in", "go to", "gimp 3", "log in"] {
            assert_eq!(answer(search, false), None, "{search}");
        }
        assert_eq!(answer("42", true).map(|a| a.value).as_deref(), Some("42"));
        assert_eq!(value("1/0"), None);
    }

    #[test]
    fn units_convert_both_ways_and_by_themselves() {
        assert_eq!(value("10 km to mi").as_deref(), Some("6.21371 mi"));
        assert_eq!(value("10km in miles").as_deref(), Some("6.21371 mi"));
        assert_eq!(value("10 in to cm").as_deref(), Some("25.4 cm"));
        assert_eq!(value("10 cm in in").as_deref(), Some("3.93701 in"));
        assert_eq!(value("72f").as_deref(), Some("22.2222°C"));
        assert_eq!(value("-40 °C to °F").as_deref(), Some("-40°F"));
        assert_eq!(value("0 c → k").as_deref(), Some("273.15 K"));
        assert_eq!(value("1,5 kg").as_deref(), Some("3.30693 lb"));
        assert_eq!(value("1,500 g to kg").as_deref(), Some("1.5 kg"));
        assert_eq!(value("(2+3) kg to lb").as_deref(), Some("11.0231 lb"));
        assert_eq!(value("1 GiB to MB").as_deref(), Some("1073.74 MB"));
        assert_eq!(value("60 mph").as_deref(), Some("96.5606 km/h"));
        assert_eq!(value("3 days to hours").as_deref(), Some("72 h"));
        assert_eq!(value("١٠ كم إلى ميل").as_deref(), Some("6.21371 mi"));
        assert_eq!(value("mile to km").as_deref(), Some("1.60934 km"));
        assert_eq!(value("10 km to kg"), None, "not the same kind");
        assert_eq!(value("8 Mb to MB").as_deref(), Some("1 MB"));
        assert_eq!(value("8 mb to kb").as_deref(), Some("8000 KB"));
        assert_eq!(value("1 cal to J").as_deref(), Some("4.184 J"));
        assert_eq!(value("1e308 km to nm"), None, "more than can be written");
        assert!(answer("1e308 C to K", false).unwrap().also.iter().all(|a| !a.contains("inf")));
        let also = answer("10 km to mi", false).unwrap().also;
        assert!(also.len() == ALSO_MAX && !also.iter().any(|a| a.ends_with("km") || a.ends_with("\u{a0}mi")), "{also:?}");
    }

    #[test]
    fn every_pair_is_a_unit_of_the_same_kind() {
        for u in UNITS {
            assert!(find(u.symbol).is_some_and(|f| std::ptr::eq(f, u)), "{} is ambiguous", u.symbol);
            assert!(u.pair.is_empty() || find(u.pair).is_some_and(|p| p.of == u.of), "{}", u.symbol);
            for name in u.names {
                assert!(find(name).is_some_and(|f| std::ptr::eq(f, u)), "{name} is ambiguous");
            }
        }
    }

    #[test]
    fn numbers_change_their_base() {
        assert_eq!(value("0xff").as_deref(), Some("255"));
        assert_eq!(value("255 in hex").as_deref(), Some("0xFF"));
        assert_eq!(value("0b1010 to decimal").as_deref(), Some("10"));
        assert_eq!(answer("0xff", false).unwrap().also, ["0xFF", "0b11111111", "0o377"]);
    }

    #[test]
    fn colors_come_back_in_every_notation() {
        let a = answer("#3a86ff", false).unwrap();
        assert_eq!((a.kind, a.value.as_str()), (Kind::Color, "rgb(58 134 255)"));
        assert_eq!(a.also[..2], ["#3a86ff".to_string(), "hsl(217 100% 61%)".to_string()]);
        assert!(a.also[2].starts_with("oklch(0.6") && a.swatch.is_some());
        assert_eq!(value("rgb(58, 134, 255)").as_deref(), Some("#3a86ff"));
        let clear = answer("#ff000080", false).unwrap();
        assert_eq!(clear.value, "rgb(255 0 0 / 0.502)");
        assert!(clear.also[1..].iter().all(|a| a.ends_with(" / 0.502)")), "{:?}", clear.also);
    }

    #[test]
    fn long_numbers_are_read_in_groups() {
        assert_eq!(grouped("1234567"), "1\u{202f}234\u{202f}567");
        assert_eq!(grouped("-12345.6789 m"), "-12\u{202f}345.6789 m");
        assert_eq!((grouped("1234").as_str(), grouped("0xFFFFF").as_str()), ("1234", "0xFFFFF"));
    }

    #[test]
    fn the_fetch_card_answers_to_its_usual_names() {
        assert!(["fetch", " Fastfetch ", ">fetch", "/neofetch"].iter().all(|q| wants_system(q)));
        assert!(["fetch mail", "fetc", ""].iter().all(|q| !wants_system(q)));
    }
}
