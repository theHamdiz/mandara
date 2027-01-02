//! Workflows: a launcher skill with steps of every kind, run one after
//! another. A step that fails ends it, and says so.

use std::time::Duration;

use gpui::{App, AsyncApp, ClipboardItem};
use mandara_config::Skill;
use mandara_config::routine::{StepKind, Values, pause};
use mandara_i18n::{t, tf};

use super::{after_launcher_closed, execute, notify, reply_text, shell_quote, starts_with_line, summarize, url_encode, words};
use crate::state::config;

/// How long a `run:` step is waited for.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// What a workflow may not start: itself, or another that starts it.
const NOT_FROM_HERE: [&str; 3] = ["launcher workflow run", "launcher run", "hooks run"];

/// The words a step's command line becomes: cut first and filled after, so
/// a value with spaces stays one argument.
fn command_words(text: &str, values: &Values) -> Vec<String> {
    words(text).iter().map(|w| values.fill(w, str::to_string)).filter(|w| !w.is_empty()).collect()
}

/// A shell line with its values quoted; a template that already quotes a
/// placeholder gets one quoting.
fn shell_text(text: &str, values: &Values) -> String {
    let mut line = text.to_string();
    for name in mandara_config::routine::PLACEHOLDERS {
        line = line.replace(&format!("'{name}'"), name).replace(&format!("\"{name}\""), name);
    }
    values.fill(&line, shell_quote)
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
                StepKind::Exec | StepKind::Run => kind.step(&shell_text(text, &values)),
                StepKind::Url => kind.step(&values.fill(text, url_encode)),
                _ => kind.step(&values.fill(text, str::to_string)),
            }
        })
        .collect();
    format!("workflow: {}", steps.join(" ; "))
}

/// Runs `skill` once the launcher is out of the way. `gesture`: the person
/// chose it just now.
pub(super) fn run(skill: Skill, query: String, gesture: bool, cx: &mut App) {
    // Read while the launcher still has the keyboard: a window without it
    // may not see the clipboard. What was copied last stands in for it.
    let clipboard = if skill.uses("{clipboard}") { copied(cx) } else { String::new() };
    let values = Values { query, clipboard, result: String::new() };
    after_launcher_closed(cx, move |cx| {
        cx.spawn(async move |cx| {
            if let Err((step, why)) = follow(&skill, values, gesture, cx).await {
                cx.update(|cx| notify(tf("“{name}” stopped at step {n}", &[("name", &mandara_i18n::tr(&skill.name)), ("n", &(step + 1))]), why, cx));
            }
        })
        .detach();
    });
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
async fn follow(skill: &Skill, mut values: Values, gesture: bool, cx: &mut AsyncApp) -> Result<(), (usize, String)> {
    for (i, step) in skill.steps.iter().enumerate() {
        let (kind, text) = StepKind::of(step);
        let done = match kind {
            StepKind::Mandara => command(command_words(text, &values), gesture, cx).await.map(|said| values.result = said),
            StepKind::Url => address(values.fill(text, url_encode), cx).await,
            StepKind::Open => {
                let what = values.fill(text, str::to_string);
                open(what.trim().to_string(), gesture, cx).await
            }
            StepKind::Exec => {
                let line = shell_text(text, &values);
                cx.update(|cx| execute(super::Effect::Shell(line), false, gesture, cx));
                Ok(())
            }
            StepKind::Run => {
                let line = shell_text(text, &values);
                // A thread of its own: it may block for as long as the
                // command runs, and the shared workers must not.
                mandara_services::runtime::unblock(move || mandara_services::shell_line::output(&line, RUN_LIMIT)).await.map(|said| values.result = said)
            }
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
            StepKind::Wait => match pause(text) {
                Some(time) => {
                    cx.background_executor().timer(time).await;
                    Ok(())
                }
                None => Err(tf("“{text}” isn't a pause like 2s or 500ms", &[("text", &text)])),
            },
        };
        done.map_err(|why| (i, why))?;
    }
    Ok(())
}

/// Runs a Mandara command line and returns what it said.
async fn command(line: Vec<String>, gesture: bool, cx: &mut AsyncApp) -> Result<String, String> {
    if line.is_empty() {
        return Ok(String::new());
    }
    if NOT_FROM_HERE.iter().any(|l| starts_with_line(&line, l)) {
        return Err(t("A workflow can't start another one").into());
    }
    let output = cx.update(|cx| super::run_line(&line, gesture, cx))?;
    match output {
        mandara_plugins::Output::Value(value) => Ok(summarize(&value)),
        mandara_plugins::Output::Pending(rx) => rx.recv().await.unwrap_or_else(|_| Ok(String::new())).map(reply_text),
    }
}

async fn address(url: String, cx: &AsyncApp) -> Result<(), String> {
    cx.background_executor().spawn(async move { mandara_services::session::open_uri(&url).map_err(|e| e.to_string()) }).await
}

/// Opens an app by its desktop id or its name, else a file or a folder.
async fn open(what: String, gesture: bool, cx: &mut AsyncApp) -> Result<(), String> {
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
    cx.update(|cx| match found {
        Found::App(app) => execute(super::Effect::App(*app), false, gesture, cx),
        Found::Path(path) => crate::opener::open_path(&path, cx),
    });
    Ok(())
}

/// The workflow called `name`: by its keyword, its name, or its name with
/// dashes.
fn named<'a>(skills: &'a [Skill], name: &str) -> Option<&'a Skill> {
    let name = name.trim();
    skills.iter().find(|s| s.name.eq_ignore_ascii_case(name) || s.called() == name.to_lowercase() || (!s.name.is_empty() && mandara_i18n::tr(&s.name) == name))
}

