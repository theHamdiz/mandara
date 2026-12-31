//! `shell.read:<area>` and `shell.control:<area>` requests: a plugin runs
//! the shell's own commands and gets their JSON answers.
//!
//! [`shell_control`] decides which command belongs to which area and how
//! careful to be with it. The plugin's side checked that when it asked; it
//! is checked here again against the live grants and against the command the
//! shell really has under those words, so one nobody sorted yet never runs.
//!
//! * `run`: at once, at most [`PER_SECOND`] a second for one plugin (more
//!   wait their turn; the newest value of a dragged slider replaces the ones
//!   before it). Commands at [`Level::Ask`] first open the shell's own
//!   question ([`crate::plugin_question`]), one at a time for a plugin, and
//!   the grant is checked once more after the answer. While the screen is
//!   locked, nothing that needs a click runs.
//! * `subscribe`: the states the shell keeps anyway
//!   ([`shell_control::WATCHED`]), read again only when their source
//!   changed and sent only when they differ. Nothing polls.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::App;
use mandara_config::power::SessionEntryKind;
use mandara_plugins::PluginRegistry;
use mandara_plugins::extension::Capability;
use mandara_plugins::shell_control::{self, Level};
use mandara_plugins::wasm::Request;
use serde_json::Value;

use super::{EVENTS_DEBOUNCE, command_output, deliver, discovered, live_access, loaded};
use crate::hub::{Domains, hub};

/// Commands one plugin may run a second, and at once after a quiet second.
const PER_SECOND: f32 = 30.0;

struct Job {
    plugin: String,
    id: u64,
    capability: Capability,
    words: Vec<String>,
}

/// How many commands a plugin may run right now.
struct Allowance {
    left: f32,
    at: Instant,
}

#[derive(Default)]
struct Pace {
    plugins: HashMap<String, Allowance>,
    /// Commands over the allowance, oldest first. Each plugin has at most as
    /// many as it may have requests open.
    waiting: Vec<Job>,
    scheduled: bool,
}

impl Pace {
    /// Takes one command from `plugin`'s allowance, or says how long until
    /// there is one.
    fn take(&mut self, plugin: &str, now: Instant) -> Result<(), Duration> {
        // One that has been quiet for a second has all of it again.
        self.plugins.retain(|_, a| now.saturating_duration_since(a.at).as_secs_f32() * PER_SECOND + a.left < PER_SECOND);
        let allowance = self.plugins.entry(plugin.to_string()).or_insert(Allowance { left: PER_SECOND, at: now });
        allowance.left = (allowance.left + now.saturating_duration_since(allowance.at).as_secs_f32() * PER_SECOND).min(PER_SECOND);
        allowance.at = now;
        if allowance.left >= 1.0 {
            allowance.left -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f32((1.0 - allowance.left) / PER_SECOND))
        }
    }
}

struct Follower {
    plugin: String,
    id: u64,
    command: &'static str,
}

/// Who follows which state, what was sent last, and what wakes it.
#[derive(Default)]
struct Following {
    followers: Vec<Follower>,
    /// Per command: the source's revision and the value then.
    last: HashMap<&'static str, (u64, Value)>,
    observers: Option<(gpui::Subscription, gpui::Subscription)>,
    /// The config changed since the last look.
    config_changed: bool,
    pending: bool,
}

thread_local! {
    static PACE: RefCell<Pace> = RefCell::new(Pace::default());
    static FOLLOWING: RefCell<Following> = RefCell::new(Following::default());
    /// Plugins with a question open, and the request it is about.
    static ASKING: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

/// Whether the live grants allow `words` now: its level, and what the shell
/// says it does.
fn allowed(plugin: &str, capability: &Capability, words: &[String], cx: &App) -> Result<(Level, &'static str), String> {
    let access = live_access(plugin, cx).ok_or("the plugin isn't available")?;
    if let Some(why) = access.refuse(capability, "run") {
        return Err(why);
    }
    let (area, control) = match capability {
        Capability::ShellRead(area) => (*area, false),
        Capability::ShellControl(area) => (*area, true),
        other => return Err(format!("`{other}` doesn't run commands")),
    };
    let resolved = cx.global::<PluginRegistry>().commands.resolve(words)?;
    // The plugin's side made sure of the click; it can't be seen from here.
    let rule = shell_control::check(shell_control::rule_for(resolved.spec.path, &resolved.args.0), words, area, control, true)?;
    if rule.level.needs_click() && crate::lock::is_locked() {
        return Err("the screen is locked".into());
    }
    Ok((rule.level, resolved.spec.summary))
}

fn is_open(plugin: &str, id: u64) -> bool {
    loaded(plugin).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.is_open(id)))
}

