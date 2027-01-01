//! HTTPS for third-party plugins granted `net:<host>` (one request to
//! exactly that host) or `net.images` (pictures from any public host),
//! bounded in size and time, never redirected and never to an address on
//! your own machine or network. Runs on a background thread (the
//! caller's), never on the UI thread.

use std::io::Read as _;
use std::net::{IpAddr, ToSocketAddrs as _};
use std::time::Duration;

use ureq::http::{Method, Request, header};

pub mod images;

/// A plugin request may take this long in all.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Largest request body a plugin may send.
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// Largest text response a plugin receives (`fetch`).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Largest binary response (`fetch-binary`); as base64 it stays inside the
/// broker's 4 MiB reply limit.
pub const MAX_BINARY_BYTES: usize = 2 * 1024 * 1024;
/// Largest encoded picture (`fetch-image`). Pictures go to the host as
/// image handles, never as JSON bytes, and are decoded at the drawn size.
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// HTTPS's port, the only one allowed.
const HTTPS_PORT: u16 = 443;

/// The answer: HTTP status and the body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// A bounded response before text or image interpretation.
#[derive(Debug, PartialEq, Eq)]
pub struct BytesResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Checks `url` against the granted `host`: `https://<host>[/path][?query]`,
/// no credentials, no other port, no fragment.
pub fn check_url(url: &str, host: &str) -> Result<ureq::http::Uri, String> {
    let uri: ureq::http::Uri = url.parse().map_err(|_| format!("`{url}` isn't a URL"))?;
    if uri.scheme_str() != Some("https") {
        return Err("only https:// addresses are allowed".into());
    }
    let authority = uri.authority().ok_or("the URL has no host")?;
    if authority.as_str().contains('@') {
        return Err("addresses with a user name or password aren't allowed".into());
    }
    if !authority.host().eq_ignore_ascii_case(host) {
        return Err(format!("this plugin may only connect to {host}"));
    }
    if authority.port_u16().is_some_and(|p| p != HTTPS_PORT) {
        return Err("only the standard HTTPS port is allowed".into());
    }
    if url.contains('#') {
        return Err("fragments aren't sent to servers".into());
    }
    Ok(uri)
}

/// Checks a `net.images` address: `https://<public name>[/path][?query]`
/// with the same rules as [`check_url`], and a host that is a public DNS
/// name (never an IP address, `localhost` or a local-network name). The
/// addresses it resolves to are checked again when it is fetched. Returns
/// the host.
pub fn check_public_url(url: &str) -> Result<String, String> {
    let uri: ureq::http::Uri = url.parse().map_err(|_| format!("`{url}` isn't a URL"))?;
    let host = uri.authority().map(|a| a.host().to_ascii_lowercase()).ok_or("the URL has no host")?;
    if !public_name(&host) {
        return Err(format!("{host} isn't a public website name"));
    }
    check_url(url, &host)?;
    Ok(host)
}

/// The one error a `net.images` fetch gives for any failure to fetch
/// (lookup, a local address, the connection, the size): the plugin learns
/// nothing about which names point where.
pub const PUBLIC_IMAGE_FAILED: &str = "the picture couldn't be loaded";

/// Top-level names that only mean something on a local network.
const LOCAL_SUFFIXES: &[&str] = &["localhost", "local", "internal", "lan", "home", "arpa", "localdomain", "intranet", "corp", "private", "test", "invalid", "example"];

/// Whether `host` is a dotted DNS name a public website could have.
pub(crate) fn public_name(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && host.parse::<IpAddr>().is_err()
        && labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
        && labels.last().is_some_and(|tld| !tld.bytes().all(|c| c.is_ascii_digit()) && !LOCAL_SUFFIXES.contains(tld))
}