/// `launcher workflow run <name> [words…]`.
pub fn run_named(name: &str, query: String, cx: &mut App) -> Result<serde_json::Value, String> {
    let skill = named(&config(cx).read(cx).get().launcher.skills, name).cloned().ok_or_else(|| tf("No workflow is called “{name}”", &[("name", &name)]))?;
    if query.trim().is_empty() && skill.uses("{query}") {
        return Err(t("This workflow needs words after its name").into());
    }
    let started = skill.name.clone();
    let steps = skill.steps.len();
    run(skill, query, false, cx);
    Ok(serde_json::json!({ "started": started, "steps": steps }))
}

/// `launcher workflow list`.
pub fn listed(cx: &App) -> serde_json::Value {
    let skills = &config(cx).read(cx).get().launcher.skills;
    skills.iter().map(|s| serde_json::json!({ "name": s.name, "keyword": s.keyword, "description": s.description, "steps": s.steps })).collect()
}

/// What choosing `skill` does, with the words typed for it.
pub(super) fn planned(skill: &Skill, query: &str) -> super::Effect {
    if query.trim().is_empty() && skill.uses("{query}") {
        return super::Effect::Prompt(match skill.keyword.trim() {
            "" => format!("/{} ", skill.called()),
            keyword => format!("{keyword} "),
        });
    }
    if skill.is_plain() {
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
        assert_eq!(shell_text("echo '{query}' | wc", &v), "echo 'it'\\''s; rm -rf ~' | wc");
        assert_eq!(command_words("notes add {query}", &v), ["notes", "add", "it's; rm -rf ~"]);
        assert_eq!(command_words("notes add {result}", &v), ["notes", "add"]);
    }

    #[test]
    fn a_workflow_waits_for_the_words_it_needs() {
        let s = skill("lu", &["url:https://a.b/?q={query}", "copy:{query}"]);
        assert_eq!(describe(&planned(&s, " ")), "prompt: lu ");
        assert_eq!(describe(&planned(&s, "a b")), "workflow: url:https://a.b/?q=a%20b ; copy:a b");
        assert_eq!(describe(&planned(&skill("", &["notes add {query}"]), "")), "prompt: /look-up ");
        assert_eq!(describe(&planned(&skill("", &["theme mode dark", "lock"]), "")), "command: theme mode dark ; lock");
    }

    #[test]
    fn workflows_are_found_by_name_and_keyword() {
        let all = [skill("lu", &[]), Skill { name: "Wind down".into(), ..Default::default() }];
        assert!(named(&all, "LU").is_some() && named(&all, "look up").is_some() && named(&all, "wind-down").is_some());
        assert!(named(&all, "wind").is_none() && named(&all, "").is_none());
    }

    #[test]
    fn what_reads_an_item_is_what_it_runs() {
        let s = skill("", &["copy:hello"]);
        let item = super::super::entry("Look up", "", "grid", "Skill", "", super::super::Run::Skill { skill: s, query: String::new() });
        assert_eq!(describe(&plan(&item, "look")), "workflow: copy:hello");
    }
}
