//! Workflows: a launcher skill with steps of every kind, run one after
//! another. A step that fails ends it, and says so.

use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, ClipboardItem, Task};
use mandara_config::Skill;
use mandara_config::routine::{StepKind, Values, WORKFLOW_MAX, pause, time};
use mandara_services::hooks::ENV_PREFIX;
use mandara_i18n::{t, tf};

use super::{launcher_closed, notify, reply_text, starts_with_line, summarize, url_encode, words};
use crate::state::config;

/// How long a `run:` step is waited for.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// What a workflow may not start: itself, or another that starts it.
const NOT_FROM_HERE: [&str; 3] = ["launcher workflow run", "launcher run", "hooks run"];
/// `launcher workflow run --within=4s …`: when it has to be done (a hook
/// has a time limit).
pub const WITHIN: &str = "--within=";
/// `--with=MANDARA_EVENT=locked`: a variable its shell lines read.
pub const VAR: &str = "--with=";
/// `--place=2`: the second of them, whatever it is called.
pub const PLACE: &str = "--place=";

/// How a workflow is started.
struct Terms {
    /// The person chose it just now.
    gesture: bool,
    within: Duration,
    /// Variables for its shell lines, as they are written in front of them.
    vars: String,
}

/// The words a step's command line becomes: cut first and filled after, so
/// a value with spaces stays one argument.
fn command_words(text: &str, values: &Values) -> Vec<String> {
    words(text).iter().map(|w| values.fill(w, str::to_string)).filter(|w| !w.is_empty()).collect()
}

/// A step's shell line, its values as variables.
fn shell_text(text: &str, values: &Values) -> Result<String, String> {
    let [query, clipboard, result] = mandara_config::routine::PLACEHOLDERS;
    mandara_services::shell_line::filled(text, &[(query, &values.query), (clipboard, &values.clipboard), (result, &values.result)])
}

/// What `skill` would do, a step to a part (`--dry-run`).
pub(super) fn told(skill: &Skill, query: &str) -> String {
    let values = Values { query: query.to_string(), clipboard: "{clipboard}".into(), result: "{result}".into() };
    let steps: Vec<String> = skill
        .steps
        .iter()
        .map(|step| {
            let (kind, text) = StepKind::of(step);
            match kind {
                StepKind::Mandara => command_words(text, &values).join(" "),
                StepKind::Exec | StepKind::Run => kind.step(&shell_text(text, &values).unwrap_or_else(|why| why)),
                StepKind::Url => kind.step(&values.fill(text, url_encode)),
                _ => kind.step(&values.fill(text, str::to_string)),
            }
        })
        .collect();
    format!("workflow: {}", steps.join(" ; "))
}

/// Runs `skill` once the launcher is out of the way, and says so when a step
/// fails. `gesture`: the person chose it just now.
pub(super) fn run(skill: Skill, query: String, gesture: bool, cx: &mut App) {
    started(skill, query, Terms { gesture, within: WORKFLOW_MAX, vars: String::new() }, cx).detach();
}

/// [`run`] on `terms`; how it ended.
fn started(skill: Skill, query: String, terms: Terms, cx: &mut App) -> Task<Result<(), String>> {
    // Read while the launcher still has the keyboard: a window without it
    // may not see the clipboard. What was copied last stands in for it.
    let clipboard = if skill.uses("{clipboard}") { copied(cx) } else { String::new() };
    let values = Values { query, clipboard, result: String::new() };
    let (until, over) = (Instant::now() + terms.within, cx.background_executor().timer(terms.within));
    cx.spawn(async move |cx| {
        let steps = async {
            launcher_closed(cx).await;
            follow(&skill, values, &terms, until, cx).await.map_err(|(step, why)| (Some(step), why))
        };
        // What is dropped halfway starts no further step.
        let ended = super::within(steps, over).await.unwrap_or_else(|| Err((None, too_long())));
        ended.map_err(|(step, why)| {
            let name = mandara_i18n::tr(&skill.name);
            let title = match step {
                Some(step) => tf("“{name}” stopped at step {n}", &[("name", &name), ("n", &(step + 1))]),
                None => name,
            };
            cx.update(|cx| notify(title.clone(), why.clone(), cx));
            format!("{title}: {why}")
        })
    })
}

fn too_long() -> String {
    t("It took too long and was stopped").into()
}

