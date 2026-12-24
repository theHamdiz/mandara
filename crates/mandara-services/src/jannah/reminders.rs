//! When Jannah's reminders go out. A [`Plan`] is what the person chose:
//! nothing, the one morning reminder, a number of reminders spread evenly
//! between two times, or exact times. [`Plan::due`] says whether one is
//! to be sent now and [`Plan::next`] when to look again, so one timer is
//! all it takes. Pure: the clock, its time zone and what was already sent
//! come in as arguments.
//!
//! * Reminders are local wall-clock times. One that doesn't exist (the
//!   clocks went forward over it) goes out at the first moment after the
//!   gap; one that happens twice (the clocks went back) goes out once, the
//!   first time.
//! * After sleep or a late start only the latest missed one is still sent
//!   ([`Plan::due`]), never the ones before it.

use chrono::{DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike as _, Utc};

/// The morning reminder's hours: it goes out at the first of them, or later
/// in the morning when the computer was off.
const MORNING_HOUR: u32 = 7;
const NOON: u32 = 12;

pub const MINUTES_PER_DAY: u16 = 24 * 60;
/// Reminders a day: a time is a whole minute, so there can't be more.
pub const MAX_COUNT: i64 = MINUTES_PER_DAY as i64;
/// What a spread starts from until it is changed.
pub const DEFAULT_COUNT: i64 = 5;
pub const DEFAULT_START: &str = "08:00";
pub const DEFAULT_END: &str = "22:00";

/// A reminder this late is simply sent (a short sleep, a slow start).
const GRACE: Duration = Duration::minutes(30);
/// A missed reminder older than this is let go (the length of the morning).
const CATCH_UP: Duration = Duration::hours(5);
/// Days looked at around today: a time in a gap can land on the next day.
const DAYS_BACK: i64 = 2;
const DAYS_AHEAD: i64 = 3;
/// The longest gap looked across, minutes (a whole skipped date and more).
const MAX_GAP_MINUTES: i64 = 2 * MINUTES_PER_DAY as i64;

/// The `reminders` setting's values.
pub const OFF: &str = "off";
pub const MORNING: &str = "morning";
pub const SPREAD: &str = "spread";
pub const TIMES: &str = "times";

/// The person's settings, as written.
#[derive(Clone, Copy, Debug)]
pub struct Raw<'a> {
    /// `reminders`; `None` when it was never set.
    pub mode: Option<&'a str>,
    /// The older `morning_reminder` switch, which counts until `reminders`
    /// is set.
    pub morning: bool,
    pub count: i64,
    pub start: &'a str,
    pub end: &'a str,
    pub times: &'a [String],
}

/// What was already sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    /// The moment (Unix seconds) up to which every reminder is dealt with.
    pub until: Option<i64>,
    /// The day the morning reminder last went out.
    pub morning: Option<NaiveDate>,
}

/// The reminders of a day.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Plan {
    #[default]
    Off,
    /// One each morning.
    Morning,
    /// Spread evenly from `start` to `end` (minutes of the day; `end` before
    /// `start` crosses midnight, equal is the whole day).
    Spread { start: u16, end: u16, slots: Box<[u16]> },
    /// At exact minutes of the day, in order, each once.
    Times { slots: Box<[u16]> },
}

