//! The library's network side: one agent, a few fixed hosts, streamed and
//! checked downloads. Every request passes offline mode first, and nothing
//! here runs before the person opens the online library or asks for a font.
//!
//! No list, and no server a list names, can send Mandara to an address on
//! this computer or its network: every address asked, the ones a server
//! sends on to included, is checked by name and by what the name stands
//! for, and the connection goes to exactly what was checked. Only a source
//! whose address the person typed as a local one is asked there, and only
//! at that host.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use sha2::{Digest as _, Sha256};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

use crate::models::{STOPPED, hex};
use crate::plugin_net::{is_local, public_name};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that delivers nothing for this long is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(20);
/// Slowest download waited for, over all of it, and the head start it has:
/// one that sends a byte now and then would keep a worker for hours.
const PACE: Pace = Pace { start: Duration::from_secs(30), bytes_per_second: 4 << 10 };
const MAX_REDIRECTS: usize = 3;
/// Bytes read at a time; also how often a cancel is noticed.
const CHUNK: usize = 64 << 10;
const BAD_REQUEST: u16 = 400;
const NOT_FOUND: u16 = 404;
/// Idle connections kept for the next file.
const IDLE_CONNECTIONS: usize = 4;

/// Where the library's requests go.
#[derive(Clone, Debug, PartialEq)]
pub struct Hosts {
    /// Repository files, by repository, revision and path; tried in order.
    pub files: Vec<String>,
    /// The latest commit of the built-in index's repository.
    pub latest: String,
    /// Google Fonts' stylesheet service, which cuts a font down to the
    /// letters of a preview.
    pub css: String,
    /// The only place such a cut-down font is fetched from.
    pub subsets: String,
    /// Only a test's own server is spoken to without encryption.
    pub https_only: bool,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            files: vec!["https://cdn.jsdelivr.net/gh/{repo}@{ref}/{path}".into(), "https://raw.githubusercontent.com/{repo}/{ref}/{path}".into()],
            latest: "https://api.github.com/repos/{repo}/commits/HEAD".into(),
            css: "https://fonts.googleapis.com/css2".into(),
            subsets: "https://fonts.gstatic.com/".into(),
            https_only: true,
        }
    }
}

/// `text` with everything but unreserved characters percent-encoded, a
/// `keep` character excepted.
pub fn encode(text: &str, keep: Option<char>) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        let c = char::from(b);
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') || Some(c) == keep {
            out.push(c);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A file's address from its template.
pub fn address(template: &str, repo: &str, rev: &str, path: &str) -> String {
    template.replace("{repo}", &encode(repo, Some('/'))).replace("{ref}", &encode(rev, Some('/'))).replace("{path}", &encode(path, Some('/')))
}

/// What a download must turn out to be.
#[derive(Clone, Copy, Debug)]
pub struct Expect<'a> {
    pub size: u64,
    pub sha256: &'a str,
}

/// How slow a download may be.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pace {
    pub start: Duration,
    pub bytes_per_second: u64,
}

impl Pace {
    /// Whether `done` bytes in `elapsed` are too few.
    fn missed(self, done: u64, elapsed: Duration) -> bool {
        elapsed > self.start + Duration::from_secs_f64(done as f64 / self.bytes_per_second as f64)
    }
}

/// The host of `address` without the brackets of an IPv6 address.
fn host_of(address: &ureq::http::Uri) -> &str {
    address.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']')
}

/// Whether `host`, as written, is this computer or its network.
fn local_name(host: &str) -> bool {
    host.parse().map_or_else(|_| !public_name(&host.to_ascii_lowercase()), reaches_local)
}

/// Whether `ip` leads to this computer or its network. Networks without
/// IPv4 write every IPv4 address behind one prefix; what counts is the
/// address in it.
fn reaches_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) if v6.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] => {
            let [.., a, b, c, d] = v6.octets();
            is_local(Ipv4Addr::new(a, b, c, d).into())
        }
        ip => is_local(ip),
    }
}

/// Refused: the address is a local one.
#[derive(Debug)]
struct Local;