pub(super) fn run(plugin: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    let words = match shell_control::words(&r.payload) {
        Ok(words) => words,
        Err(why) => return Some(Err(why)),
    };
    let (level, summary) = match allowed(plugin, &r.capability, &words, cx) {
        Ok(found) => found,
        Err(why) => return Some(Err(why)),
    };
    if r.operation == "subscribe" {
        return follow(plugin, r.id, &words, cx);
    }
    let job = Job { plugin: plugin.to_string(), id: r.id, capability: r.capability.clone(), words };
    if level == Level::Ask {
        return ask(job, summary, cx);
    }
    // First come, first served: nothing overtakes a command that waits.
    let queued = PACE.with_borrow_mut(|p| p.waiting.iter().any(|j| j.plugin == job.plugin) || p.take(plugin, Instant::now()).is_err());
    if queued {
        PACE.with_borrow_mut(|p| p.waiting.push(job));
        schedule(cx);
        return None;
    }
    execute(&job, level, cx)
}

fn execute(job: &Job, level: Level, cx: &mut App) -> Option<Result<Value, String>> {
    if level.needs_click() {
        tracing::info!(target: "mandara::plugin", "plugin `{}` runs `{}`", job.plugin, shell_control::shown(&job.words[..job.words.len().min(3)]));
    }
    let registry = cx.global::<PluginRegistry>().commands.clone();
    let output = registry.execute(&job.words, cx);
    command_output(&job.plugin, job.id, output, cx)
}

/// Wakes when the first waiting command may run.
fn schedule(cx: &mut App) {
    let wait = PACE.with_borrow_mut(|p| {
        if p.scheduled || p.waiting.is_empty() {
            return false;
        }
        p.scheduled = true;
        true
    });
    if !wait {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs_f32(1.0 / PER_SECOND)).await;
        cx.update(|cx| {
            PACE.with_borrow_mut(|p| p.scheduled = false);
            run_waiting(Instant::now(), cx);
            schedule(cx);
        });
    })
    .detach();
}

fn run_waiting(now: Instant, cx: &mut App) {
    let ready: Vec<Job> = PACE.with_borrow_mut(|p| {
        // Replaced by a newer value, cancelled, or its plugin went.
        let waiting: Vec<Job> = std::mem::take(&mut p.waiting).into_iter().filter(|j| is_open(&j.plugin, j.id)).collect();
        let (mut ready, mut held): (Vec<Job>, Vec<Job>) = (Vec::new(), Vec::new());
        for job in waiting {
            if held.iter().any(|h| h.plugin == job.plugin) || p.take(&job.plugin, now).is_err() {
                held.push(job);
            } else {
                ready.push(job);
            }
        }
        p.waiting = held;
        ready
    });
    for job in ready {
        // The grant may have gone while it waited.
        let result = match allowed(&job.plugin, &job.capability, &job.words, cx) {
            Ok((level, _)) => execute(&job, level, cx),
            Err(why) => Some(Err(why)),
        };
        if let Some(result) = result {
            deliver(&job.plugin, job.id, result, cx);
        }
    }
}

/// The session menu's own name for what a session command would do: one
/// command covers all of them, and "Restart" says more than its summary.
fn session_action(words: &[String]) -> Option<&'static str> {
    let [group, verb, kind, ..] = words else { return None };
    let kind = (group == "session" && matches!(verb.as_str(), "do" | "run")).then(|| SessionEntryKind::from_id(kind))??;
    (kind != SessionEntryKind::Custom).then(|| crate::powerctl::session_menu::kind_label(kind))
}

