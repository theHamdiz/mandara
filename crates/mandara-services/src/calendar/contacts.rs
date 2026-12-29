//! Birthdays from contacts files (vCard, `.vcf`), as yearly all-day events.

use chrono::NaiveDate;

use super::{Event, Freq, RRule, When, split_line, unescape, unfold};

/// Birthdays are listed from this year on: long enough back for any
/// calendar page, and few repeats to work out. A leap year, so 29 February
/// exists in it.
const FIRST_YEAR: i32 = 2000;

/// The birthday of every contact in `text` that has one.
pub(super) fn birthdays(text: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let mut card: Option<Card> = None;
    for raw in unfold(text) {
        let Some(line) = split_line(&raw) else { continue };
        // `item1.BDAY`: a group's name comes before the property's.
        let name = line.name.rsplit('.').next().unwrap_or_default();
        match name {
            "BEGIN" if line.value.trim().eq_ignore_ascii_case("VCARD") => card = Some(Card::default()),
            "END" if line.value.trim().eq_ignore_ascii_case("VCARD") => events.extend(card.take().and_then(Card::event)),
            _ => {
                let Some(card) = card.as_mut() else { continue };
                match name {
                    "FN" => card.name = unescape(line.value).trim().to_string(),
                    "N" if card.parts.is_empty() => card.parts = spoken(line.value),
                    "UID" => card.uid = line.value.trim().to_string(),
                    "BDAY" => {
                        card.born = birth_date(line.value);
                        card.bday = line.value.split('T').next().unwrap_or_default().chars().filter(char::is_ascii_digit).collect();
                    }
                    _ => {}
                }
            }
        }
    }
    events
}

#[derive(Default)]
struct Card {
    uid: String,
    name: String,
    /// The name from its parts, for a card without a full one.
    parts: String,
    born: Option<NaiveDate>,
    /// The digits of the date as written: with the name, they tell cards
    /// without a `UID` apart.
    bday: String,
}

impl Card {
    fn event(self) -> Option<Event> {
        let start = self.born?;
        let name = if self.name.is_empty() { self.parts } else { self.name };
        if name.is_empty() {
            return None;
        }
        Some(Event {
            uid: if self.uid.is_empty() { format!("birthday:{name}:{}", self.bday) } else { format!("birthday:{}", self.uid) },
            summary: mandara_i18n::tf("{name}'s birthday", &[("name", &name)]),
            location: String::new(),
            description: String::new(),
            start: When::Date(start),
            end: When::Date(start.succ_opt()?),
            rrule: Some(RRule { freq: Freq::Yearly, interval: 1, count: None, until: None, by_day: Vec::new(), by_month_day: Vec::new(), every_year: true }),
            exdates: Vec::new(),
            recurrence_id: None,
            alarms: Vec::new(),
        })
    }
}