impl std::fmt::Display for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(t("This address is on your own computer or network, where fonts are only fetched from a source you added there"))
    }
}

impl std::error::Error for Local {}

/// Looks names up and refuses the ones that stand for a local address,
/// `home` excepted.
#[derive(Debug)]
struct Guard {
    names: DefaultResolver,
    home: Option<String>,
}

impl Resolver for Guard {
    fn resolve(&self, uri: &ureq::http::Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.names.resolve(uri, config, timeout)?;
        // The person's own proxy, which looks up the server itself.
        let proxy = config.proxy().is_some_and(|proxy| uri.host() == Some(proxy.host()) && uri.port_u16().is_none_or(|port| port == proxy.port()));
        if !proxy && self.home.as_deref() != Some(host_of(uri)) && found.iter().any(|a| reaches_local(a.ip())) {
            return Err(ureq::Error::Other(Box::new(Local)));
        }
        Ok(found)
    }
}

/// Requests of the library.
#[derive(Clone)]
pub struct Net {
    agent: ureq::Agent,
    pub hosts: Hosts,
    /// The one local host that may be asked.
    home: Option<String>,
    pub(super) pace: Pace,
}

impl Default for Net {
    fn default() -> Self {
        Self::new(Hosts::default())
    }
}

fn stopped(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Acquire) { Err(STOPPED.into()) } else { Ok(()) }
}

impl Net {
    pub fn new(hosts: Hosts) -> Self {
        // A test's own server is on this machine.
        let home = (!hosts.https_only).then(|| Ipv4Addr::LOCALHOST.to_string());
        Self::at_home(hosts, home)
    }

    /// For what the source at `address`, as the person typed it, names: a
    /// local address may be asked there, but no other one.
    pub fn for_source(&self, address: &str) -> Self {
        let home = address.parse::<ureq::http::Uri>().ok().map(|uri| host_of(&uri).to_owned()).filter(|host| local_name(host));
        Self { pace: self.pace, ..Self::at_home(self.hosts.clone(), home) }
    }