/// Opens the shell's question; the command runs only on a yes, and only if
/// it is still wanted and allowed then.
fn ask(job: Job, summary: &'static str, cx: &mut App) -> Option<Result<Value, String>> {
    let command = shell_control::shown(&job.words);
    if command.len() > shell_control::MAX_ASK_BYTES {
        return Some(Err(format!("a command the person is asked about has at most {} bytes", shell_control::MAX_ASK_BYTES)));
    }
    let free = ASKING.with_borrow_mut(|a| match a.entry(job.plugin.clone()) {
        std::collections::hash_map::Entry::Occupied(_) => false,
        std::collections::hash_map::Entry::Vacant(v) => {
            v.insert(job.id);
            true
        }
    });
    if !free {
        return Some(Err("the person is still being asked about this plugin's last request".into()));
    }
    // The name the person knows it by, in their language.
    let shown = cx.global::<PluginRegistry>().get(&job.plugin).map(|f| f.manifest.display_name()).or_else(|| discovered(&job.plugin).map(|d| d.name.clone()));
    let name = shell_control::plain(&shown.unwrap_or_else(|| job.plugin.clone()));
    let summary = session_action(&job.words).unwrap_or(summary);
    let answer = crate::plugin_question::ask(crate::plugin_question::Question { plugin: job.plugin.clone(), request: job.id, name, command, summary }, cx);
    cx.spawn(async move |cx| {
        // Closed without an answer is a no.
        let yes = answer.recv().await.unwrap_or(false);
        cx.update(|cx| {
            ASKING.with_borrow_mut(|a| {
                if a.get(&job.plugin) == Some(&job.id) {
                    a.remove(&job.plugin);
                }
            });
            if !is_open(&job.plugin, job.id) {
                return;
            }
            let result = match (yes, allowed(&job.plugin, &job.capability, &job.words, cx)) {
                (false, _) => Some(Err("the person said no".into())),
                (true, Ok((level, _))) => execute(&job, level, cx),
                (true, Err(why)) => Some(Err(why)),
            };
            if let Some(result) = result {
                deliver(&job.plugin, job.id, result, cx);
            }
        });
    })
    .detach();
    None
}

// ── Following a state ────────────────────────────────────────────────────

/// What changes a followed state: the hub's sources, and whether the config
/// does too.
fn sources(command: &str) -> (Domains, bool) {
    match command {
        "audio status" | "audio streams" => (Domains::AUDIO, false),
        "bluetooth status" => (Domains::BLUETOOTH, false),
        "media status" => (Domains::MEDIA, false),
        "network status" => (Domains::NETWORK, false),
        "notifications list" | "notifications status" => (Domains::NOTIFICATIONS, true),
        "privacy status" => (Domains::PRIVACY, false),
        "weather" => (Domains::WEATHER, true),
        "window active" | "window list" => (Domains::FOCUS.union(Domains::CLIENTS).union(Domains::TITLES), false),
        "workspace list" => (Domains::NAVIGATION.union(Domains::FOCUS).union(Domains::CLIENTS), false),
        // Settings: the bars, the dock, the theme, the wallpaper, night light.
        _ => (Domains::NONE, true),
    }
}

/// The state now (`None`: it can't be told at once).
fn state(command: &str, cx: &mut App) -> Result<Value, String> {
    let words: Vec<String> = command.split(' ').map(str::to_string).collect();
    let registry = cx.global::<PluginRegistry>().commands.clone();
    match registry.execute(&words, cx)? {
        mandara_plugins::Output::Value(value) => Ok(value),
        mandara_plugins::Output::Pending(_) => Err(format!("`{command}` can't be followed; `run` it instead")),
    }
}