fn copied(cx: &App) -> String {
    use mandara_services::clipboard::ClipContent;
    cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_else(|| {
        let clips = crate::hub::hub(cx).read(cx).clipboard.entries.clone();
        match clips.first().map(|c| &c.content) {
            Some(ClipContent::Text { text }) => text.clone(),
            _ => String::new(),
        }
    })
}

/// Every step in order; where it stopped and why, when one fails.
async fn follow(skill: &Skill, mut values: Values, terms: &Terms, until: Instant, cx: &mut AsyncApp) -> Result<(), (usize, String)> {
    // Skills could start a launcher result before they had steps of every
    // kind, and still can.
    let barred = if skill.is_plain() { &NOT_FROM_HERE[..1] } else { &NOT_FROM_HERE[..] };
    let gesture = terms.gesture;
    let shell_line = |text: &str, values: &Values| shell_text(text, values).map(|line| format!("{}{line}", terms.vars));
    for (i, step) in skill.steps.iter().enumerate() {
        // (A pause can end together with the time there is.)
        if Instant::now() >= until {
            return Err((i, too_long()));
        }
        let (kind, text) = StepKind::of(step);
        let done = match kind {
            StepKind::Mandara => command(command_words(text, &values), barred, gesture, cx).await.map(|said| values.result = said),
            StepKind::Url => address(values.fill(text, url_encode), cx).await,
            StepKind::Open => {
                let what = values.fill(text, str::to_string);
                open(what.trim().to_string(), cx).await
            }
            StepKind::Exec => shell_line(text, &values).and_then(|line| super::start_shell(&line)),
            StepKind::Run => match shell_line(text, &values) {
                Ok(line) => {
                    let limit = RUN_LIMIT.min(until.saturating_duration_since(Instant::now()));
                    // A thread of its own: it may block for as long as the
                    // command runs, and the shared workers must not.
                    mandara_services::runtime::unblock(move || mandara_services::shell_line::output(&line, limit)).await.map(|said| values.result = said)
                }
                Err(why) => Err(why),
            },
            StepKind::Copy => {
                let text = values.fill(text, str::to_string);
                values.clipboard.clone_from(&text);
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
                Ok(())
            }
            StepKind::Notify => {
                let (title, body) = (mandara_i18n::tr(&skill.name), values.fill(text, str::to_string));
                cx.update(|cx| notify(title, body, cx));
                Ok(())
            }
            StepKind::Wait => {
                let text = values.fill(text, str::to_string);
                match pause(&text) {
                    Some(time) => {
                        cx.background_executor().timer(time).await;
                        Ok(())
                    }
                    None => Err(tf("“{text}” isn't a pause like 2s or 500ms", &[("text", &text)])),
                }
            }
        };
        done.map_err(|why| (i, why))?;
    }
    Ok(())
}

/// Runs a Mandara command line and returns what it said.
async fn command(line: Vec<String>, barred: &[&str], gesture: bool, cx: &mut AsyncApp) -> Result<String, String> {
    if line.is_empty() {
        return Ok(String::new());
    }
    if barred.iter().any(|l| starts_with_line(&line, l)) {
        return Err(t("A workflow can't start another one").into());
    }
    let output = cx.update(|cx| super::run_line(&line, gesture, cx))?;
    match output {
        mandara_plugins::Output::Value(value) => Ok(summarize(&value)),
        mandara_plugins::Output::Pending(rx) => rx.recv().await.map_err(|_| t("The service did not reply").to_string())?.map(reply_text),
    }
}

async fn address(url: String, cx: &AsyncApp) -> Result<(), String> {
    cx.background_executor().spawn(async move { mandara_services::session::open_uri(&url).map_err(|e| e.to_string()) }).await
}

/// Opens an app by its desktop id or its name, else a file or a folder.
async fn open(what: String, cx: &mut AsyncApp) -> Result<(), String> {
    enum Found {
        App(Box<crate::apps::App>),
        Path(std::path::PathBuf),
    }
    // Both read the disk.
    let found = cx
        .background_executor()
        .spawn(async move {
            let named = |a: &crate::apps::App| a.id.eq_ignore_ascii_case(what.strip_suffix(".desktop").unwrap_or(&what)) || a.name.eq_ignore_ascii_case(&what);
            if !what.contains('/')
                && let Some(app) = crate::apps::discover().into_iter().find(named)
            {
                return Ok(Found::App(Box::new(app)));
            }
            let path = mandara_config::paths::expand_tilde(&what);
            if path.is_absolute() && path.exists() { Ok(Found::Path(path)) } else { Err(tf("There is no app, file or folder called “{name}”", &[("name", &what)])) }
        })
        .await?;
    match found {
        Found::App(app) => cx.update(|cx| super::open_app(&app, false, cx)),
        Found::Path(path) => {
            let (file_manager, options) = cx.update(|cx| {
                let cfg = config(cx).read(cx).get();
                (cfg.apps.file_manager.clone(), cfg.launch_options())
            });
            cx.background_executor().spawn(async move { crate::opener::open_now(&path, &file_manager, &options) }).await
        }
    }
}

