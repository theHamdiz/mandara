//! The library's network side: one agent, a few fixed hosts, streamed and
//! checked downloads. Every request passes offline mode first, and nothing
//! here runs before the person opens the online library or asks for a font.
//!
//! No list, and no server a list names, can send Mandara to an address on
//! this computer or its network: every address asked, the ones a server
//! sends on to included, is checked by name and by what the name stands
//! for, and the connection goes to exactly what was checked. Only a source
//! whose address the person typed is asked there, and only at that host.
//! What Mandara's own hosts stand for isn't checked: behind some proxies
//! every name leads to a local address, and their certificates tell who
//! answers.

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

impl Hosts {
    /// The names of all of them.
    fn own(&self) -> Vec<String> {
        let all = self.files.iter().chain([&self.latest, &self.css, &self.subsets]);
        all.filter_map(|address| Some(url::Url::parse(address).ok()?.host_str()?.to_owned())).collect()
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

/// The host of a source as the person typed it: it may be a local one.
#[derive(Clone, Debug)]
struct Home {
    host: String,
    /// The only port, for a name that looks public. Whoever owns it decides
    /// what it stands for, and could have every port here tried.
    port: Option<u16>,
}

impl Home {
    fn of(address: &str) -> Option<Self> {
        let uri: ureq::http::Uri = address.parse().ok()?;
        let host = host_of(&uri).to_owned();
        let port = if local_name(&host) { None } else { port_of(&uri) };
        Some(Self { host, port })
    }

    fn holds(&self, uri: &ureq::http::Uri) -> bool {
        self.host == host_of(uri) && (self.port.is_none() || self.port == port_of(uri))
    }
}

fn port_of(uri: &ureq::http::Uri) -> Option<u16> {
    uri.port_u16().or_else(|| url::Url::parse(&uri.to_string()).ok()?.port_or_known_default())
}

/// Looks names up and refuses the ones that stand for a local address,
/// `home` and Mandara's `own` hosts excepted.
#[derive(Debug)]
struct Guard<N> {
    names: N,
    own: Vec<String>,
    home: Option<Home>,
}

impl<N> Guard<N> {
    /// Whether `uri` may stand for a local address.
    fn trusts(&self, uri: &ureq::http::Uri) -> bool {
        let encrypted = uri.scheme() == Some(&ureq::http::uri::Scheme::HTTPS);
        self.home.as_ref().is_some_and(|home| home.holds(uri)) || encrypted && self.own.iter().any(|own| own == host_of(uri))
    }
}

impl<N: Resolver> Resolver for Guard<N> {
    fn resolve(&self, uri: &ureq::http::Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.names.resolve(uri, config, timeout)?;
        // The person's own proxy, which looks up the server itself.
        let proxy = config.proxy().is_some_and(|proxy| uri.host() == Some(proxy.host()) && uri.port_u16().is_none_or(|port| port == proxy.port()));
        if !proxy && !self.trusts(uri) && found.iter().any(|a| reaches_local(a.ip())) {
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
    home: Option<Home>,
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
        let home = (!hosts.https_only).then(|| Home { host: Ipv4Addr::LOCALHOST.to_string(), port: None });
        Self::at_home(hosts, home, DefaultResolver::default())
    }

    /// For what the source at `address`, as the person typed it, names: its
    /// host may be a local one, but no other.
    pub fn for_source(&self, address: &str) -> Self {
        Self { pace: self.pace, ..Self::at_home(self.hosts.clone(), Home::of(address), DefaultResolver::default()) }
    }

    fn at_home(hosts: Hosts, home: Option<Home>, names: impl Resolver) -> Self {
        let config = mandara_install::http::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(ANSWER_TIMEOUT))
            .timeout_per_read(Some(STALL_TIMEOUT))
            .https_only(hosts.https_only)
            // Followed in `ask`, where each address is looked at first.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(IDLE_CONNECTIONS)
            .build();
        let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), Guard { names, own: hosts.own(), home: home.clone() });
        Self { agent, hosts, home, pace: PACE }
    }

