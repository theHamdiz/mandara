//! File names from skwird, the file-name index engine, for the launcher.
//!
//! The launcher searches its own small index first and never waits for
//! this: no engine, one too old, or a slow one only means nothing is added.
//! skwird answers from the folders it already indexes, so a search never
//! makes it read a home. One connection serves one search and is closed as
//! soon as it is answered or given up on: nothing stays open while idle.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use skwird_client::protocol::{self, Kind, Links, Match, NameTerm, Order, WirePath};
use skwird_client::{Client, Error, Find, Stopper};

/// The name Mandara gives the engine.
const CLIENT: &str = "mandara";
/// The engine's program, looked for on the `PATH`, when Mandara may start it.
const PROGRAM: &str = "skwird";
/// How long the engine may say nothing before a search is given up on: far
/// above what a whole home takes, and below what a command waits for its data.
const SILENCE: Duration = Duration::from_secs(5);
/// The shortest word worth asking for, in bytes: one or two letters match
/// a good part of a home and take the engine several times as long. A single
/// ideogram, or two letters of most alphabets but Latin, already say enough.
const MIN_WORD_BYTES: usize = 3;
/// What is never shown, with everything below it: hidden files and folders,
/// and packages a project downloaded.
const LEFT_OUT: [(Match, &str); 2] = [(Match::Glob, ".*"), (Match::Exact, "node_modules")];

/// A file or folder the engine found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub directory: bool,
}

/// Gives up on a search when dropped.
#[derive(Debug)]
pub struct Search(Stopper);

impl Drop for Search {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Whether the engine is worth asking for the words of `query`. Whole paths
/// (`/…`, `~/…`) are the launcher's own.
pub fn worth_asking(query: &str) -> bool {
    let query = query.trim();
    !query.starts_with('/') && !query.starts_with("~/") && query.split_whitespace().any(|word| word.len() >= MIN_WORD_BYTES)
}

/// Looks below `root` for the `limit` best names holding every word of
/// `query`, the best first, on a thread of its own. Nothing when no engine
/// that can answer runs. Dropping the [`Search`] gives up on it.
pub fn search(root: PathBuf, query: &str, limit: usize) -> (Search, impl Future<Output = Vec<Found>> + Send + 'static) {
    let stopper = Stopper::new();
    let asked = question(&root, query, limit);
    let search = Search(stopper.clone());
    let found = crate::runtime::unblock(move || {
        let started = Instant::now();
        match ask(&find(), &asked, &stopper) {
            Ok(found) => {
                tracing::debug!("launcher files: {} found in {:?}", found.len(), started.elapsed());
                found
            }
            Err(e) => {
                tracing::debug!("launcher files: {e} after {:?}", started.elapsed());
                Vec::new()
            }
        }
    });
    (search, found)
}

/// Starts the engine unless one already answers (the person allowed it), so
/// that it is ready by the time they have typed a word. The returned
/// receiver gets `true` once an engine answers, and `false` when none could
/// be started, so a search made before it was ready can be asked again.
pub fn start() -> async_channel::Receiver<bool> {
    let (done, ready) = async_channel::bounded(1);
    crate::runtime::spawn("file-engine", async move {
        let find = Find { start: Some(PROGRAM.into()), ..find() };
        let started = match crate::runtime::unblock(move || Client::connect(&find).map(drop)).await {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!("launcher files: {e}");
                false
            }
        };
        let _ = done.send(started).await;
    });
    ready
}

/// An engine that already runs, the system's or the person's own.
fn find() -> Find {
    Find { start: None, silence: Some(SILENCE), ..Find::new(CLIENT) }
}

/// The longest word is the one the engine looks names up by; the others,
/// short ones too, only filter what it found, which costs it next to nothing.
fn question(root: &Path, query: &str, limit: usize) -> protocol::Query {
    let term = |how, text: &str| NameTerm { how, text: text.into(), case_sensitive: false };
    let mut words: Vec<&str> = query.split_whitespace().collect();
    let longest = words.iter().enumerate().max_by_key(|&(at, word)| (word.len(), std::cmp::Reverse(at))).map(|(at, _)| at);
    let name = longest.map(|at| words.remove(at));
    protocol::Query {
        root: WirePath::of(root),
        name: name.map(|word| term(Match::Substring, word)),
        also: words.into_iter().map(|word| term(Match::Substring, word)).collect(),
        leave_out: LEFT_OUT.iter().map(|&(how, text)| term(how, text)).collect(),
        kinds: None,
        size: None,
        mtime: None,
        limit: Some(limit as u64),
        links: Links::Own,
        order: Order::Best,
    }
}

fn ask(find: &Find, query: &protocol::Query, stopper: &Stopper) -> Result<Vec<Found>, Error> {
    let mut client = Client::connect_stopped(find, stopper)?;
    // An older engine reads past what it does not know and would answer
    // with whatever names it holds first, mostly caches'.
    if !client.welcome().features.iter().any(|word| word == protocol::BEST) {
        return Err(Error::NoEngine("the one that runs is too old".into()));
    }
    let mut found = Vec::new();
    client.query(query, |entries| {
        found.extend(entries.iter().map(|entry| (entry.path.to_path(), entry.kind)));
        true
    })?;
    // A link is not followed: one into a mount that no longer answers would
    // hold this thread for good. It is shown, and opens, as a file does.
    Ok(found.into_iter().map(|(path, kind)| Found { directory: kind == Kind::Folder, path }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_words_and_whole_paths_are_not_asked() {
        for query in ["", "  ", "a", "ab", "a b", "/etc/fstab", "~/Documents"] {
            assert!(!worth_asking(query), "{query:?}");
        }
        for query in ["abc", " abc ", "a report", "문서", "字"] {
            assert!(worth_asking(query), "{query:?}");
        }
    }

    #[test]
    fn every_word_is_asked_for_and_hidden_files_are_left_out() {
        let asked = question(Path::new("/home/u"), "a tax 2026 pdf", 40);
        assert_eq!(asked.root.to_path(), Path::new("/home/u"));
        assert_eq!(asked.name.map(|term| term.text).as_deref(), Some("2026"), "the longest word is looked up");
        assert_eq!(asked.also.iter().map(|term| term.text.as_str()).collect::<Vec<_>>(), ["a", "tax", "pdf"]);
        let tie = question(Path::new("/home/u"), "tax pdf", 40);
        assert_eq!(tie.name.map(|term| term.text).as_deref(), Some("tax"), "the first of the longest");
        assert!(asked.leave_out.iter().any(|term| term.text == ".*" && term.how == Match::Glob));
        assert_eq!((asked.limit, asked.order), (Some(40), Order::Best));
    }

    #[test]
    fn without_an_engine_there_is_an_error_and_no_wait() {
        let temp = tempfile::tempdir().expect("a folder");
        let find = Find { socket: Some(temp.path().join("none")), ..find() };
        let asked = question(Path::new("/home/u"), "report", 40);
        assert!(matches!(ask(&find, &asked, &Stopper::new()), Err(Error::NoEngine(_))));
    }

    #[test]
    fn a_search_given_up_on_is_not_made() {
        let stopper = Stopper::new();
        drop(Search(stopper.clone()));
        let temp = tempfile::tempdir().expect("a folder");
        let find = Find { socket: Some(temp.path().join("none")), ..find() };
        assert!(ask(&find, &question(Path::new("/home/u"), "report", 40), &stopper).is_err());
    }
}