/// `HH:MM` (24 hours) as a minute of the day.
pub fn parse_time(text: &str) -> Option<u16> {
    let (h, m) = text.trim().split_once(':')?;
    let number = |s: &str, digits: std::ops::RangeInclusive<usize>| (digits.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u16>().ok()).flatten();
    let (h, m) = (number(h, 1..=2)?, number(m, 2..=2)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// A minute of the day as `HH:MM`.
pub fn format_time(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// `count` minutes of the day from `start` to `end`, both included, evenly
/// apart (one: at the start). In order through the day, each once.
fn spread(count: i64, start: u16, end: u16) -> Box<[u16]> {
    let count = count.clamp(1, MAX_COUNT);
    let day = i64::from(MINUTES_PER_DAY);
    let length = (i64::from(end) - i64::from(start)).rem_euclid(day);
    // The whole day comes back to its start: that minute counts once.
    let (length, steps) = if length == 0 { (day, count) } else { (length, (count - 1).max(1)) };
    let mut slots: Vec<u16> = (0..count).map(|i| ((i64::from(start) + (i * length + steps / 2) / steps) % day) as u16).collect();
    slots.sort_unstable();
    slots.dedup();
    slots.into()
}

/// The first moment the clocks of `tz` show `wall`, or the end of the gap
/// when they skip it.
pub fn moment_of<Tz: TimeZone>(tz: &Tz, wall: NaiveDateTime) -> Option<DateTime<Utc>> {
    (0..=MAX_GAP_MINUTES).find_map(|past| match tz.from_local_datetime(&(wall + Duration::minutes(past))) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.with_timezone(&Utc)),
        LocalResult::None => None,
    })
}

/// [`moment_of`] `minute` of `day`.
fn moment<Tz: TimeZone>(tz: &Tz, day: NaiveDate, minute: u16) -> Option<DateTime<Utc>> {
    moment_of(tz, day.and_time(NaiveTime::MIN) + Duration::minutes(i64::from(minute)))
}

impl Plan {
    pub fn resolve(raw: &Raw) -> Self {
        match raw.mode.map(|m| m.trim().to_ascii_lowercase()).as_deref() {
            None if raw.morning => Plan::Morning,
            Some(MORNING) => Plan::Morning,
            Some(SPREAD) => {
                let time = |text: &str, fallback: &str| parse_time(text).or_else(|| parse_time(fallback)).unwrap_or_default();
                let (start, end) = (time(raw.start, DEFAULT_START), time(raw.end, DEFAULT_END));
                Plan::Spread { start, end, slots: spread(raw.count, start, end) }
            }
            Some(TIMES) => {
                let mut slots: Vec<u16> = raw.times.iter().filter_map(|t| parse_time(t)).collect();
                slots.sort_unstable();
                slots.dedup();
                if slots.is_empty() { Plan::Off } else { Plan::Times { slots: slots.into() } }
            }
            _ => Plan::Off,
        }
    }

    /// The `reminders` value this is.
    pub fn mode(&self) -> &'static str {
        match self {
            Plan::Off => OFF,
            Plan::Morning => MORNING,
            Plan::Spread { .. } => SPREAD,
            Plan::Times { .. } => TIMES,
        }
    }

    /// The minutes of the day reminders go out at, in order.
    pub fn slots(&self) -> &[u16] {
        const MORNING_SLOT: [u16; 1] = [(MORNING_HOUR * 60) as u16];
        match self {
            Plan::Off => &[],
            Plan::Morning => &MORNING_SLOT,
            Plan::Spread { slots, .. } | Plan::Times { slots } => slots,
        }
    }

    /// The times of a day once `minutes` are added or taken out, as
    /// `reminder_times` lists them: the way from any plan to exact times.
    pub fn edited(&self, add: &[u16], remove: &[u16]) -> Vec<String> {
        let mut slots: Vec<u16> = self.slots().iter().chain(add).copied().filter(|m| !remove.contains(m)).collect();
        slots.sort_unstable();
        slots.dedup();
        slots.into_iter().map(format_time).collect()
    }

    /// The latest reminder time at or before `now`.
    fn latest<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<DateTime<Utc>> {
        let (tz, today, slots) = (now.timezone(), now.date_naive(), self.slots());
        (0..=DAYS_BACK).find_map(|back| {
            let day = today - Duration::days(back);
            // A day's moments only ever go up, so its slots can be halved.
            let n = slots.partition_point(|m| moment(&tz, day, *m).is_some_and(|t| t <= *now));
            moment(&tz, day, *slots.get(n.checked_sub(1)?)?)
        })
    }

    /// The first reminder time after `after` (looked for from the day before
    /// it on).
    fn first_after<Tz: TimeZone>(&self, after: &DateTime<Tz>) -> Option<DateTime<Utc>> {
        let (tz, today, slots) = (after.timezone(), after.date_naive(), self.slots());
        (-1..=DAYS_AHEAD).find_map(|ahead| {
            let day = today + Duration::days(ahead);
            let n = slots.partition_point(|m| moment(&tz, day, *m).is_some_and(|t| t <= *after));
            moment(&tz, day, *slots.get(n)?)
        })
    }

    /// Whether `missed`, not sent when it was due, is still worth sending at
    /// `now`: up to [`GRACE`] always; up to [`CATCH_UP`] on the same day,
    /// and for a spread only before its end.
    fn still_wanted<Tz: TimeZone>(&self, missed: DateTime<Utc>, now: &DateTime<Tz>) -> bool {
        let late = now.with_timezone(&Utc) - missed;
        if late <= GRACE {
            return true;
        }
        let inside = match self {
            Plan::Spread { start, end, .. } => {
                let day = i64::from(MINUTES_PER_DAY);
                let from = |m: i64| (m - i64::from(*start)).rem_euclid(day);
                start == end || from(i64::from(now.hour() * 60 + now.minute())) <= from(i64::from(*end))
            }
            _ => true,
        };
        late <= CATCH_UP && inside && missed.with_timezone(&now.timezone()).date_naive() == now.date_naive()
    }

    /// The moment every reminder up to is dealt with. One far ahead of `now`
    /// was written while the clock was wrong and doesn't count.
    fn dealt_with(sent: &Sent, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        sent.until.and_then(|s| DateTime::from_timestamp(s, 0)).filter(|t| *t - now <= GRACE)
    }

    /// Whether a reminder is to be sent now: the latest one that is due and
    /// not dealt with yet. However many were missed, it is one.
    pub fn due<Tz: TimeZone>(&self, sent: &Sent, now: &DateTime<Tz>) -> bool {
        match self {
            Plan::Off => false,
            Plan::Morning => (MORNING_HOUR..NOON).contains(&now.hour()) && sent.morning != Some(now.date_naive()),
            _ => self.latest(now).is_some_and(|slot| {
                Self::dealt_with(sent, now.with_timezone(&Utc)).is_some_and(|until| slot > until) && self.still_wanted(slot, now)
            }),
        }
    }

    /// When the next reminder after `now` goes out (one due right now is
    /// [`Plan::due`]'s).
    pub fn next<Tz: TimeZone>(&self, sent: &Sent, now: &DateTime<Tz>) -> Option<DateTime<Utc>> {
        // Never one that went out just before the clock was set back a bit.
        let after = match self {
            Plan::Morning => now.clone(),
            _ => Self::dealt_with(sent, now.with_timezone(&Utc)).map(|t| t.with_timezone(&now.timezone())).filter(|t| t > now).unwrap_or_else(|| now.clone()),
        };
        self.first_after(&after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Tz;

    const CAIRO: Tz = chrono_tz::Africa::Cairo;
    const BERLIN: Tz = chrono_tz::Europe::Berlin;

    fn at(tz: Tz, text: &str) -> DateTime<Tz> {
        let wall = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap();
        tz.from_local_datetime(&wall).earliest().unwrap()
    }

    fn times(list: &[&str]) -> Plan {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Plan::resolve(&Raw { mode: Some("times"), times: &list, ..raw() })
    }

    fn spread_of(count: i64, start: &str, end: &str) -> Plan {
        Plan::resolve(&Raw { mode: Some("spread"), count, start, end, ..raw() })
    }

    fn raw() -> Raw<'static> {
        Raw { mode: None, morning: false, count: DEFAULT_COUNT, start: DEFAULT_START, end: DEFAULT_END, times: &[] }
    }

    fn sent(at: &DateTime<Tz>) -> Sent {
        Sent { until: Some(at.timestamp()), morning: None }
    }

    fn shown(plan: &Plan) -> Vec<String> {
        plan.slots().iter().map(|m| format_time(*m)).collect()
    }

    /// Lives through `from..to` the way the shell does (one wake-up at
    /// [`Plan::next`], one look at [`Plan::due`]) and lists what was sent.
    fn live(plan: &Plan, from: DateTime<Tz>, to: DateTime<Tz>, mut state: Sent) -> Vec<String> {
        let (tz, mut now, mut out) = (from.timezone(), from, Vec::new());
        loop {
            if plan.due(&state, &now) {
                out.push(now.format("%d %H:%M %Z").to_string());
                state = Sent { until: Some(now.timestamp()), morning: Some(now.date_naive()) };
                assert!(!plan.due(&state, &now), "sent twice at {now}");
            }
            let Some(next) = plan.next(&state, &now) else { return out };
            let next = next.with_timezone(&tz);
            assert!(next > now, "the timer must move on: {now} -> {next}");
            if next >= to {
                return out;
            }
            now = next;
        }
    }

    #[test]
    fn times_are_read_strictly() {
        for (text, want) in [
            ("08:00", Some(480)),
            ("8:05", Some(485)),
            (" 23:59 ", Some(1439)),
            ("00:00", Some(0)),
            ("24:00", None),
            ("12:60", None),
            ("12:5", None),
            ("1200", None),
            ("", None),
            (":", None),
            ("+8:00", None),
            ("-1:00", None),
            ("08:00:00", None),
            ("noon", None),
        ] {
            assert_eq!(parse_time(text), want, "{text:?}");
        }
        assert_eq!(format_time(485), "08:05");
    }

    #[test]
    fn a_spread_covers_its_window_evenly() {
        for (count, start, end, want) in [
            (1, "08:00", "22:00", vec!["08:00"]),
            (2, "08:00", "22:00", vec!["08:00", "22:00"]),
            (3, "08:00", "22:00", vec!["08:00", "15:00", "22:00"]),
            (5, "08:00", "22:00", vec!["08:00", "11:30", "15:00", "18:30", "22:00"]),
            // Across midnight.
            (3, "22:00", "02:00", vec!["00:00", "02:00", "22:00"]),
            // The same start and end: the whole day, its start once.
            (4, "06:00", "06:00", vec!["00:00", "06:00", "12:00", "18:00"]),
            // More than the window has minutes: one a minute.
            (50, "10:00", "10:02", vec!["10:00", "10:01", "10:02"]),
            // Out of range counts are held to what makes sense.
            (0, "09:00", "10:00", vec!["09:00"]),
            (-7, "09:00", "10:00", vec!["09:00"]),
            // A time that can't be read falls back to the default.
            (2, "late", "25:00", vec!["08:00", "22:00"]),
        ] {
            assert_eq!(shown(&spread_of(count, start, end)), want, "{count} from {start} to {end}");
        }
        assert_eq!(spread_of(i64::MAX, "00:00", "00:00").slots().len(), usize::from(MINUTES_PER_DAY));
        assert_eq!(spread_of(100, "08:00", "22:00").slots().len(), 100);
    }

    #[test]
    fn exact_times_are_sorted_once_each_and_valid() {
        assert_eq!(shown(&times(&["21:15", "6:30", "21:15", "nonsense", "06:30", "25:00"])), ["06:30", "21:15"]);
        assert_eq!(times(&[]), Plan::Off);
        assert_eq!(times(&["nonsense"]), Plan::Off);
    }

    #[test]
    fn adding_or_removing_a_time_keeps_the_others() {
        assert_eq!(times(&["08:00", "20:00"]).edited(&[600, 480], &[]), ["08:00", "10:00", "20:00"]);
        assert_eq!(times(&["08:00", "20:00"]).edited(&[], &[480]), ["20:00"]);
        // From a spread and from the morning reminder too.
        assert_eq!(spread_of(3, "08:00", "22:00").edited(&[], &[900]), ["08:00", "22:00"]);
        assert_eq!(Plan::Morning.edited(&[1200], &[]), ["07:00", "20:00"]);
        assert!(Plan::Off.edited(&[], &[480]).is_empty());
    }

    #[test]
    fn the_old_switch_counts_until_the_new_setting_is_there() {
        let resolve = |mode, morning| Plan::resolve(&Raw { mode, morning, ..raw() });
        assert_eq!(resolve(None, true), Plan::Morning);
        assert_eq!(resolve(None, false), Plan::Off);
        assert_eq!(resolve(Some("off"), true), Plan::Off);
        assert_eq!(resolve(Some("morning"), false), Plan::Morning);
        assert_eq!(resolve(Some("Spread"), true).mode(), SPREAD);
        assert_eq!(resolve(Some("something else"), true), Plan::Off);
    }

    #[test]
    fn the_morning_reminder_is_the_one_it_always_was() {
        let none = Sent::default();
        for (now, due, next) in [
            ("2026-11-03 05:00:00", false, "2026-11-03 07:00:00"),
            ("2026-11-03 07:00:00", true, "2026-11-04 07:00:00"),
            ("2026-11-03 11:59:59", true, "2026-11-04 07:00:00"),
            ("2026-11-03 12:00:00", false, "2026-11-04 07:00:00"),
        ] {
            let now = at(CAIRO, now);
            assert_eq!(Plan::Morning.due(&none, &now), due, "{now}");
            assert_eq!(Plan::Morning.next(&none, &now), Some(at(CAIRO, next).with_timezone(&Utc)), "{now}");
        }
        // Once a morning, whatever restarts.
        let now = at(CAIRO, "2026-11-03 09:00:00");
        let today = Sent { until: None, morning: Some(now.date_naive()) };
        assert!(!Plan::Morning.due(&today, &now));
        assert!(Plan::Morning.due(&today, &at(CAIRO, "2026-11-04 07:00:00")));
    }

    #[test]
    fn a_day_is_lived_with_one_timer() {
        let from = at(CAIRO, "2026-11-03 07:00:00");
        let to = at(CAIRO, "2026-11-05 07:00:00");
        assert_eq!(
            live(&spread_of(3, "08:00", "22:00"), from, to, sent(&from)),
            ["03 08:00 EET", "03 15:00 EET", "03 22:00 EET", "04 08:00 EET", "04 15:00 EET", "04 22:00 EET"]
        );
        assert_eq!(live(&times(&["23:50", "00:10"]), from, to, sent(&from)), ["03 23:50 EET", "04 00:10 EET", "04 23:50 EET", "05 00:10 EET"]);
        // A window across midnight.
        assert_eq!(
            live(&spread_of(3, "22:00", "02:00"), from, to, sent(&from)),
            ["03 22:00 EET", "04 00:00 EET", "04 02:00 EET", "04 22:00 EET", "05 00:00 EET", "05 02:00 EET"]
        );
        assert!(live(&Plan::Off, from, to, sent(&from)).is_empty());
    }

    #[test]
    fn a_minute_apart_all_day_never_doubles_or_drops_one() {
        let from = at(CAIRO, "2026-11-03 00:00:00");
        let day = live(&spread_of(MAX_COUNT, "00:00", "00:00"), from, from + Duration::days(1), sent(&(from - Duration::seconds(1))));
        assert_eq!(day.len(), usize::from(MINUTES_PER_DAY));
    }

    #[test]
    fn at_most_one_is_caught_up() {
        let hourly = times(&["08:00", "09:00", "10:00", "11:00", "12:00"]);
        let before = sent(&at(CAIRO, "2026-11-03 07:30:00"));
        // Woken at 11:20: 11:00's, once, then on with 12:00.
        let now = at(CAIRO, "2026-11-03 11:20:00");
        assert_eq!(live(&hourly, now, at(CAIRO, "2026-11-04 00:00:00"), before), ["03 11:20 EET", "03 12:00 EET"]);
        // Days of sleep are no different.
        let long_ago = sent(&at(CAIRO, "2026-10-01 07:30:00"));
        assert_eq!(live(&hourly, now, at(CAIRO, "2026-11-04 00:00:00"), long_ago), ["03 11:20 EET", "03 12:00 EET"]);
    }

    #[test]
    fn an_old_miss_is_let_go() {
        let evening = times(&["22:00"]);
        let before = sent(&at(CAIRO, "2026-11-03 21:00:00"));
        for (now, due) in [
            ("2026-11-03 22:10:00", true),
            ("2026-11-03 23:59:00", true),
            // Another day began.
            ("2026-11-04 00:20:00", false),
            ("2026-11-04 09:00:00", false),
        ] {
            assert_eq!(evening.due(&before, &at(CAIRO, now)), due, "{now}");
        }
        assert!(times(&["23:50"]).due(&before, &at(CAIRO, "2026-11-04 00:10:00")));
        // The same day, but too long ago.
        assert!(times(&["08:00"]).due(&sent(&at(CAIRO, "2026-11-03 07:00:00")), &at(CAIRO, "2026-11-03 12:59:00")));
        assert!(!times(&["08:00"]).due(&sent(&at(CAIRO, "2026-11-03 07:00:00")), &at(CAIRO, "2026-11-03 13:01:00")));
        // A spread keeps to its hours: past its end only the grace is left.
        let day = spread_of(2, "08:00", "20:00");
        assert!(day.due(&before_day(), &at(CAIRO, "2026-11-03 11:00:00")));
        assert!(day.due(&before_day(), &at(CAIRO, "2026-11-03 20:25:00")));
        assert!(!day.due(&before_day(), &at(CAIRO, "2026-11-03 21:00:00")));
    }

    fn before_day() -> Sent {
        sent(&at(CAIRO, "2026-11-03 06:00:00"))
    }

    #[test]
    fn nothing_is_caught_up_before_the_first_look() {
        // Never looked before (just switched on): the past isn't owed.
        let plan = spread_of(5, "08:00", "22:00");
        let now = at(CAIRO, "2026-11-03 15:10:00");
        assert!(!plan.due(&Sent::default(), &now));
        assert_eq!(plan.next(&Sent::default(), &now), Some(at(CAIRO, "2026-11-03 18:30:00").with_timezone(&Utc)));
    }

    #[test]
    fn a_restart_repeats_nothing() {
        let plan = times(&["10:00"]);
        let now = at(CAIRO, "2026-11-03 10:00:00");
        assert!(plan.due(&before_day(), &now));
        let state = sent(&now);
        for later in ["2026-11-03 10:00:00", "2026-11-03 10:00:30", "2026-11-03 11:00:00", "2026-11-04 09:59:59"] {
            assert!(!plan.due(&state, &at(CAIRO, later)), "{later}");
        }
        assert!(plan.due(&state, &at(CAIRO, "2026-11-04 10:00:00")));
    }

    #[test]
    fn a_clock_set_back_a_little_repeats_nothing() {
        let plan = times(&["10:00", "18:00"]);
        let state = sent(&at(CAIRO, "2026-11-03 10:00:01"));
        // A time server corrects two seconds.
        let now = at(CAIRO, "2026-11-03 09:59:59");
        assert!(!plan.due(&state, &now));
        assert_eq!(plan.next(&state, &now), Some(at(CAIRO, "2026-11-03 18:00:00").with_timezone(&Utc)));
        // A clock that was a year ahead doesn't silence the year.
        let wrong = sent(&at(CAIRO, "2027-11-03 10:00:00"));
        assert_eq!(plan.next(&wrong, &now), Some(at(CAIRO, "2026-11-03 10:00:00").with_timezone(&Utc)));
    }

    #[test]
    fn clocks_going_forward_move_a_skipped_time_to_the_end_of_the_gap() {
        // Berlin, 29 March 2026: 02:00 becomes 03:00.
        let from = at(BERLIN, "2026-03-28 12:00:00");
        let to = at(BERLIN, "2026-03-30 12:00:00");
        assert_eq!(live(&times(&["02:30"]), from, to, sent(&from)), ["29 03:00 CEST", "30 02:30 CEST"]);
        // Several in the gap, and one right at its end: one, not a burst.
        assert_eq!(live(&times(&["02:10", "02:30", "03:00", "04:00"]), from, at(BERLIN, "2026-03-29 12:00:00"), sent(&from)), ["29 03:00 CEST", "29 04:00 CEST"]);
        // Cairo's change is at midnight (24 April 2026).
        let from = at(CAIRO, "2026-04-23 12:00:00");
        assert_eq!(live(&times(&["00:30"]), from, at(CAIRO, "2026-04-25 12:00:00"), sent(&from)), ["24 01:00 EEST", "25 00:30 EEST"]);
    }

    #[test]
    fn a_time_that_happens_twice_is_sent_once() {
        // Berlin, 25 October 2026: 03:00 becomes 02:00 again.
        let from = at(BERLIN, "2026-10-24 12:00:00");
        let to = at(BERLIN, "2026-10-26 12:00:00");
        assert_eq!(live(&times(&["02:30"]), from, to, sent(&from)), ["25 02:30 CEST", "26 02:30 CET"]);
    }

    #[test]
    fn a_skipped_date_is_not_a_burst() {
        // Samoa had no 30 December 2011.
        let apia = chrono_tz::Pacific::Apia;
        let from = at(apia, "2011-12-29 07:00:00");
        let got = live(&times(&["08:00", "20:00"]), from, at(apia, "2012-01-01 00:00:00"), sent(&from));
        assert_eq!(got.iter().map(|s| &s[..8]).collect::<Vec<_>>(), ["29 08:00", "29 20:00", "31 00:00", "31 08:00", "31 20:00"]);
    }

    #[test]
    fn a_new_time_zone_is_followed() {
        let plan = times(&["10:00"]);
        let state = sent(&at(CAIRO, "2026-11-03 10:00:00"));
        // The same moment, seen in Berlin (an hour earlier there).
        let now = at(CAIRO, "2026-11-03 10:30:00").with_timezone(&BERLIN);
        assert!(!plan.due(&state, &now));
        assert_eq!(plan.next(&state, &now), Some(at(BERLIN, "2026-11-03 10:00:00").with_timezone(&Utc)));
    }
}