/// Whether `ip` is on this machine, a private, link-local, shared,
/// benchmarking, multicast or reserved network, or a translation prefix
/// that could reach one: anything but the public internet.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let c = v4.octets()[2];
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.is_documentation() || v4.is_multicast()
                // 100.64/10 shared, 198.18/15 benchmarking, 240/4 reserved, 0/8,
                // 192.0.0/24 protocol assignments.
                || (a == 100 && (b & 0xc0) == 64) || (a == 198 && (b & 0xfe) == 18) || a >= 240 || a == 0 || (a == 192 && b == 0 && c == 0)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] & 0xffc0) == 0xfec0 // site-local (deprecated)
                || s[0] == 0x2002 // 6to4: wraps any IPv4 address
                || (s[0] == 0x64 && s[1] == 0xff9b) // NAT64: wraps any IPv4 address
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x3fff && s[1] < 0x1000) // documentation (3fff::/20)
                || (s[0] == 0x2001 && s[1] == 0) // Teredo: wraps any IPv4 address
                || (s[0] == 0x0100 && s[1..4] == [0; 3]) // discard-only
                // IPv4-mapped (::ffff:0:0/96): never a real IPv6 destination.
                || v6.to_ipv4_mapped().is_some()
                || v6.to_ipv4().is_some_and(|v4| s[..6] == [0; 6] && is_local(IpAddr::V4(v4)))
        }
    }
}

/// Hands ureq the addresses already checked by [`fetch`], so the connection
/// goes exactly where the check looked (a second lookup could be answered
/// differently: DNS rebinding).
/// Addresses ureq keeps from a resolver.
const PINNED_MAX: usize = 16;

#[derive(Debug)]
struct Pinned(Vec<std::net::SocketAddr>);

impl ureq::unversioned::resolver::Resolver for Pinned {
    fn resolve(&self, _uri: &ureq::http::Uri, _config: &ureq::config::Config, _timeout: ureq::unversioned::transport::NextTimeout) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut out = self.empty();
        for a in self.0.iter().take(PINNED_MAX) {
            out.push(*a);
        }
        if out.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(out) }
    }
}

/// Sends one request. `method` is GET or POST (`body` only with POST).
/// The host's addresses are looked up first and refused when any is local,
/// so a public name can't be pointed at your router or printer, and the
/// connection goes straight to those addresses (never through a proxy).
/// `owner` is the plugin asking: its name lookups share [`MAX_LOOKUPS`]
/// with other plugins only up to [`MAX_LOOKUPS_PER_PLUGIN`].
pub fn fetch(owner: &str, host: &str, url: &str, method: &str, body: Option<&str>) -> Result<Response, String> {
    let response = fetch_bytes(owner, host, url, method, body, MAX_RESPONSE_BYTES)?;
    let body = String::from_utf8(response.body).map_err(|_| "the response isn't text".to_string())?;
    Ok(Response { status: response.status, body })
}

