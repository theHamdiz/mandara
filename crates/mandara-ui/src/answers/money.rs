//! Amounts of money in another currency, at the day's rates.

use mandara_i18n::{t, tf, tk};
use mandara_services::desktop_feeds::Rates;

use super::{ALSO_MAX, Answer, Kind, decimal, split};
use crate::apps::calculate;

/// The currency every rate is kept against.
pub const BASE: &str = "USD";

/// Currencies that go by a name or a sign, the best known first: these are
/// understood without saying what into.
const NAMED: [(&str, &[&str]); 21] = [
    ("USD", &["$", "us$", "dollar", "dollars", "usd", "دولار"]),
    ("EUR", &["€", "euro", "euros", "eur", "يورو"]),
    ("GBP", &["£", "pound sterling", "sterling", "gbp", "quid"]),
    ("EGP", &["egyptian pound", "egyptian pounds", "egp", "جنيه", "جنيه مصري"]),
    ("SAR", &["riyal", "riyals", "saudi riyal", "sar", "ريال", "ريال سعودي"]),
    ("AED", &["dirham", "dirhams", "aed", "درهم", "درهم اماراتي"]),
    ("KWD", &["kuwaiti dinar", "kwd", "دينار كويتي"]),
    ("QAR", &["qatari riyal", "qar", "ريال قطري"]),
    ("JPY", &["¥", "yen", "jpy"]),
    ("CNY", &["yuan", "renminbi", "rmb", "cny"]),
    ("INR", &["₹", "rupee", "rupees", "inr"]),
    ("TRY", &["₺", "lira"]),
    ("RUB", &["₽", "ruble", "rubles", "rouble", "roubles", "rub"]),
    ("KRW", &["₩", "krw"]),
    ("BRL", &["r$", "reais", "brl"]),
    ("CHF", &["franc", "francs", "chf"]),
    ("CAD", &["c$", "canadian dollar", "canadian dollars", "cad"]),
    ("AUD", &["a$", "australian dollar", "australian dollars", "aud"]),
    ("SEK", &["sek", "swedish krona"]),
    ("PLN", &["zł", "zloty", "pln"]),
    ("UAH", &["₴", "hryvnia", "uah"]),
];

/// Every other currency there is a rate for, by its code.
const CODES: &str = " AFN ALL AMD ANG AOA ARS AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BSD BTN BWP BYN BZD CDF CLP COP CRC CUP CVE CZK DJF DKK DOP DZD ERN ETB FJD FKP FOK GEL GGP GHS GIP GMD GNF GTQ GYD HKD HNL HRK HTG HUF IDR ILS IMP IQD IRR ISK JEP JMD JOD KES KGS KHR KID KMF KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR PYG RON RSD RWF SBD SCR SDG SGD SHP SLE SOS SRD SSP STN SYP SZL THB TJS TMT TND TOP TRY TTD TVD TWD TZS UGX UYU UZS VES VND VUV WST XAF XCD XOF XPF YER ZAR ZMW ZWL ";

fn named(text: &str) -> Option<&'static str> {
    let low = mandara_services::world_clock::fold(text.trim());
    NAMED.iter().find(|(_, names)| names.contains(&low.as_str())).map(|(code, _)| *code)
}

/// A currency by name, sign or code.
fn currency(text: &str) -> Option<&'static str> {
    named(text).or_else(|| {
        let code = text.trim().to_ascii_uppercase();
        (code.len() == CODE_LEN && code.bytes().all(|b| b.is_ascii_uppercase())).then(|| CODES.find(&format!(" {code} "))).flatten().map(|at| &CODES[at + 1..at + 1 + CODE_LEN])
    })
}

const CODE_LEN: usize = 3;

/// `100 usd`, `$100`, `(2+3) euro`, `usd` (one of it).
fn amount(text: &str, unit: fn(&str) -> Option<&'static str>) -> Option<(f64, &'static str)> {
    let text = text.trim();
    if let Some(code) = unit(text) {
        return Some((1.0, code));
    }
    text.char_indices().skip(1).find_map(|(i, _)| {
        let (a, b) = text.split_at(i);
        let (value, code) = unit(b).map(|code| (a, code)).or_else(|| unit(a).map(|code| (b, code)))?;
        Some((calculate(&decimal(value.trim()))?, code))
    })
}

/// What `q` wants changed into what.
fn asked(q: &str) -> Option<(f64, &'static str, &'static str)> {
    if let Some(found) = split(q).find_map(|(from, to)| {
        let (value, from) = amount(from, currency)?;
        let to = currency(to)?;
        (from != to).then_some((value, from, to))
    }) {
        return Some(found);
    }
    let figures = q.bytes().any(|b| b.is_ascii_digit());
    let (value, from) = figures.then(|| amount(q, named)).flatten()?;
    Some((value, from, if from == BASE { "EUR" } else { BASE }))
}

