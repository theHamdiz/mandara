//! What makes the launcher's first result the right one: it remembers what
//! was chosen for what was typed, reads initials, and forgives a slip of
//! the finger or the other keyboard layout.

use mandara_config::ShellConfig;

use super::{DesktopApp, Item, LOOSE, UsageSnapshot, rank_with, tier};
use crate::launcher_ext::{self, LEARNED_PREFIX};

/// The longest text a choice is remembered for; longer ones are not typed
/// twice.
const TYPED_MAX: usize = 24;
/// Between what was typed and what was chosen.
const CHOSE: char = '\u{1f}';

/// `q` as choices are remembered under it; empty when they aren't.
pub(super) fn typed(q: &str) -> String {
    let q = q.trim().to_lowercase();
    if q.chars().count() > TYPED_MAX { String::new() } else { q }
}

pub(super) fn learned_key(typed: &str, usage: &str) -> String {
    format!("{LEARNED_PREFIX}{typed}{CHOSE}{usage}")
}

/// Remembers that `usage` was chosen for `q`.
pub(super) fn learn(q: &str, usage: &str, cfg: &ShellConfig) {
    let typed = typed(q);
    if !typed.is_empty() && !usage.is_empty() && cfg.launcher.usage.sort {
        launcher_ext::record_use(&learned_key(&typed, usage), cfg);
    }
}

/// Whether `q` is how the words of `name` (lowercase) begin: `vsc` for
/// "visual studio code".
pub(super) fn initials(name: &str, q: &str) -> bool {
    let mut heads = name.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next());
    q.chars().count() >= 2 && q.chars().all(|c| heads.next() == Some(c))
}

/// The fewest letters a slip is forgiven in, and from how many on two are.
const SLIP_FROM: usize = 4;
const TWO_FROM: usize = 8;
/// Apps offered for a mistyped name.
const FORGIVEN: usize = 3;

/// When nothing found is really called `q`, puts first the apps it was
/// meant for: typed in the other keyboard layout, or with a slip.
pub(super) fn forgive(found: &mut Vec<Item>, apps: &[DesktopApp], q: &str, usage: &UsageSnapshot) {
    let q = q.trim().to_lowercase();
    if q.chars().count() < 2 || q.contains(char::is_whitespace) || found.iter().any(|i| tier(i, &q) < LOOSE) {
        return;
    }
    let meant: Vec<Item> = match other_layout(&q) {
        Some(other) => {
            let hits = apps.iter().cloned().map(Item::App).filter(|i| tier(i, &other) < LOOSE - 1).collect();
            rank_with(hits, &other, usage)
        }
        None => Vec::new(),
    };
    let mut meant = if meant.is_empty() { slips(apps, &q, usage) } else { meant };
    // What was chosen for these very letters before comes first.
    let typed = typed(&q);
    if !typed.is_empty() {
        meant.sort_by_cached_key(|i| std::cmp::Reverse(usage.frecency(&learned_key(&typed, &super::usage_key(i)))));
    }
    let ids: Vec<String> = meant.iter().take(FORGIVEN).map(super::usage_key).collect();
    found.retain(|i| !ids.contains(&super::usage_key(i)));
    found.splice(0..0, meant.into_iter().take(FORGIVEN));
}

/// Apps with a word in their name a slip or two away from `q`.
fn slips(apps: &[DesktopApp], q: &str, usage: &UsageSnapshot) -> Vec<Item> {
    let n = q.chars().count();
    if n < SLIP_FROM || !q.chars().all(char::is_alphabetic) {
        return Vec::new();
    }
    let most = if n >= TWO_FROM { 2 } else { 1 };
    let q: Vec<char> = q.chars().collect();
    let mut close: Vec<(usize, std::cmp::Reverse<i64>, Item)> = apps
        .iter()
        .filter_map(|app| {
            let name = app.name.to_lowercase();
            let off = name.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count().abs_diff(n) <= most).map(|w| distance(&q, &w.chars().collect::<Vec<_>>())).min()?;
            let item = Item::App(app.clone());
            (off <= most).then(|| (off, std::cmp::Reverse(usage.frecency(&super::usage_key(&item))), item))
        })
        .collect();
    close.sort_by_key(|(off, used, _)| (*off, *used));
    close.into_iter().map(|(_, _, item)| item).collect()
}