/// The same HTTPS policy for binary responses. Callers select a fixed host limit.
pub fn fetch_bytes(owner: &str, host: &str, url: &str, method: &str, body: Option<&str>, limit: usize) -> Result<BytesResponse, String> {
    if limit > MAX_IMAGE_BYTES.max(MAX_BINARY_BYTES).max(MAX_RESPONSE_BYTES) {
        return Err("the response limit is too large".into());
    }
    crate::offline::check()?;
    let uri = check_url(url, host)?;
    let method = match method {
        "" | "GET" | "get" => Method::GET,
        "POST" | "post" => Method::POST,
        other => return Err(format!("method {other} isn't allowed (GET or POST)")),
    };
    let body = body.unwrap_or_default();
    if body.len() > MAX_BODY_BYTES {
        return Err(format!("the request body is larger than {MAX_BODY_BYTES} bytes"));
    }
    if method == Method::GET && !body.is_empty() {
        return Err("a GET request has no body".into());
    }
    // One deadline for the lookup and the exchange.
    let started = std::time::Instant::now();
    let name = host.to_string();
    let addresses = resolve_within(TIMEOUT, &LOOKUPS, owner, move || (name.as_str(), HTTPS_PORT).to_socket_addrs().map(Iterator::collect)).map_err(|e| format!("{host}: {e}"))?;
    if addresses.is_empty() || addresses.iter().any(|a| is_local(a.ip())) {
        return Err(format!("{host} points at a local or private address"));
    }
    let left = TIMEOUT.checked_sub(started.elapsed()).filter(|d| !d.is_zero()).ok_or_else(|| format!("{host}: the lookup took too long"))?;
    // No proxy: the connection must go to the addresses checked above (a
    // proxy would resolve the host again itself).
    let config = mandara_install::http::config_builder().timeout_global(Some(left)).max_redirects(0).http_status_as_error(false).proxy(None).build();
    let agent = ureq::Agent::with_parts(config, ureq::unversioned::transport::DefaultConnector::default(), Pinned(addresses));
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::USER_AGENT, concat!("mandara-shell-plugin/", env!("CARGO_PKG_VERSION")))
        .body(body.as_bytes().to_vec())
        .map_err(|e| e.to_string())?;
    let mut response = agent.run(request).map_err(|e| format!("request failed: {e}"))?;
    let status = response.status().as_u16();
    let body = read_body(response.body_mut().as_reader(), limit)?;
    Ok(BytesResponse { status, body })
}

/// Most name lookups running at once, counting ones whose request already
/// gave up on them: the system resolver can't be cancelled, so each keeps
/// its thread until it returns. Past this many a request is refused at
/// once instead of starting another thread.
pub const MAX_LOOKUPS: usize = 4;
/// Most of those one plugin may hold, so a plugin whose host's nameserver
/// stalls can't take every lookup from the others.
pub const MAX_LOOKUPS_PER_PLUGIN: usize = 2;
/// The plugin behind each name lookup running now (at most
/// [`MAX_LOOKUPS`] entries).
struct Lookups(std::sync::Mutex<Vec<String>>);
static LOOKUPS: Lookups = Lookups(std::sync::Mutex::new(Vec::new()));

impl Lookups {
    /// Takes a place for `owner`'s lookup, if the caps leave one.
    fn take(&'static self, owner: &str) -> Result<Place, String> {
        let mut running = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if running.len() >= MAX_LOOKUPS {
            return Err("too many name lookups are waiting; try again".into());
        }
        if running.iter().filter(|o| *o == owner).count() >= MAX_LOOKUPS_PER_PLUGIN {
            return Err("this plugin already has too many name lookups waiting; try again".into());
        }
        running.push(owner.to_string());
        Ok(Place(self, owner.to_string()))
    }
}