    /// The answer, or the server's error code.
    fn ask(&self, url: &str, accept: Option<&str>) -> Result<Result<ureq::http::Response<ureq::Body>, u16>, String> {
        let unreachable = |e: &dyn std::fmt::Display| tf("Could not reach the server: {error}", &[("error", e)]);
        let mut url = url::Url::parse(url).map_err(|e| unreachable(&e))?;
        let mut hops = 0;
        loop {
            // Offline mode may go on while a server answers.
            crate::offline::check()?;
            let uri: ureq::http::Uri = url.as_str().parse().map_err(|e| unreachable(&e))?;
            // Through a proxy only the name is known here.
            if !self.home.as_ref().is_some_and(|home| home.holds(&uri)) && local_name(host_of(&uri)) {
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

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::super::fixture::Server;
    use super::*;

    /// Every name stands for this address; an address for itself.
    #[derive(Clone, Copy, Debug)]
    struct Always(SocketAddr);

    impl Resolver for Always {
        fn resolve(&self, uri: &ureq::http::Uri, _: &ureq::config::Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut found = self.empty();
            found.push(host_of(uri).parse::<IpAddr>().map_or(self.0, |ip| (ip, port_of(uri).unwrap()).into()));
            Ok(found)
        }
    }

    /// What proxies that answer for every name say.
    fn proxied() -> Always {
        Always(([198, 18, 0, 7], 443).into())
    }

    fn may_ask(url: &str, names: Always) -> bool {
        let guard = Guard { names, own: Hosts::default().own(), home: Home::of("https://fonts.tail1.ts.net/index.json") };
        let timeout = NextTimeout { after: ureq::unversioned::transport::time::Duration::from_secs(1), reason: ureq::Timeout::Resolve, per_read: None, per_write: None };
        match guard.resolve(&url.parse().unwrap(), &ureq::config::Config::default(), timeout) {
            Ok(found) => found[0] == names.0,
            Err(ureq::Error::Other(e)) if e.is::<Local>() => false,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn mandaras_own_hosts_work_behind_a_proxy_that_answers_for_every_name() {
        for names in [proxied(), Always(([100, 64, 0, 7], 443).into())] {
            let hosts = Hosts::default();
            let files = address(&hosts.files[0], "google/fonts", "main", "a.ttf");
            for own in [&files, &address(&hosts.files[1], "google/fonts", "main", "a.ttf"), &hosts.latest.replace("{repo}", "a/b"), &hosts.css, &hosts.subsets] {
                assert!(may_ask(own, names), "{own}");
                // Without encryption anyone could answer.
                assert!(!may_ask(&own.replacen("https", "http", 1), names), "{own} in the clear");
            }
            for other in ["https://files.example.com/a.ttf", "https://cdn.jsdelivr.net.example.com/a.ttf", "https://example.com/cdn.jsdelivr.net", "https://jsdelivr.net/"] {
                assert!(!may_ask(other, names), "{other}");
            }
        }
        assert!(may_ask("https://files.example.com/a.ttf", Always(([93, 184, 215, 14], 443).into())));
    }

    /// A typed name that looks public may stand for a computer at home; no
    /// other name may, and no other port is tried there.
    #[test]
    fn a_typed_source_may_live_at_home() {
        let names = Always(([100, 101, 102, 103], 443).into());
        assert!(may_ask("https://fonts.tail1.ts.net/files/a.ttf", names));
        assert!(may_ask("https://fonts.tail1.ts.net:443/files/a.ttf", names));
        for other in ["https://fonts.tail1.ts.net:22/", "https://nas.tail1.ts.net/a.ttf", "https://tail1.ts.net/"] {
            assert!(!may_ask(other, names), "{other}");
        }
        let server = Server::start();
        server.put("/a.ttf", "a");
        let at = server.url("/");
        let at: SocketAddr = at.trim_start_matches("http://").trim_end_matches('/').parse().unwrap();
        let url = |host: &str| format!("http://{host}:{}/a.ttf", at.port());
        let net = Net::at_home(server.net().hosts, Home::of(&url("fonts.example.com")), Always(at));
        assert_eq!(net.bytes(&url("fonts.example.com"), None, 9, &AtomicBool::new(false)).unwrap(), b"a");
        assert!(net.bytes(&url("other.example.com"), None, 9, &AtomicBool::new(false)).unwrap_err().contains("your own computer or network"));
        assert_eq!(server.asked(), ["/a.ttf"]);
    }

    /// Offline mode switched on while a server answers with a redirect: where
    /// it leads is never asked.
    #[test]
    fn offline_mode_stops_before_the_next_server() {
        let switch = crate::offline::switching();
        let server = Server::start_with(&switch);
        server.put("/b.ttf", "b");
        server.send_on("/a.ttf", server.url("/b.ttf"));
        let ask = || server.net().bytes(&server.url("/a.ttf"), None, 9, &AtomicBool::new(false));
        assert_eq!(ask().unwrap(), b"b");
        server.then_offline();
        assert_eq!(ask().unwrap_err(), crate::offline::blocked());
        assert_eq!(server.asked(), ["/a.ttf", "/b.ttf", "/a.ttf"]);
        assert_eq!(ask().unwrap_err(), crate::offline::blocked());
        assert_eq!(server.asked().len(), 3, "nor is the first one again");
    }

    /// Where Mandara's own hosts send on to is checked like everything else.
    #[test]
    fn a_redirect_from_an_own_host_is_checked() {
        let server = Server::start();
        // The server plays one of the hosts: it is asked by its address.
        let home = Home::of(&server.url("/"));
        let net = Net::at_home(server.net().hosts, home, proxied());
        for to in ["https://files.example.com/a.ttf", "http://files.example.com/a.ttf"] {
            server.send_on("/a.ttf", to);
            assert!(net.bytes(&server.url("/a.ttf"), None, 9, &AtomicBool::new(false)).unwrap_err().contains("your own computer or network"), "{to}");
        }
    }
}