    fn at_home(hosts: Hosts, home: Option<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(ANSWER_TIMEOUT))
            .timeout_per_read(Some(STALL_TIMEOUT))
            .https_only(hosts.https_only)
            // Followed in `ask`, where each address is looked at first.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(IDLE_CONNECTIONS)
            .build();
        let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), Guard { names: DefaultResolver::default(), home: home.clone() });
        Self { agent, hosts, home, pace: PACE }
    }

    /// The answer, or the server's error code.
    fn ask(&self, url: &str, accept: Option<&str>) -> Result<Result<ureq::http::Response<ureq::Body>, u16>, String> {
        crate::offline::check()?;
        let unreachable = |e: &dyn std::fmt::Display| tf("Could not reach the server: {error}", &[("error", e)]);
        let mut url = url::Url::parse(url).map_err(|e| unreachable(&e))?;
        let mut hops = 0;
        loop {
            let uri: ureq::http::Uri = url.as_str().parse().map_err(|e| unreachable(&e))?;
            let host = host_of(&uri);
            // Through a proxy only the name is known here.
            if self.home.as_deref() != Some(host) && local_name(host) {
                return Err(Local.to_string());
            }
            let mut request = self.agent.get(uri);
            if let Some(accept) = accept {
                request = request.header("Accept", accept);
            }
            let answer = match request.call() {
                Ok(answer) => answer,
                Err(ureq::Error::StatusCode(code)) => return Ok(Err(code)),
                Err(ureq::Error::Other(e)) if e.is::<Local>() => return Err(e.to_string()),
                Err(e) => return Err(unreachable(&e)),
            };
            if !answer.status().is_redirection() {
                return Ok(Ok(answer));
            }
            let next = answer.headers().get(ureq::http::header::LOCATION).and_then(|to| url.join(to.to_str().ok()?).ok());
            match next {
                Some(next) if hops < MAX_REDIRECTS => (url, hops) = (next, hops + 1),
                _ => return Ok(Err(answer.status().as_u16())),
            }
        }
    }

    fn get(&self, url: &str, accept: Option<&str>) -> Result<ureq::http::Response<ureq::Body>, String> {
        self.ask(url, accept)?.map_err(|code| tf("The server answered with error {code}", &[("code", &code)]))
    }

    /// Like [`Net::bytes`], but `None` when the server has no such thing or
    /// it is larger than `limit`: an answer that won't change by asking
    /// again.
    pub fn bytes_if_any(&self, url: &str, limit: u64, stop: &AtomicBool) -> Result<Option<Vec<u8>>, String> {
        stopped(stop)?;
        let mut answer = match self.ask(url, None)? {
            Ok(answer) => answer,
            Err(BAD_REQUEST | NOT_FOUND) => return Ok(None),
            Err(code) => return Err(tf("The server answered with error {code}", &[("code", &code)])),
        };
        if answer.body().content_length().is_some_and(|len| len > limit) {
            return Ok(None);
        }
        let mut out = Vec::new();
        copy(answer.body_mut().as_reader(), &mut out, limit, self.pace, stop, &mut |_| {})?;
        Ok(Some(out))
    }

    /// A small answer, held in memory (at most `limit` bytes).
    pub fn bytes(&self, url: &str, accept: Option<&str>, limit: u64, stop: &AtomicBool) -> Result<Vec<u8>, String> {
        stopped(stop)?;
        let mut out = Vec::new();
        copy(self.get(url, accept)?.body_mut().as_reader(), &mut out, limit, self.pace, stop, &mut |_| {})?;
        Ok(out)
    }

    /// Streams `url` into the new file `to`, at most `limit` bytes. Returns
    /// the size and hash. The file is removed again when anything fails.
    pub fn file(&self, url: &str, to: &Path, limit: u64, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(u64, String), String> {
        stopped(stop)?;
        let mut answer = self.get(url, None)?;
        let result = (|| {
            let mut out = Hashing { out: new_file(to)?, hash: Sha256::new() };
            let size = copy(answer.body_mut().as_reader(), &mut out, limit, self.pace, stop, progress)?;
            out.out.sync_all().map_err(|e| e.to_string())?;
            Ok((size, hex(&out.hash.finalize())))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(to);
        }
        result
    }

    /// Downloads a file from the first of `urls` that delivers exactly what
    /// `expect` says. A wrong file from one server is not the end: the next
    /// one is asked.
    pub fn verified(&self, urls: &[String], to: &Path, expect: Expect<'_>, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let mut last = t("No address for this file").to_string();
        for url in urls {
            progress(0);
            match self.file(url, to, expect.size, stop, progress) {
                Ok((size, hash)) if size == expect.size && hash.eq_ignore_ascii_case(expect.sha256) => return Ok(()),
                Ok(_) => {
                    let _ = std::fs::remove_file(to);
                    last = t("The download doesn't match its checksum, so it was thrown away").into();
                }
                Err(e) => last = e,
            }
            stopped(stop)?;
        }
        Err(last)
    }
}

/// Writes and hashes in one pass.
struct Hashing {
    out: std::fs::File,
    hash: Sha256,
}

impl Write for Hashing {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// A file that didn't exist before, readable by everyone, never followed
/// through a link.
pub(super) fn new_file(path: &Path) -> Result<std::fs::File, String> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| tf("Couldn't write {path}: {error}", &[("path", &path.display()), ("error", &e)]))
}

/// Copies at most `limit` bytes; more is an error, as are falling behind
/// `pace` and `stop`.
fn copy(mut from: impl Read, to: &mut dyn Write, limit: u64, pace: Pace, stop: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<u64, String> {
    let started = Instant::now();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    loop {
        stopped(stop)?;
        let n = from.read(&mut buf).map_err(|e| tf("The download was interrupted: {error}", &[("error", &e)]))?;
        if n == 0 {
            return Ok(done);
        }
        done += n as u64;
        if pace.missed(done, started.elapsed()) {
            return Err(t("The server sends too slowly, so the download was given up").into());
        }
        if done > limit {
            return Err(t("The file is larger than it should be, so it was thrown away").into());
        }
        to.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress(done);
    }
}