/// A running lookup's place, given back when its thread ends, however it
/// ends.
struct Place(&'static Lookups, String);
impl Drop for Place {
    fn drop(&mut self) {
        let mut running = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = running.iter().position(|o| *o == self.1) {
            running.swap_remove(at);
        }
    }
}

/// Runs a blocking name lookup on its own thread and waits at most
/// `limit` for it, so a resolver that hangs never holds a request (and its
/// network slot) past the request's deadline. The lookup's thread ends
/// when the resolver answers; at most [`MAX_LOOKUPS`] run at once, and at
/// most [`MAX_LOOKUPS_PER_PLUGIN`] of them for `owner` (kept in `running`).
fn resolve_within(limit: Duration, running: &'static Lookups, owner: &str, lookup: impl FnOnce() -> std::io::Result<Vec<std::net::SocketAddr>> + Send + 'static) -> Result<Vec<std::net::SocketAddr>, String> {
    let place = running.take(owner)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("mandara-plugin-dns".into())
        .spawn(move || {
            let _place = place;
            let _ = tx.send(lookup());
        })
        .map_err(|e| format!("couldn't look the name up: {e}"))?;
    match rx.recv_timeout(limit) {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => Err("the name lookup took too long".into()),
    }
}

/// First allocation for a body; it grows only as bytes arrive, so a small
/// reply never reserves the full limit.
const BODY_START_BYTES: usize = 16 * 1024;

fn read_body(reader: impl std::io::Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(BODY_START_BYTES.min(limit + 1));
    reader.take((limit + 1) as u64).read_to_end(&mut bytes).map_err(|e| format!("request failed: {e}"))?;
    if bytes.len() > limit {
        return Err(format!("the response was larger than {limit} bytes"));
    }
    Ok(bytes)
}

/// How many bytes `text` takes inside a JSON string (without its quotes):
/// `"` and `\` take two, the short control escapes (`\n`, `\t`…) two and
/// every other control character six (`\u0001`), the rest as they are.
pub fn json_text_len(text: &str) -> usize {
    text.bytes()
        .map(|b| match b {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
            0..=0x1f => 6,
            _ => 1,
        })
        .sum()
}

/// Standard base64 keeps arbitrary file and network bytes inside JSON replies.
pub fn encode_bytes(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The bytes a plugin sent as base64.
pub fn decode_bytes(text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(text.trim()).map_err(|e| format!("that isn't base64: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_must_name_the_granted_host_over_https() {
        assert!(check_url("https://api.example.com/v1/moon?x=1", "api.example.com").is_ok());
        assert!(check_url("https://API.example.com/", "api.example.com").is_ok());
        for bad in ["http://api.example.com/", "https://evil.com/", "https://api.example.com.evil.com/", "https://user:pw@api.example.com/", "https://api.example.com:8443/", "https://api.example.com/#frag", "ftp://api.example.com", "nonsense"] {
            assert!(check_url(bad, "api.example.com").is_err(), "{bad}");
        }
    }

    #[test]
    fn public_images_need_a_public_name_over_https() {
        assert_eq!(check_public_url("https://upload.wikimedia.org/a/b.png?x=1").unwrap(), "upload.wikimedia.org");
        assert_eq!(check_public_url("https://CDN.Example.org/a.png").unwrap(), "cdn.example.org");
        for bad in [
            "http://cdn.example.org/a.png", "https://127.0.0.1/a.png", "https://[::1]/a.png", "https://10.0.0.1/", "https://2130706433/", "https://0x7f.1/", "https://localhost/a.png", "https://printer.local/a.png", "https://nas.lan/", "https://router.home/",
            "https://db.internal/", "https://1.1.1.1/", "https://user:pw@cdn.example.org/", "https://cdn.example.org:8443/a.png", "https://cdn.example.org/a.png#x", "https://-bad.example.org/", "https://single/", "file:///etc/passwd", "nonsense",
        ] {
            assert!(check_public_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn local_and_private_addresses_are_refused() {
        for local in ["127.0.0.1", "10.1.2.3", "192.168.1.1", "172.16.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "198.18.0.1", "224.0.0.1", "240.0.0.1", "::1", "fe80::1", "fd00::1", "::ffff:192.168.1.1", "64:ff9b::a00:1", "2002:c0a8:101::1", "ff02::1", "::127.0.0.1",
            "192.0.0.1", "192.0.0.170", "2001::1", "2001:0:4136:e378::1", "100::1", "100::ffff:1", "3fff::1", "3fff:fff::1", "::ffff:8.8.8.8", "::ffff:1.1.1.1"] {
            assert!(is_local(local.parse().unwrap()), "{local}");
        }
        for public in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111", "192.0.1.1", "2001:4860:4860::8888", "3ffe:1::1"] {
            assert!(!is_local(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn methods_and_bodies_are_bounded_before_any_network_io() {
        assert!(fetch("test", "api.example.com", "https://api.example.com/", "DELETE", None).unwrap_err().contains("DELETE"));
        assert!(fetch("test", "api.example.com", "https://api.example.com/", "GET", Some("x")).unwrap_err().contains("no body"));
        assert!(fetch("test", "api.example.com", "https://api.example.com/", "POST", Some(&"x".repeat(MAX_BODY_BYTES + 1))).unwrap_err().contains("larger"));
        assert!(fetch("test", "api.example.com", "https://localhost/", "GET", None).unwrap_err().contains("only connect"));
    }

    /// A lookup that hangs ends the request at its deadline (its network
    /// slot goes back), and hung lookups are bounded in number.
    #[test]
    fn name_lookups_end_at_the_deadline_and_stay_bounded() {
        // Its own list, so other tests' lookups don't share it.
        static RUNNING: Lookups = Lookups(std::sync::Mutex::new(Vec::new()));
        let addr: std::net::SocketAddr = "93.184.216.34:443".parse().unwrap();
        assert_eq!(resolve_within(Duration::from_secs(5), &RUNNING, "moon", move || Ok(vec![addr])).unwrap(), [addr]);
        assert!(resolve_within(Duration::from_secs(5), &RUNNING, "moon", || Err(std::io::Error::other("no such name"))).unwrap_err().contains("no such name"));
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let hang = || {
            let wait = wait.clone();
            move || {
                let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
                Ok(Vec::new())
            }
        };
        let started = std::time::Instant::now();
        let gave_up = |r: Result<_, String>| r.unwrap_err().contains("too long");
        // One plugin's stalled lookups end at the deadline and hold at
        // most its share: the next one of its own is refused at once.
        for _ in 0..MAX_LOOKUPS_PER_PLUGIN {
            assert!(gave_up(resolve_within(Duration::from_millis(50), &RUNNING, "stalled", hang())));
        }
        assert!(resolve_within(Duration::from_millis(50), &RUNNING, "stalled", hang()).unwrap_err().contains("this plugin"));
        // Another plugin still gets a lookup.
        assert_eq!(resolve_within(Duration::from_secs(5), &RUNNING, "moon", move || Ok(vec![addr])).unwrap(), [addr]);
        // Past the shared cap, everyone waits.
        for owner in ["a", "b"] {
            assert!(gave_up(resolve_within(Duration::from_millis(50), &RUNNING, owner, hang())));
        }
        assert!(resolve_within(Duration::from_millis(50), &RUNNING, "c", hang()).unwrap_err().contains("too many name lookups"));
        assert!(started.elapsed() < Duration::from_secs(5), "every request ended at its deadline");
        for _ in 0..MAX_LOOKUPS {
            let _ = release.send(());
        }
        // Places come back as the lookups end.
        let freed = std::time::Instant::now();
        while !RUNNING.0.lock().unwrap().is_empty() {
            assert!(freed.elapsed() < Duration::from_secs(5), "places are given back");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The escaped length is exactly what serde_json writes.
    #[test]
    fn json_text_length_matches_the_encoder() {
        let all: String = (0u8..=0x7f).map(char::from).chain("é \u{2028} 😀".chars()).collect();
        for text in ["", "plain", "a\"b\\c\n\t\r\u{8}\u{c}", "\u{1}\u{1f}\u{7f}", all.as_str()] {
            assert_eq!(json_text_len(text) + 2, serde_json::to_string(text).unwrap().len(), "{text:?}");
        }
    }

    #[test]
    fn binary_bodies_preserve_non_text_and_enforce_the_limit_without_overreading() {
        let bytes = [0, 255, 128, 10];
        assert_eq!(read_body(bytes.as_slice(), bytes.len()).unwrap(), bytes);
        assert!(read_body(bytes.as_slice(), bytes.len() - 1).unwrap_err().contains("larger"));
        assert_eq!(encode_bytes(&bytes), "AP+ACg==");
        let mut input = std::io::Cursor::new(vec![0; MAX_IMAGE_BYTES * 2]);
        assert!(read_body(&mut input, MAX_IMAGE_BYTES).is_err());
        assert_eq!(input.position(), (MAX_IMAGE_BYTES + 1) as u64);
        assert!(fetch_bytes("test", "example.com", "https://example.com", "GET", None, usize::MAX).is_err());
    }
}
