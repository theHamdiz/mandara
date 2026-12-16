//! Offline command retrieval and compilation, owned by a short-lived worker.
//!
//! Normal launcher searches never call this module. Model allocations live in
//! the `mandara-agent` companion, a separate executable next to the shell
//! (`mandara_version::companions::AGENT`), started for one request at a time,
//! so cancellation and completion release the entire inference runtime,
//! including dependency thread pools, and the shell never links it. This side
//! holds only what both processes share: the request and event types, the
//! command catalog, the pinned model artifacts and the worker supervisor.

pub mod catalog;
pub mod models;
mod worker;
pub use worker::{CATALOG_SUBCOMMAND, Job, MAX_WIRE_BYTES, WORKER_SUBCOMMAND, active_requests, missing_message, purge, run};

use catalog::{Action, Command};
use mandara_version::companions::AGENT;
use serde::{Deserialize, Serialize};

/// Limit untrusted input and the compiler context before tokenization.
pub const MAX_QUERY_BYTES: usize = 2048;
/// The lifetime ceiling after the most recent query, including cold loading.
pub const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// Explicit setup can build the whole catalog before interactive inference.
pub const INDEX_SETUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// What a launcher query starts with to go to the agent (not configurable;
/// the launcher's prefix help shows it while the agent is on).
pub const PREFIX: char = '!';

/// The strict trigger accepts either `!command` or `! command`.
pub fn query(input: &str) -> Option<&str> {
    input.trim_start().strip_prefix(PREFIX).map(str::trim)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    #[default]
    FunctionGemma,
    Qwen,
}

/// The request the shell writes to the companion's input, then closes it.
#[derive(Serialize, Deserialize)]
pub struct Request {
    pub query: String,
    pub catalog: Vec<Command>,
    pub engine: Engine,
    #[serde(default)]
    pub prepare_index: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_command: Option<String>,
}

/// A [`Request`] on the wire: tagged with the protocol and the release of
/// the shell that sent it, so a companion from another release refuses it
/// instead of misreading it, even when they speak the same protocol (a
/// shell still running after an update or rollback replaced the agent on
/// disk, until it restarts).
#[derive(Serialize)]
struct Outgoing<'a> {
    protocol: u32,
    version: &'a str,
    #[serde(flatten)]
    request: &'a Request,
}

#[derive(Deserialize)]
struct Incoming {
    /// Requests without one predate companions: never accepted.
    #[serde(default)]
    protocol: u32,
    /// Requests without one predate release matching: never accepted.
    #[serde(default)]
    version: String,
    #[serde(flatten)]
    request: Request,
}

/// Write `request` for the companion (the shell's side).
pub fn encode(request: &Request, out: impl std::io::Write) -> serde_json::Result<()> {
    serde_json::to_writer(out, &Outgoing { protocol: AGENT.protocol, version: mandara_version::version(), request })
}

/// Read a request (the companion's side), refusing a shell that speaks
/// another protocol with a message that says what to do.
pub fn decode(bytes: &[u8]) -> anyhow::Result<Request> {
    let incoming: Incoming = serde_json::from_slice(bytes)?;
    anyhow::ensure!(
        incoming.protocol == AGENT.protocol,
        "{}",
        mandara_i18n::tf(
            "The AI agent companion doesn't match this version of Mandara (protocol {theirs}, expected {ours}). Update it in Studio → AI Shell Agent.",
            &[("theirs", &incoming.protocol), ("ours", &AGENT.protocol)]
        )
    );
    let ours = mandara_version::version();
    anyhow::ensure!(
        incoming.version == ours,
        "{}",
        mandara_i18n::tf(
            "The AI agent companion is version {ours}, but the running Mandara is {theirs}. Restart Mandara after an update or rollback, or reinstall the agent in Studio → AI Shell Agent.",
            &[("ours", &ours), ("theirs", &incoming.version)]
        )
    );
    Ok(incoming.request)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Match {
    pub command: Command,
    pub score: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Event {
    Matches { matches: Vec<Match>, retrieval_ms: f64 },
    Ready { actions: Vec<Action>, words: Vec<Vec<String>>, inference_ms: f64 },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Request {
        Request { query: "dark mode".into(), catalog: vec![], engine: Engine::Qwen, prepare_index: false, preferred_command: Some("theme mode".into()) }
    }

    #[test]
    fn requests_carry_the_protocol_and_other_protocols_are_refused() {
        let mut bytes = Vec::new();
        encode(&request(), &mut bytes).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["protocol"], AGENT.protocol);
        assert_eq!(value["query"], "dark mode");
        let back = decode(&bytes).unwrap();
        assert_eq!((back.query.as_str(), back.engine, back.preferred_command.as_deref()), ("dark mode", Engine::Qwen, Some("theme mode")));
        let mut other = value.clone();
        other["protocol"] = (AGENT.protocol + 1).into();
        let error = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || decode(other.to_string().as_bytes()).err().unwrap().to_string());
        assert!(error.contains("Studio → AI Shell Agent"), "{error}");
        other.as_object_mut().unwrap().remove("protocol");
        assert!(decode(other.to_string().as_bytes()).is_err(), "a request from before companions");
    }

    /// A shell of another release is refused even when it speaks the same
    /// protocol (still running after an update replaced the agent on disk),
    /// with what to do; so is one that doesn't say its release.
    #[test]
    fn requests_from_another_release_are_refused() {
        let mut bytes = Vec::new();
        encode(&request(), &mut bytes).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["version"], mandara_version::version());
        let mut other = value.clone();
        other["version"] = "0.0.1-other".into();
        let error = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || decode(other.to_string().as_bytes()).err().unwrap().to_string());
        assert!(error.contains("0.0.1-other") && error.contains("Restart Mandara"), "{error}");
        other.as_object_mut().unwrap().remove("version");
        assert!(decode(other.to_string().as_bytes()).is_err(), "a request that doesn't say its release");
    }

    #[test]
    fn only_the_leading_bang_routes_to_the_agent() {
        for text in ["!set gaps 8", "! set gaps 8", "  ! set gaps 8  "] {
            assert_eq!(query(text), Some("set gaps 8"));
        }
        assert_eq!(query("!"), Some(""));
        for text in ["firefox", "find !important", "/theme dark", ""] {
            assert_eq!(query(text), None);
        }
    }
}
