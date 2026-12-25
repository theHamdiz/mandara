//! `jannah reminders …`: how many reminders go out a day and when. Every
//! one answers with the times of the day and the next one due, so a change
//! shows what it did.

use chrono::{DateTime, Local, SecondsFormat, Utc};
use gpui::App;
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec};
use mandara_services::jannah::reminders::{self, Plan, Sent};
use serde_json::{Value, json};
use toml::Value as Toml;

use super::{ID, Settings, ensure_timer, model, settings};

const SECS_PER_MIN: i64 = 60;
/// The on/off switch from before `reminders`.
const OLDER_SWITCH: &str = "morning_reminder";

/// The commands, for [`super::register_commands`].
pub(super) fn all() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("jannah reminders", tk("The day's reminders and when the next one is due"), |_, cx| Ok(status(cx))).example("jannah reminders"),
        CommandSpec::new("jannah reminders count", tk("Send this many reminders a day, spread evenly between two times"), |a, cx| {
            let n = a.int(0)?;
            if !(1..=reminders::MAX_COUNT).contains(&n) {
                return Err(tf("Choose between 1 and {max} reminders a day", &[("max", &reminders::MAX_COUNT)]));
            }
            let mut keys = vec![("reminders", reminders::SPREAD.into()), ("reminder_count", Toml::Integer(n))];
            for (at, key) in [(1, "reminder_start"), (2, "reminder_end")] {
                if let Some(text) = a.get(at) {
                    keys.push((key, reminders::format_time(minute(text)?).into()));
                }
            }
            Ok(set(keys, cx))
        })
        .arg(ArgSpec::required("count", ArgKind::Integer, tk("how many a day")))
        .arg(ArgSpec::optional("start", ArgKind::String, tk("the first one, like 08:00")))
        .arg(ArgSpec::optional("end", ArgKind::String, tk("the last one, like 22:00 (before the start: after midnight)")))
        .example("jannah reminders count 5")
        .example("jannah reminders count 12 06:00 23:00"),
        CommandSpec::new("jannah reminders add", tk("Add reminders at exact times; the ones you have stay"), |a, cx| {
            let add = minutes(&a.rest(0))?;
            let times = plan(cx).edited(&add, &[]);
            Ok(set_times(times, cx))
        })
        .arg(ArgSpec::required("times", ArgKind::String, tk("one or more times, like 08:00 13:30")))
        .example("jannah reminders add 13:30")
        .example("jannah reminders add 06:00 21:15"),
        CommandSpec::new("jannah reminders remove", tk("Remove the reminders at these times; the others stay"), |a, cx| {
            let remove = minutes(&a.rest(0))?;
            let plan = plan(cx);
            if let Some(m) = remove.iter().find(|m| !plan.slots().contains(m)) {
                return Err(tf("There is no reminder at {time}", &[("time", &reminders::format_time(*m))]));
            }
            Ok(set_times(plan.edited(&[], &remove), cx))
        })
        .arg(ArgSpec::required("times", ArgKind::String, tk("one or more times, like 08:00 13:30")))
        .example("jannah reminders remove 13:30"),
        CommandSpec::new("jannah reminders morning", tk("One reminder each morning"), |_, cx| Ok(set(vec![("reminders", reminders::MORNING.into())], cx))).example("jannah reminders morning"),
        CommandSpec::new("jannah reminders off", tk("Send no reminders"), |_, cx| Ok(set(vec![("reminders", reminders::OFF.into())], cx))).example("jannah reminders off"),
    ]
}

fn plan(cx: &App) -> Plan {
    settings(cx).reminders.clone()
}

fn minute(text: &str) -> Result<u16, String> {
    reminders::parse_time(text).ok_or_else(|| tf("\"{time}\" isn't a time like 08:00 or 21:30", &[("time", &text)]))
}

