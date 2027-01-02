//! Workflows: what the steps of a launcher [`Skill`](crate::Skill) say, and
//! how what was typed, copied or printed is put into them.

use std::time::Duration;

/// What one step does. Written `kind:text`; a step without a kind is a
/// Mandara command, as every step was before there were kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// A `mandara msg` command line.
    Mandara,
    /// An address, in the browser.
    Url,
    /// A file, a folder or an app's desktop id.
    Open,
    /// A shell command, started and left to itself.
    Exec,
    /// A shell command that is waited for; what it prints is `{result}`.
    Run,
    /// Text onto the clipboard.
    Copy,
    /// A notification.
    Notify,
    /// A pause.
    Wait,
}

/// The longest pause of one step.
pub const WAIT_MAX: Duration = Duration::from_secs(600);

impl StepKind {
    pub const ALL: [StepKind; 8] = [StepKind::Mandara, StepKind::Open, StepKind::Url, StepKind::Run, StepKind::Exec, StepKind::Copy, StepKind::Notify, StepKind::Wait];

    /// What a step of this kind begins with.
    pub fn prefix(self) -> &'static str {
        match self {
            StepKind::Mandara => "mandara:",
            StepKind::Url => "url:",
            StepKind::Open => "open:",
            StepKind::Exec => "exec:",
            StepKind::Run => "run:",
            StepKind::Copy => "copy:",
            StepKind::Notify => "notify:",
            StepKind::Wait => "wait:",
        }
    }

    /// The kind and the text of `step`.
    pub fn of(step: &str) -> (StepKind, &str) {
        let step = step.trim();
        Self::ALL.into_iter().find_map(|k| Some((k, step.strip_prefix(k.prefix())?.trim()))).unwrap_or((StepKind::Mandara, step))
    }

    /// `text` as a step of this kind.
    pub fn step(self, text: &str) -> String {
        match self {
            // Steps written before there were kinds keep their shape.
            StepKind::Mandara => text.trim().to_string(),
            kind => format!("{}{}", kind.prefix(), text.trim()),
        }
    }
}

/// What a step's placeholders stand for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    /// `{query}`: the words typed after the keyword.
    pub query: String,
    /// `{clipboard}`: the text that is copied.
    pub clipboard: String,
    /// `{result}`: what the last `run:` step or Mandara command said.
    pub result: String,
}

/// The placeholders, for help texts and checks.
pub const PLACEHOLDERS: [&str; 3] = ["{query}", "{clipboard}", "{result}"];

impl Values {
    /// `template` with each placeholder as `quote` writes its value. A value
    /// is never read for placeholders itself.
    pub fn fill(&self, template: &str, quote: impl Fn(&str) -> String) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            match PLACEHOLDERS.iter().zip([&self.query, &self.clipboard, &self.result]).find(|(name, _)| rest.starts_with(**name)) {
                Some((name, value)) => {
                    out.push_str(&quote(value));
                    rest = &rest[name.len()..];
                }
                None => {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// The longest a whole workflow may take.
pub const WORKFLOW_MAX: Duration = Duration::from_secs(60 * 60);

/// A pause between two steps, [`time`] up to [`WAIT_MAX`].
pub fn pause(text: &str) -> Option<Duration> {
    time(text).map(|d| d.min(WAIT_MAX))
}

/// A length of time as it is written: `2s`, `500ms`, `1m`, or plain seconds.
pub fn time(text: &str) -> Option<Duration> {
    let text = text.trim();
    let digits = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let n: f64 = text[..digits].parse().ok()?;
    let seconds = match text[digits..].trim() {
        "ms" => n / 1000.0,
        "" | "s" | "sec" => n,
        "m" | "min" => n * 60.0,
        _ => return None,
    };
    Duration::try_from_secs_f64(seconds).ok()
}

impl crate::Skill {
    /// Whether any step has `placeholder` in it.
    pub fn uses(&self, placeholder: &str) -> bool {
        self.steps.iter().any(|s| s.contains(placeholder))
    }

    /// Whether every step is a plain Mandara command that needs nothing
    /// filled in.
    pub fn is_plain(&self) -> bool {
        self.steps.iter().all(|s| StepKind::of(s).0 == StepKind::Mandara) && !PLACEHOLDERS.iter().any(|p| self.uses(p))
    }

    /// The word it is called by in the launcher: its keyword, or its name
    /// with dashes.
    pub fn called(&self) -> String {
        match self.keyword.trim() {
            "" => self.name.trim().to_lowercase().replace(' ', "-"),
            keyword => keyword.to_lowercase(),
        }
    }

    /// The words typed after its keyword, when `query` calls it (`tr hello`
    /// → `hello`). A workflow without a keyword is found by its name only.
    pub fn called_by<'a>(&self, query: &'a str) -> Option<&'a str> {
        let keyword = self.keyword.trim();
        let query = query.trim_start();
        let head = query.split_whitespace().next()?;
        (!keyword.is_empty() && head.to_lowercase() == keyword.to_lowercase()).then(|| query[head.len()..].trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Skill;

    fn skill(keyword: &str, steps: &[&str]) -> Skill {
        Skill { name: "Night shift".into(), keyword: keyword.into(), steps: steps.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn a_step_says_its_kind_first_and_old_ones_are_commands() {
        assert_eq!(StepKind::of("theme mode dark"), (StepKind::Mandara, "theme mode dark"));
        assert_eq!(StepKind::of(" url: https://a.b/?q={query}"), (StepKind::Url, "https://a.b/?q={query}"));
        for kind in StepKind::ALL {
            assert_eq!(StepKind::of(&kind.step("some text")), (kind, "some text"));
        }
    }

    #[test]
    fn values_are_quoted_and_never_read_again() {
        let v = Values { query: "{clipboard} it's".into(), clipboard: "secret".into(), result: String::new() };
        assert_eq!(v.fill("echo {query}{result} {other}", |s| format!("<{s}>")), "echo <{clipboard} it's><> {other}");
    }

    #[test]
    fn pauses() {
        assert_eq!(pause("500ms"), Some(Duration::from_millis(500)));
        assert_eq!(pause("2"), Some(Duration::from_secs(2)));
        assert_eq!(pause("1.5 m"), Some(Duration::from_secs(90)));
        assert_eq!(pause("99 min"), Some(WAIT_MAX));
        assert!(pause("soon").is_none() && pause("").is_none() && pause("3 days").is_none());
    }

    #[test]
    fn a_keyword_calls_a_workflow_with_the_words_after_it() {
        let s = skill("ns", &["url:https://a.b/{query}"]);
        assert_eq!((s.called_by("ns hello there"), s.called_by("NS"), s.called_by("nsa x")), (Some("hello there"), Some(""), None));
        assert_eq!(skill("", &[]).called_by("night-shift"), None);
        assert_eq!((s.called(), skill("", &[]).called()), ("ns".to_string(), "night-shift".to_string()));
        assert!(!s.is_plain() && skill("", &["theme mode dark"]).is_plain() && !skill("", &["notes add {query}"]).is_plain());
    }
}