/// The workflow called `name`: by its name, else by its keyword or its name
/// with dashes.
fn named<'a>(skills: &'a [Skill], name: &str) -> Option<&'a Skill> {
    let name = name.trim();
    let by_name = |s: &&Skill| !name.is_empty() && s.name.eq_ignore_ascii_case(name);
    skills.iter().find(by_name).or_else(|| skills.iter().find(|s| s.called() == name.to_lowercase() || (!s.name.is_empty() && mandara_i18n::tr(&s.name) == name)))
}

/// What stands before the name in `launcher workflow run`: its terms, and
/// its place in the list where that is given instead of a name.
fn options(mut words: &[String]) -> Result<(Terms, Option<usize>, &[String]), String> {
    let mut terms = Terms { gesture: false, within: WORKFLOW_MAX, vars: String::new() };
    while let Some((first, rest)) = words.split_first() {
        if let Some(text) = first.strip_prefix(WITHIN) {
            // (A hook's own time stands first, and no longer one replaces it.)
            terms.within = time(text).ok_or_else(|| tf("“{text}” isn't a pause like 2s or 500ms", &[("text", &text)]))?.min(terms.within);
        } else if let Some((name, value)) = first.strip_prefix(VAR).and_then(|var| var.split_once('=')) {
            // Only what Mandara tells of an event: nothing that changes how
            // programs run.
            if name.starts_with(ENV_PREFIX) && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
                terms.vars += &mandara_services::shell_line::exported([(name, value)]);
            }
        } else if let Some(place) = first.strip_prefix(PLACE).and_then(|n| n.parse().ok()) {
            return Ok((terms, Some(place), rest));
        } else {
            break;
        }
        words = rest;
    }
    Ok((terms, None, words))
}

/// `launcher workflow run [--within=4s] <name> [words…]`: answers once its
/// last step is done, or with why it stopped.
pub fn run_named(words: &[String], cx: &mut App) -> Result<mandara_plugins::Output, String> {
    let (terms, place, words) = options(words)?;
    let skills = &config(cx).read(cx).get().launcher.skills;
    let (name, found, rest) = match (place, words.split_first()) {
        (Some(place), _) => (place.to_string(), place.checked_sub(1).and_then(|i| skills.get(i)), words),
        (None, Some((name, rest))) => (name.clone(), named(skills, name), rest),
        (None, None) => (String::new(), None, words),
    };
    let query = rest.join(" ");
    let skill = found.cloned().ok_or_else(|| tf("No workflow is called “{name}”", &[("name", &name)]))?;
    if query.trim().is_empty() && skill.uses("{query}") {
        return Err(t("This workflow needs words after its name").into());
    }
    let done = serde_json::json!({ "finished": skill.name, "steps": skill.steps.len() }).to_string();
    let steps = started(skill, query, terms, cx);
    let (tell, rx) = async_channel::bounded(1);
    cx.background_executor()
        .spawn(async move {
            let _ = tell.send(steps.await.map(|()| done)).await;
        })
        .detach();
    Ok(rx.into())
}

/// `launcher workflow list`. What the steps say stays out of it: they can
/// hold words that are nobody else's.
pub fn listed(cx: &App) -> serde_json::Value {
    told_of(&config(cx).read(cx).get().launcher.skills)
}

fn told_of(skills: &[Skill]) -> serde_json::Value {
    let kind = |step: &String| StepKind::of(step).0.prefix().trim_end_matches(':');
    skills
        .iter()
        .map(|s| serde_json::json!({ "name": s.name, "keyword": s.keyword, "description": s.description, "steps": s.steps.iter().map(kind).collect::<Vec<_>>(), "needs_words": s.uses("{query}") }))
        .collect()
}