/// Letters to change, add, leave out or swap with their neighbour to turn
/// `a` into `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            row[j] = change.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

/// The letters of a Latin keyboard and what the same keys write in Arabic.
const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvnm,./";
const ARABIC: &str = "ضصثقفغعهخحجدشسيبلاتنمكطئءؤرىةوزظ";

/// `q` as the same keys write it in the other layout; nothing when it holds
/// what neither has.
fn other_layout(q: &str) -> Option<String> {
    let (from, to) = if q.chars().any(|c| ARABIC.contains(c)) { (ARABIC, LATIN) } else { (LATIN, ARABIC) };
    // `b` writes two letters in Arabic.
    let q = if from == ARABIC { q.replace("لا", "b") } else { q.to_string() };
    let other: Option<String> = q
        .chars()
        .map(|c| match from.chars().position(|k| k == c) {
            Some(at) => to.chars().nth(at).map(String::from),
            None if c == 'b' => Some(if from == ARABIC { "b" } else { "لا" }.to_string()),
            None => c.is_ascii_digit().then(|| c.to_string()),
        })
        .collect();
    other
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> DesktopApp {
        DesktopApp { id: name.to_lowercase().replace(' ', "-"), name: name.into(), ..Default::default() }
    }

    fn names(found: &[Item]) -> Vec<&str> {
        found.iter().map(|i| if let Item::App(a) = i { a.name.as_str() } else { "" }).collect()
    }

    fn forgiven(q: &str, apps: &[DesktopApp]) -> Vec<String> {
        let mut found = Vec::new();
        forgive(&mut found, apps, q, &UsageSnapshot::default());
        names(&found).into_iter().map(String::from).collect()
    }

    #[test]
    fn a_choice_comes_first_the_next_time() {
        let all = || vec![Item::App(app("Files")), Item::App(app("Firefox")), Item::App(app("File Roller"))];
        let usage = UsageSnapshot([(learned_key("fi", "app:firefox"), 5), ("app:files".to_string(), 900)].into());
        assert_eq!(names(&rank_with(all(), "fi", &usage))[0], "Firefox");
        assert_eq!(names(&rank_with(all(), "fil", &usage))[0], "Files", "only for what was typed then");
        assert!(typed("a sentence nobody will type a second time").is_empty());
    }

    #[test]
    fn initials_find_an_app() {
        assert!(initials("visual studio code", "vsc") && initials("libreoffice-writer", "lw"));
        assert!(!initials("files", "f") && !initials("visual studio code", "vc") && !initials("code", "co"));
        let found = vec![Item::App(app("Devise Scan")), Item::App(app("Visual Studio Code"))];
        assert_eq!(names(&rank_with(found, "vsc", &UsageSnapshot::default()))[0], "Visual Studio Code");
    }

    #[test]
    fn slips_and_the_other_layout_are_forgiven() {
        let apps = [app("Firefox"), app("Thunderbird"), app("Files"), app("ملفات")];
        assert_eq!(forgiven("fierfox", &apps), ["Firefox"]);
        assert_eq!(forgiven("firefix", &apps), ["Firefox"]);
        assert_eq!(forgiven("tunderbrid", &apps), ["Thunderbird"]);
        assert_eq!(forgiven("بهقثبخء", &apps), ["Firefox"], "typed with the Arabic layout on");
        assert_eq!(forgiven("lgthj", &apps), ["ملفات"]);
        assert!(forgiven("qqqq", &apps).is_empty() && forgiven("fxx", &apps).is_empty());
    }

    #[test]
    fn what_was_found_by_name_stays() {
        let mut found = vec![Item::App(app("Filex"))];
        forgive(&mut found, &[app("Files")], "filex", &UsageSnapshot::default());
        assert_eq!(names(&found), ["Filex"]);
    }
}