/// Times separated by spaces, commas or semicolons (at least one).
fn minutes(text: &str) -> Result<Vec<u16>, String> {
    let list = reminders::list_entries(text).map(minute).collect::<Result<Vec<_>, _>>()?;
    if list.is_empty() { Err(t("Give at least one time, like 08:00").to_string()) } else { Ok(list) }
}

/// Exact times from now on; none left is off.
fn set_times(times: Vec<String>, cx: &mut App) -> Value {
    let unread = settings(cx).unread_times.clone();
    set(exact(times, &unread), cx)
}

/// The settings for exact `times`. Entries of the list that couldn't be read
/// stay in it: only their writer knows what they were to be.
fn exact(times: Vec<String>, unread: &[String]) -> Vec<(&'static str, Toml)> {
    let mode = if times.is_empty() { reminders::OFF } else { reminders::TIMES };
    let list = times.into_iter().chain(unread.iter().cloned()).map(Toml::String).collect();
    vec![("reminders", mode.into()), ("reminder_times", Toml::Array(list))]
}

/// Writes Jannah's settings `keys` and answers with what they mean.
fn set(keys: Vec<(&'static str, Toml)>, cx: &mut App) -> Value {
    crate::state::update_config(cx, |c| write(c.plugins.settings.entry(ID.to_string()).or_default(), keys));
    if super::super::lifecycle::is_on(ID, cx) {
        let shared = model(cx);
        ensure_timer(&shared, cx);
    }
    status(cx)
}

/// Puts `keys` in Jannah's `table`. The switch `reminders` replaced follows
/// it where it is still written, so a version from before does as chosen.
fn write(table: &mut toml::Table, keys: Vec<(&'static str, Toml)>) {
    for (key, value) in keys {
        if key == "reminders"
            && let Some(older) = table.get_mut(OLDER_SWITCH)
        {
            *older = Toml::Boolean(value.as_str() == Some(reminders::MORNING));
        }
        table.insert(key.to_string(), value);
    }
}

fn local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).to_rfc3339_opts(SecondsFormat::Secs, false)
}

fn status(cx: &mut App) -> Value {
    let sent = super::super::lifecycle::is_on(ID, cx).then(|| model(cx).borrow().state.sent());
    let config = crate::state::config(cx).read(cx).snapshot();
    let text = |key, fallback| config.plugins.setting_str(ID, key).unwrap_or(fallback);
    let crowded = reminders::too_many(
        config.plugins.setting(ID, "reminder_count", reminders::DEFAULT_COUNT),
        text("reminder_start", reminders::DEFAULT_START),
        text("reminder_end", reminders::DEFAULT_END),
    );
    answer(&settings(cx), sent, crowded, Local::now())
}