/// Whether `q`, put as a sum (`=`) or not, needs the day's rates.
pub fn wants_rates(q: &str) -> bool {
    let q = q.trim();
    let q = q.strip_prefix('=').unwrap_or(q);
    // (Far more bytes than a question can have, before it is read at all.)
    if q.len() > super::MAX_QUERY * 4 {
        return false;
    }
    let q = super::plain(q);
    let q = q.trim();
    q.len() <= super::MAX_QUERY && asked(q).is_some()
}

fn money(value: f64, code: &str) -> String {
    // What is worth little is told in more places.
    let places = if value != 0.0 && value.abs() < 1.0 { 4 } else { 2 };
    format!("{value:.places$}\u{a0}{code}")
}

/// `rates`: against [`BASE`]; an error while they can't be had, nothing
/// while they are on their way.
pub(super) fn answer(q: &str, rates: Option<&Result<Rates, String>>) -> Option<Answer> {
    let (value, from, to) = asked(q)?;
    let mut out = Answer::new(Kind::Currency, money(value, from), "");
    let rates = match rates {
        Some(Ok(rates)) => rates,
        Some(Err(_)) => {
            out.value = t("Couldn't get exchange rates").to_string();
            out.ready = false;
            return Some(out);
        }
        None => {
            out.value = t("Loading…").to_string();
            out.ready = false;
            return Some(out);
        }
    };
    let of = |code: &str| if code == BASE { Some(1.0) } else { rates.rates.get(code).copied().filter(|r| *r > 0.0) };
    let base = value / of(from)?;
    let worth = |code: &str| Some(money(Some(base * of(code)?).filter(|v| v.is_finite())?, code));
    out.value = worth(to)?;
    out.also = ["EUR", "USD", "GBP", "EGP", "SAR"].into_iter().filter(|c| *c != from && *c != to).filter_map(worth).take(ALSO_MAX).collect();
    let day = chrono::DateTime::from_timestamp(rates.updated, 0)?.with_timezone(&chrono::Local);
    out.note = Some(tf(tk("Rates by ExchangeRate-API · {date}"), &[("date", &crate::widgets::clock::short_date(&day))]));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates() -> Result<Rates, String> {
        Ok(Rates { base: BASE.into(), rates: [("EUR", 0.8), ("EGP", 50.0), ("JPY", 150.0), ("USD", 1.0)].map(|(c, r)| (c.to_string(), r)).into(), updated: 1_798_848_000 })
    }

    fn value(q: &str) -> Option<String> {
        answer(q, Some(&rates())).map(|a| a.value.replace('\u{a0}', " "))
    }

    #[test]
    fn money_changes_hands() {
        assert_eq!(value("100 usd to eur").as_deref(), Some("80.00 EUR"));
        assert_eq!(value("$100 in egp").as_deref(), Some("5000.00 EGP"));
        assert_eq!(value("80 euros to dollars").as_deref(), Some("100.00 USD"));
        assert_eq!(value("1,000 egp to eur").as_deref(), Some("16.00 EUR"));
        assert_eq!(value("usd to jpy").as_deref(), Some("150.00 JPY"));
        assert_eq!(value("€80").as_deref(), Some("100.00 USD"));
        assert_eq!(value("100 دولار إلى جنيه").as_deref(), Some("5000.00 EGP"));
        assert_eq!(value("1 jpy to usd").as_deref(), Some("0.0067 USD"));
    }

    #[test]
    fn words_are_not_money() {
        for q in ["3 all", "10 top", "euro truck simulator", "dollar", "top", "10 km to mi", "5 try", "10 pounds to kg", "usd"] {
            assert!(!wants_rates(q), "{q}");
        }
    }

    #[test]
    fn what_is_no_amount_is_not_answered() {
        assert!(wants_rates(" = 25 usd to egp") && wants_rates("=€5"));
        let long = format!("{}1 usd to eur", "1+".repeat(200));
        assert!(!wants_rates(&long) && answer("1", None).is_none());
        let much = "1e308";
        assert!(value(&format!("{much} usd to egp")).is_none(), "more than a number can hold");
        let less = answer(&format!("{much} usd to eur"), Some(&rates())).unwrap();
        assert!(!less.value.contains("inf") && !less.also.iter().any(|also| also.contains("inf")));
    }

    #[test]
    fn without_rates_there_is_nothing_to_copy() {
        assert!(!answer("5 usd to eur", None).unwrap().ready);
        assert!(!answer("5 usd to eur", Some(&Err("offline".into()))).unwrap().ready);
        assert!(answer("5 usd to eur", Some(&rates())).unwrap().ready);
    }
}