fn follow(plugin: &str, id: u64, words: &[String], cx: &mut App) -> Option<Result<Value, String>> {
    let command = words.join(" ");
    let Some(command) = shell_control::WATCHED.iter().find(|w| **w == command).copied() else { return Some(Err(format!("`{command}` can't be followed"))) };
    let now = match state(command, cx) {
        Ok(now) => now,
        Err(why) => return Some(Err(why)),
    };
    let revision = hub(cx).read(cx).revision(sources(command).0);
    let watching = FOLLOWING.with_borrow_mut(|f| {
        f.followers.push(Follower { plugin: plugin.to_string(), id, command });
        f.last.insert(command, (revision, now.clone()));
        f.observers.is_some()
    });
    if !watching {
        let hub = cx.observe(&hub(cx), |_, cx| look_soon(false, cx));
        let config = cx.observe(&crate::state::config(cx), |_, cx| look_soon(true, cx));
        FOLLOWING.with_borrow_mut(|f| f.observers = Some((hub, config)));
    }
    // The first update is the state now.
    Some(Ok(now))
}

/// Something changed: look once, a little later, if anyone follows it.
fn look_soon(config: bool, cx: &mut App) {
    let due = {
        let hub = hub(cx).read(cx);
        FOLLOWING.with_borrow_mut(|f| {
            f.config_changed |= config;
            !f.pending && f.last.iter().any(|(command, (seen, _))| changed(command, *seen, f.config_changed, hub))
        })
    };
    if !due {
        return;
    }
    FOLLOWING.with_borrow_mut(|f| f.pending = true);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(EVENTS_DEBOUNCE).await;
        cx.update(look);
    })
    .detach();
}

fn changed(command: &str, seen: u64, config_changed: bool, hub: &crate::hub::Hub) -> bool {
    let (domains, config) = sources(command);
    (config && config_changed) || (!domains.is_empty() && hub.revision(domains) != seen)
}

/// Sends each followed state that differs from what was sent last.
fn look(cx: &mut App) {
    let due: Vec<(&'static str, u64)> = {
        let hub = hub(cx).read(cx);
        FOLLOWING.with_borrow_mut(|f| {
            f.pending = false;
            let config = std::mem::take(&mut f.config_changed);
            f.last.iter().filter(|(command, (seen, _))| changed(command, *seen, config, hub)).map(|(command, _)| (*command, hub.revision(sources(command).0))).collect()
        })
    };
    for (command, revision) in due {
        let Ok(now) = state(command, cx) else { continue };
        let followers: Vec<(String, u64)> = FOLLOWING.with_borrow_mut(|f| {
            // Everyone may have left meanwhile.
            let Some(last) = f.last.get_mut(command) else { return Vec::new() };
            last.0 = revision;
            if last.1 == now {
                return Vec::new();
            }
            last.1.clone_from(&now);
            f.followers.iter().filter(|x| x.command == command).map(|x| (x.plugin.clone(), x.id)).collect()
        });
        for (plugin, id) in followers {
            deliver(&plugin, id, Ok(now.clone()), cx);
        }
    }
}