/// What the reminders `s` asks for come to: `sent` is what already went out,
/// `None` while Jannah is off, and `crowded` whether a spread asks for more
/// than fit.
fn answer(s: &Settings, sent: Option<Sent>, crowded: bool, now: DateTime<Local>) -> Value {
    let plan = &s.reminders;
    let next = sent.and_then(|sent| if plan.due(&sent, &now) { Some(now.with_timezone(&Utc)) } else { plan.next(&sent, &now) });
    let window = match plan {
        Plan::Spread { start, end, .. } => Some((reminders::format_time(*start), reminders::format_time(*end))),
        _ => None,
    };
    let note = if sent.is_none() {
        Some(t("Jannah is off: no reminder comes until you turn it on"))
    } else {
        (crowded && window.is_some()).then(|| t(reminders::CROWDED))
    };
    let (start, end) = window.unzip();
    json!({
        "on": sent.is_some(),
        "reminders": plan.mode(),
        "count": plan.slots().len(),
        "start": start,
        "end": end,
        "times": plan.slots().iter().map(|m| reminders::format_time(*m)).collect::<Vec<_>>(),
        "not_times": s.unread_times,
        "note": note,
        "next": next.map(local),
        "next_in_minutes": next.map(|n| ((n - now.with_timezone(&Utc)).num_seconds() + SECS_PER_MIN - 1) / SECS_PER_MIN),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    fn resolved(toml: &str) -> Settings {
        let mut c = mandara_config::ShellConfig::default();
        c.plugins.settings.insert(ID.into(), toml::from_str(toml).unwrap());
        crate::plugins::settings_cache::ConfigSettings::resolve(&c, mandara_i18n::Lang::En, ())
    }

    fn nine() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 3, 9, 0, 0).unwrap()
    }

    #[test]
    fn a_plugin_that_is_off_names_no_next_time() {
        let s = resolved("reminders = \"times\"\nreminder_times = [\"10:00\"]");
        let on = answer(&s, Some(Sent::default()), false, nine());
        assert_eq!((&on["on"], &on["next_in_minutes"], &on["note"]), (&json!(true), &json!(60), &Value::Null));
        let off = answer(&s, None, false, nine());
        assert_eq!((&off["on"], &off["next"], &off["next_in_minutes"]), (&json!(false), &Value::Null, &Value::Null));
        assert!(off["note"].as_str().is_some_and(|n| n.contains("Jannah is off")));
        assert_eq!(off["times"], json!(["10:00"]), "what is set stays in view");
    }

    #[test]
    fn a_count_that_does_not_fit_is_said_so() {
        let s = resolved("reminders = \"spread\"\nreminder_count = 100\nreminder_start = \"08:00\"\nreminder_end = \"09:00\"");
        let got = answer(&s, Some(Sent::default()), true, nine());
        assert_eq!((&got["count"], &got["note"]), (&json!(61), &json!(reminders::CROWDED)));
        // Of no concern to exact times.
        let s = resolved("reminders = \"times\"\nreminder_times = [\"10:00\"]");
        assert_eq!(answer(&s, Some(Sent::default()), true, nine())["note"], Value::Null);
    }

    #[test]
    fn changing_a_time_keeps_what_could_not_be_read() {
        let s = resolved("reminders = \"times\"\nreminder_times = [\"08:00\", \"25:99\"]");
        let list = |keys: Vec<(&str, Toml)>| keys[1].1.clone();
        let added = exact(s.reminders.edited(&[600], &[]), &s.unread_times);
        assert_eq!(list(added), Toml::from(vec!["08:00", "10:00", "25:99"]));
        let none = exact(s.reminders.edited(&[], &[480]), &s.unread_times);
        assert_eq!(none[0].1, reminders::OFF.into());
        assert_eq!(list(none), Toml::from(vec!["25:99"]));
    }

    #[test]
    fn the_older_switch_follows_a_choice() {
        let write_mode = |toml: &str, mode: &str| {
            let mut table: toml::Table = toml::from_str(toml).unwrap();
            write(&mut table, vec![("reminders", mode.into())]);
            table.get(OLDER_SWITCH).and_then(Toml::as_bool)
        };
        // Off stays off, should an older Mandara read this.
        assert_eq!(write_mode("morning_reminder = true", reminders::OFF), Some(false));
        assert_eq!(write_mode("morning_reminder = true", reminders::SPREAD), Some(false));
        assert_eq!(write_mode("morning_reminder = false", reminders::MORNING), Some(true));
        assert_eq!(write_mode("", reminders::OFF), None, "never written anew");
    }

    #[test]
    fn times_are_listed_with_spaces_or_commas() {
        assert_eq!(minutes("08:00 13:30"), Ok(vec![480, 810]));
        assert_eq!(minutes("8:00,13:30, 21:00"), Ok(vec![480, 810, 1260]));
        assert_eq!(minutes("٠٨:٠٠، ١٣:٣٠"), Ok(vec![480, 810]));
        assert!(minutes("08:00 later").is_err_and(|e| e.contains("later")));
        assert!(minutes(" , ").is_err());
    }
}