/// `Family;Given;Middle;Prefix;Suffix` as it is said: given names first.
fn spoken(value: &str) -> String {
    let parts: Vec<String> = value.split(';').map(|part| unescape(part).trim().to_string()).collect();
    [1, 2, 0].iter().filter_map(|i| parts.get(*i)).filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

/// The first birthday to list: `1985-04-12`, `19850412`, either with a time
/// after it, or `--0412` without a year. Words and a missing day give none.
fn birth_date(value: &str) -> Option<NaiveDate> {
    let date = value.trim().split('T').next()?;
    let digits: String = date.chars().filter(|c| *c != '-').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, day) = match digits.len() {
        8 => (digits[..4].parse::<i32>().ok()?, &digits[4..]),
        4 if date.starts_with("--") => (FIRST_YEAR, &digits[..]),
        _ => return None,
    };
    let (month, day) = (day[..2].parse().ok()?, day[2..].parse().ok()?);
    // A real date first: a 29 February in a year without one is a mistake.
    NaiveDate::from_ymd_opt(year, month, day)?;
    NaiveDate::from_ymd_opt(year.max(FIRST_YEAR), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{occurrences, parse};
    use chrono::{Datelike as _, Local, TimeZone as _};

    const CARDS: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Mona Adel\r\nN:Adel;Mona;;;\r\nBDAY:1985-04-12\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nN:Haddad;Omar;Ali;;\r\nitem1.BDAY;VALUE=date:--0301\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:No Birthday\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:4.0\r\nUID:leap\r\nFN:Layla\r\n Nour\r\nBDAY:19960229\r\nEND:VCARD\r\n";

    #[test]
    fn dates_come_with_and_without_a_year() {
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        assert_eq!(birth_date("1985-04-12"), day(2000, 4, 12));
        assert_eq!(birth_date("20100412"), day(2010, 4, 12));
        assert_eq!(birth_date("1985-04-12T00:00:00Z"), day(2000, 4, 12));
        assert_eq!(birth_date("--0229"), day(2000, 2, 29));
        assert_eq!(birth_date("--04-12"), day(2000, 4, 12));
        assert_eq!(birth_date("1604-02-29"), day(2000, 2, 29), "a year that stands for none");
        for bad in ["", "circa 1800", "1985-04", "1985", "19850230", "0412", "١٩٨٥٠٤١٢"] {
            assert_eq!(birth_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn contacts_give_a_birthday_every_year() {
        let events: Vec<(usize, Event)> = parse(CARDS).into_iter().map(|e| (0, e)).collect();
        let window = |y: i32| (Local.with_ymd_and_hms(y, 1, 1, 0, 0, 0).unwrap(), Local.with_ymd_and_hms(y + 1, 1, 1, 0, 0, 0).unwrap());
        let year = |y: i32| {
            let (from, to) = window(y);
            occurrences(&events, from, to).iter().map(|o| (o.start.month(), o.start.day(), o.all_day)).collect::<Vec<_>>()
        };
        assert_eq!(year(2027), [(2, 28, true), (3, 1, true), (4, 12, true)], "29 February moves to the 28th");
        assert_eq!(year(2028), [(2, 29, true), (3, 1, true), (4, 12, true)]);
        let names: Vec<&str> = events.iter().map(|(_, e)| e.summary.as_str()).collect();
        assert_eq!(names, ["Mona Adel's birthday", "Omar Ali Haddad's birthday", "LaylaNour's birthday"]);
    }

    #[test]
    fn a_folder_of_contacts_is_read_like_one_of_calendars() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.vcf"), CARDS).unwrap();
        std::fs::write(dir.path().join("b.ics"), "BEGIN:VEVENT\nUID:b\nDTSTART:20260102T100000Z\nEND:VEVENT\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), CARDS).unwrap();
        let load = || crate::calendar::load(dir.path().to_str().unwrap()).unwrap();
        let loaded = load();
        assert_eq!((parse(&loaded.text).len(), loaded.unread.len()), (4, 0));
        // One that can't be read is named; the others still show.
        std::fs::write(dir.path().join("c.vcf"), [0xff, 0xfe, 0x00]).unwrap();
        let loaded = load();
        assert_eq!(parse(&loaded.text).len(), 4);
        assert!(matches!(&loaded.unread[..], [one] if one.contains("c.vcf")), "{:?}", loaded.unread);
    }

    #[test]
    fn people_of_one_name_keep_their_own_birthdays() {
        let card = |bday: &str| format!("BEGIN:VCARD\nFN:Alex Smith\nBDAY:{bday}\nEND:VCARD\n");
        let shown = |cards: &str| {
            let events: Vec<(usize, Event)> = parse(cards).into_iter().map(|e| (0, e)).collect();
            occurrences(&events, Local.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap(), Local.with_ymd_and_hms(2028, 1, 1, 0, 0, 0).unwrap()).len()
        };
        assert_eq!(shown(&(card("1985-10-29") + &card("1990-10-29"))), 2);
        assert_eq!(shown(&(card("1985-10-29") + &card("19851029"))), 1, "one person in two files");
    }

    /// Clocks go back on 29 October 2000, the first repeat of this birthday.
    #[test]
    fn a_birthday_lasts_one_day_whatever_the_clocks_do() {
        const ZONE: &str = "Europe/Berlin";
        if std::env::var("TZ").as_deref() != Ok(ZONE) {
            let name = "calendar::contacts::tests::a_birthday_lasts_one_day_whatever_the_clocks_do";
            let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name]).env("TZ", ZONE).output().unwrap();
            assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
            return;
        }
        let events: Vec<(usize, Event)> = parse("BEGIN:VCARD\nFN:Mona\nBDAY:1985-10-29\nEND:VCARD\n").into_iter().map(|e| (0, e)).collect();
        let all = occurrences(&events, Local.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).unwrap(), Local.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).unwrap());
        assert_eq!(all.len(), 30);
        for day in all {
            let next = day.start.date_naive().succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap();
            assert_eq!(day.end.naive_local(), next);
        }
    }
}