/// Requests of `plugin` ended (`None`: all of them, it unloaded).
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>, cx: &mut App) {
    let gone = |id: u64| ids.is_none_or(|ids| ids.contains(&id));
    PACE.with_borrow_mut(|p| p.waiting.retain(|j| j.plugin != plugin || !gone(j.id)));
    let asked = ASKING.with_borrow_mut(|a| if a.get(plugin).is_some_and(|id| gone(*id)) { a.remove(plugin) } else { None });
    if let Some(request) = asked {
        crate::plugin_question::withdraw(plugin, request, cx);
    }
    FOLLOWING.with_borrow_mut(|f| {
        f.followers.retain(|x| x.plugin != plugin || !gone(x.id));
        let followers = &f.followers;
        f.last.retain(|command, _| followers.iter().any(|x| x.command == *command));
        if f.followers.is_empty() {
            f.observers = None;
            f.config_changed = false;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_question_names_the_action() {
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(session_action(&words("session do reboot confirm")), Some("Restart"));
        assert_eq!(session_action(&words("session run shutdown")), Some("Shut down"));
        // What a custom entry runs isn't in its name.
        for line in ["session do custom", "session do nap", "session status", "apps uninstall reboot"] {
            assert_eq!(session_action(&words(line)), None, "{line}");
        }
    }

    /// Every command the shell has is in the table that says what plugins
    /// may do with it, and the table names nothing else.
    #[test]
    fn every_command_is_sorted_for_plugins() {
        let mut registry = PluginRegistry::default();
        crate::plugins::register_builtin(&mut registry);
        let specs: Vec<_> = registry.commands.all().iter().map(|c| (c.path, c.args.clone())).collect();
        let unsorted: Vec<&str> = specs.iter().filter(|(path, _)| shell_control::rule_for(path, &[]).is_none()).map(|(path, _)| *path).collect();
        assert!(unsorted.is_empty(), "add these to `TABLE` in mandara-plugins/src/shell_control.rs, each with the area and level it deserves: {unsorted:#?}");
        // A longer line is about one of the command's own choices, and is
        // stricter than the command only where that is meant.
        let stricter = ["lock --demo", "lock --stop-demo", "switcher bind"];
        for (area, level, lines) in shell_control::TABLE {
            for line in *lines {
                if specs.iter().any(|(path, _)| path == line) {
                    continue;
                }
                let (path, args) = specs
                    .iter()
                    .filter(|(path, _)| line.strip_prefix(path).is_some_and(|rest| rest.starts_with(' ')))
                    .max_by_key(|(path, _)| path.len())
                    .unwrap_or_else(|| panic!("`{line}` isn't a command"));
                let choice = line[path.len()..].trim();
                assert!(args.first().is_some_and(|a| a.choices.contains(&choice)), "`{path}` has no choice `{choice}`");
                let whole = shell_control::rule_for(path, &[]).unwrap();
                assert_eq!(whole.area, *area, "{line}");
                assert!(*level < whole.level || stricter.contains(line), "`{line}` is stricter than `{path}`");
            }
        }
    }

    /// What plugins could always do with `commands` never needs more care
    /// than a click there: the old list stays the harmless part.
    #[test]
    fn the_interface_commands_are_the_harmless_ones() {
        for path in mandara_plugins::wasm::PLUGIN_COMMANDS {
            let rule = shell_control::rule_for(path, &[]).unwrap_or_else(|| panic!("{path}"));
            assert!(!matches!(rule.level, Level::Ask | Level::Never), "{path}");
        }
    }

    #[test]
    fn every_area_has_an_icon() {
        for area in shell_control::Area::ALL {
            assert!(crate::icons::ICON_NAMES.contains(&area.icon()), "{area:?}");
        }
    }

    #[test]
    fn every_followed_state_has_a_source() {
        for command in shell_control::WATCHED {
            let (domains, config) = sources(command);
            assert!(config || !domains.is_empty(), "{command}");
        }
    }

    #[test]
    fn a_burst_waits_its_turn_and_a_pause_gives_it_back() {
        let t0 = Instant::now();
        let mut pace = Pace::default();
        for _ in 0..PER_SECOND as usize {
            assert_eq!(pace.take("p", t0), Ok(()));
        }
        let wait = pace.take("p", t0).unwrap_err();
        assert!(wait <= Duration::from_secs_f32(1.0 / PER_SECOND) + Duration::from_millis(1), "{wait:?}");
        assert_eq!(pace.take("q", t0), Ok(()), "another plugin has its own");
        assert_eq!(pace.take("p", t0 + wait + Duration::from_millis(1)), Ok(()));
        let later = t0 + Duration::from_secs(3);
        assert_eq!(pace.take("q", later), Ok(()));
        assert_eq!(pace.plugins.len(), 1, "quiet ones are forgotten");
    }

    /// A plugin nobody knows, or without the grant, runs nothing.
    #[test]
    fn nothing_runs_without_a_live_grant() {
        crate::test_app::run(&[|cx| {
            let mut registry = PluginRegistry::default();
            crate::osd::register(&mut registry);
            cx.set_global(registry);
            let words = ["osd", "kinds"].map(String::from);
            let e = allowed("stranger", &Capability::ShellRead(shell_control::Area::Layout), &words, cx).unwrap_err();
            assert!(e.contains("available"), "{e}");
        }]);
    }
}