/// What choosing `skill` does, with the words typed for it.
pub(super) fn planned(skill: &Skill, query: &str) -> super::Effect {
    if query.trim().is_empty() && skill.uses("{query}") {
        return super::Effect::Prompt(match skill.keyword.trim() {
            "" => format!("/{} ", skill.called()),
            keyword => format!("{keyword} "),
        });
    }
    // Several commands are followed, so that one which fails is the last.
    if skill.is_plain() && skill.steps.len() <= 1 {
        return super::Effect::Commands(skill.steps.iter().map(|s| words(StepKind::of(s).1)).filter(|w| !w.is_empty()).collect());
    }
    super::Effect::Workflow(Box::new(skill.clone()), query.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{describe, plan};
    use super::*;

    fn skill(keyword: &str, steps: &[&str]) -> Skill {
        Skill { name: "Look up".into(), keyword: keyword.into(), steps: steps.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn values_reach_a_shell_quoted_and_a_command_as_one_word() {
        let v = Values { query: "it's; rm -rf ~".into(), ..Default::default() };
        assert_eq!(shell_text("echo {query} | wc", &v).unwrap(), "mandara_query='it'\\''s; rm -rf ~'; echo \"${mandara_query}\" | wc");
        assert_eq!(command_words("notes add {query}", &v), ["notes", "add", "it's; rm -rf ~"]);
        assert_eq!(command_words("notes add {result}", &v), ["notes", "add"]);
    }

    #[test]
    fn a_workflow_waits_for_the_words_it_needs() {
        let s = skill("lu", &["url:https://a.b/?q={query}", "copy:{query}"]);
        assert_eq!(describe(&planned(&s, " ")), "prompt: lu ");
        assert_eq!(describe(&planned(&s, "a b")), "workflow: url:https://a.b/?q=a%20b ; copy:a b");
        assert_eq!(describe(&planned(&skill("", &["notes add {query}"]), "")), "prompt: /look-up ");
        assert_eq!(describe(&planned(&skill("", &["theme mode dark", "lock"]), "")), "workflow: theme mode dark ; lock");
    }

    #[test]
    fn workflows_are_found_by_name_and_keyword() {
        let all = [skill("lu", &[]), Skill { name: "Wind down".into(), ..Default::default() }];
        assert!(named(&all, "LU").is_some() && named(&all, "look up").is_some() && named(&all, "wind-down").is_some());
        assert!(named(&all, "wind").is_none() && named(&all, "").is_none());
        let odd = [Skill { name: "#2".into(), ..Default::default() }, skill("lu", &[])];
        assert_eq!(named(&odd, "#2").map(|s| s.name.as_str()), Some("#2"));
        // A name comes before another's keyword.
        let both = [skill("report", &[]), Skill { name: "Report".into(), ..Default::default() }];
        assert_eq!(named(&both, "report").map(|s| s.name.as_str()), Some("Report"));
    }

    #[test]
    fn the_terms_of_a_workflow_stand_before_its_name() {
        let line = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let words = line("--with=MANDARA_EVENT=it's --with=LD_PRELOAD=x --with=MANDARA_a;b=x --within=900000ms focus --within=2s");
        let (terms, place, rest) = options(&words).unwrap();
        assert_eq!((terms.within, place, rest), (Duration::from_secs(900), None, &words[4..]));
        assert_eq!(terms.vars, "export MANDARA_EVENT='it'\\''s'; ");
        let words = line("--place=2 some words");
        let (terms, place, rest) = options(&words).unwrap();
        assert_eq!((terms.within, place, rest), (WORKFLOW_MAX, Some(2), &words[1..]));
        assert!(options(&line("--within=9h x")).is_err());
        assert_eq!(options(&line("--within=3s --within=1m x")).unwrap().0.within, Duration::from_secs(3));
        assert_eq!(options(&line("--within=900m x")).unwrap().0.within, WORKFLOW_MAX);
    }

    #[test]
    fn a_list_of_workflows_keeps_what_their_steps_say() {
        let listed = told_of(&[skill("lu", &["copy:my own words {query}", "theme mode dark"])]);
        assert_eq!(listed[0]["steps"], serde_json::json!(["copy", "mandara"]));
        assert_eq!(listed[0]["needs_words"], true);
        assert!(!listed.to_string().contains("my own words"));
    }

    #[test]
    fn what_reads_an_item_is_what_it_runs() {
        let s = skill("", &["copy:hello"]);
        let item = super::super::entry("Look up", "", "grid", "Skill", "", super::super::Run::Skill { skill: s, query: String::new() });
        assert_eq!(describe(&plan(&item, "look")), "workflow: copy:hello");
    }
}
