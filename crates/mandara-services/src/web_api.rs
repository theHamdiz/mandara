//! Bounded JSON requests for opt-in integrations. Authenticated requests
//! never follow redirects or put their credentials in the address.

use std::io::Read as _;
use std::time::Duration;

use mandara_i18n::{t, tf};
use serde_json::Value;
use ureq::http::{HeaderValue, Method, Request, header};

use crate::credentials::Secret;

/// Integration responses are summaries, not unbounded downloads.
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Enough for a translation or entity action, with room for UTF-8 and JSON.
const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// No integration can hold a foreground action open indefinitely.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Accept HTTP(S) addresses without embedded user credentials.
pub fn web_url(value: &str) -> bool {
    value.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str().is_some_and(|scheme| scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && uri.host().is_some_and(|host| !host.is_empty())
            && !uri.authority().is_some_and(|authority| authority.as_str().contains('@'))
    })
}

/// Keep a reverse proxy's path while refusing query strings and fragments
/// in a server base. Each integration supplies its own fixed endpoint.
pub fn endpoint(server: &str, path: &str) -> Result<String, String> {
    let server = server.trim().trim_end_matches('/');
    if !web_url(server) || server.contains(['?', '#']) {
        return Err(t("Use a server address without a password, query or fragment").into());
    }
    Ok(format!("{server}/{path}"))
}

pub enum Authorization<'a> { Bearer(&'a Secret), DeepL(&'a Secret) }

impl Authorization<'_> {
    /// Mark the authorization header sensitive so request diagnostics redact its value.
    fn header(&self) -> Result<HeaderValue, String> {
        let (scheme, secret) = match self { Self::Bearer(secret) => ("Bearer", secret), Self::DeepL(secret) => ("DeepL-Auth-Key", secret) };
        let value = zeroize::Zeroizing::new(format!("{scheme} {}", secret.expose()));
        let mut header = HeaderValue::from_str(&value).map_err(|_| t("The API key cannot be used in a request").to_string())?;
        header.set_sensitive(true);
        Ok(header)
    }
}

#[derive(Clone)]
pub struct Client { agent: ureq::Agent }

/// Keep HTTP status separate from translated transport errors.
#[derive(Debug)]
pub struct Error { pub status: Option<u16>, message: String }

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.message) }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Self { Self { status: None, message } }
}

impl From<Error> for String {
    fn from(error: Error) -> Self { error.message }
}

pub trait Transport {
    fn json(&self, method: Method, url: &str, body: Option<&Value>, auth: Option<Authorization<'_>>) -> Result<Value, Error>;
}

impl Default for Client {
    fn default() -> Self {
        Self { agent: mandara_install::http::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).max_redirects(0).http_status_as_error(false).build().into() }
    }
}

impl Transport for Client {
    /// Check offline mode and request policy before starting bounded HTTP work.
    fn json(&self, method: Method, url: &str, body: Option<&Value>, auth: Option<Authorization<'_>>) -> Result<Value, Error> {
        crate::offline::check()?;
        self.send_online(Self::request(method, url, body, auth)?)
    }
}

impl Client {
    /// Validate the destination and bound the JSON body before any network I/O.
    pub(crate) fn request(method: Method, url: &str, body: Option<&Value>, auth: Option<Authorization<'_>>) -> Result<Request<Vec<u8>>, String> {
        if !web_url(url) { return Err(t("Use an http:// or https:// server address without a password").into()); }
        if (auth.is_some() || body.is_some_and(|value| value.get("api_key").is_some())) && !encrypted_or_local(url) {
            return Err(t("Use an https:// address, or a local IP address, when sending an API key").into());
        }
        let body = body.map(serde_json::to_vec).transpose().map_err(|_| t("Could not prepare the request").to_string())?.unwrap_or_default();
        if body.len() > MAX_REQUEST_BYTES { return Err(t("This request is too large").into()); }
        let mut request = Request::builder().method(method).uri(url)
            .header(header::USER_AGENT, concat!("mandara-shell/", env!("CARGO_PKG_VERSION")))
            .header(header::ACCEPT, "application/json").header(header::CONTENT_TYPE, "application/json");
        if let Some(auth) = auth { request = request.header(header::AUTHORIZATION, auth.header()?); }
        request.body(body).map_err(|_| t("Could not prepare the request").to_string())
    }

    /// Read bounded JSON while preserving HTTP status separately from translated errors.
    fn send_online(&self, request: Request<Vec<u8>>) -> Result<Value, Error> {
        let mut response = self.agent.run(request).map_err(|error| unanswered(&error))?;
        let status = response.status();
        Self::check_status(status)?;
        let mut bytes = Vec::new();
        response.body_mut().as_reader().take((MAX_RESPONSE_BYTES + 1) as u64).read_to_end(&mut bytes)
            .map_err(|error| unanswered(&error.into()))?;
        if bytes.len() > MAX_RESPONSE_BYTES { return Err(t("The server's response was too large").to_string().into()); }
        if bytes.is_empty() { return Ok(Value::Null); }
        serde_json::from_slice(&bytes).map_err(|_| t("The server did not return valid JSON").to_string().into())
    }

    pub(crate) fn check_status(status: ureq::http::StatusCode) -> Result<(), Error> {
        if status.is_redirection() {
            return Err(
                t("The server redirected this request; enter its final address in Studio")
                    .to_string()
                    .into(),
            );
        }
        if !status.is_success() {
            return Err(Error {
                status: Some(status.as_u16()),
                message: match status.as_u16() {
                    401 | 403 => t("The server rejected the API key").into(),
                    429 => t("The server is receiving too many requests; try again later").into(),
                    status => {
                        tf("Server replied with HTTP {status}", &[("status", &status)]).to_string()
                    }
                },
            });
        }
        Ok(())
    }
}

/// How the standard library words a failed name lookup.
const LOOKUP_FAILED: &str = "failed to lookup address";

/// Why no answer came, in words a person can act on. What the system said
/// goes to the log.
pub(crate) fn unanswered(error: &ureq::Error) -> String {
    use std::io::ErrorKind;
    // Some of them quote the address, which can hold a key or a house's own
    // server.
    match error {
        ureq::Error::BadUri(_) | ureq::Error::RequireHttpsOnly(_) | ureq::Error::ConnectProxyFailed(_) => tracing::debug!("a request couldn't be sent"),
        other => tracing::debug!("a server didn't answer: {other}"),
    }
    match error {
        ureq::Error::ConnectionFailed => t("Nothing answered at that address. Is the server running?").into(),
        ureq::Error::HostNotFound => t("That address can't be found. Check it, and your connection.").into(),
        ureq::Error::StatusCode(status) => tf("Server replied with HTTP {status}", &[("status", status)]),
        ureq::Error::Timeout(_) => t("The server took too long to answer.").into(),
        ureq::Error::Io(io) => match io.kind() {
            ErrorKind::ConnectionRefused | ErrorKind::HostUnreachable | ErrorKind::AddrNotAvailable => t("Nothing answered at that address. Is the server running?").into(),
            ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown => t("There is no connection to the network.").into(),
            ErrorKind::TimedOut | ErrorKind::WouldBlock => t("The server took too long to answer.").into(),
            // A name that doesn't resolve comes as an error of its own kind.
            _ if io.to_string().contains(LOOKUP_FAILED) => t("That address can't be found. Check it, and your connection.").into(),
            _ => t("The connection to the server broke off. Try again.").into(),
        },
        _ => t("The server couldn't be asked. Check its address and try again.").into(),
    }
}

/// Local HTTP uses literal private/loopback addresses. DNS names require
/// HTTPS so their resolution cannot turn a local exception into a remote one.
fn encrypted_or_local(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else { return false; };
    if uri.scheme_str().is_some_and(|scheme| scheme.eq_ignore_ascii_case("https")) { return true; }
    if !uri.scheme_str().is_some_and(|scheme| scheme.eq_ignore_ascii_case("http")) { return false; }
    let Some(host) = uri.host() else { return false; };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") { return true; }
    match host.parse::<std::net::IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::net::TcpListener;

    use super::*;

    /// Both credential formats keep the key out of URLs and mark authorization as sensitive.
    #[test]
    fn a_server_that_does_not_answer_is_told_in_words() {
        use std::io::{Error as Io, ErrorKind};
        let io = |kind| unanswered(&ureq::Error::Io(Io::from(kind)));
        assert_eq!(io(ErrorKind::ConnectionRefused), t("Nothing answered at that address. Is the server running?"));
        assert_eq!(io(ErrorKind::TimedOut), t("The server took too long to answer."));
        assert_eq!(io(ErrorKind::NetworkUnreachable), t("There is no connection to the network."));
        assert_eq!(unanswered(&ureq::Error::HostNotFound), t("That address can't be found. Check it, and your connection."));
        let lookup = Io::other("failed to lookup address information: Name or service not known");
        assert_eq!(unanswered(&ureq::Error::Io(lookup)), t("That address can't be found. Check it, and your connection."));
        for error in [ureq::Error::BadUri("https://key@example.org".into()), ureq::Error::Io(Io::from(ErrorKind::ConnectionReset)), ureq::Error::ConnectionFailed, ureq::Error::HostNotFound, ureq::Error::Io(Io::from_raw_os_error(111))] {
            let said = unanswered(&error);
            assert!(!said.contains("os error") && !said.contains("example.org") && !said.contains("io:"), "{said}");
        }
    }

    #[test]
    fn request_headers_hide_the_key_and_keep_it_out_of_the_url() {
        let secret = Secret::new("fixture-private-key".into()).unwrap();
        for auth in [Authorization::Bearer(&secret), Authorization::DeepL(&secret)] {
            let request = Client::request(Method::POST, "https://example.org/api", Some(&serde_json::json!({"text":"hello"})), Some(auth)).unwrap();
            assert!(!format!("{:?}", request.headers()).contains(secret.expose()));
            assert!(!request.uri().to_string().contains(secret.expose()));
            assert!(request.headers()[header::AUTHORIZATION].is_sensitive());
        }
    }

    /// URL and payload validation rejects unsafe requests before opening a connection.
    #[test]
    fn invalid_addresses_and_oversized_input_are_rejected_before_io() {
        for url in ["file:///tmp/data", "https://user:password@example.org", "localhost:8123", "https://"] {
            assert!(Client::request(Method::GET, url, None, None).is_err());
        }
        let large = serde_json::json!({"text": "x".repeat(MAX_REQUEST_BYTES)});
        assert!(Client::request(Method::POST, "https://example.org", Some(&large), None).is_err());
        assert_eq!(endpoint("https://example.org/proxy/", "api/states").unwrap(), "https://example.org/proxy/api/states");
        for server in ["https://example.org?key=secret", "https://example.org/#fragment", "file:///tmp"] {
            assert!(endpoint(server, "api/states").is_err());
        }
    }

    /// Credentialed HTTP is limited to explicitly local destinations, including mapped IPv6.
    #[test]
    fn api_keys_require_https_or_a_literal_local_destination() {
        let secret = Secret::new("fixture-key".into()).unwrap();
        let body = serde_json::json!({"api_key":"fixture-key"});
        for url in ["http://example.org/api", "http://8.8.8.8/api", "http://localhost.example.org/api", "http://[::ffff:8.8.8.8]/api", "http://[2001:4860:4860::8888]/api"] {
            assert!(Client::request(Method::POST, url, None, Some(Authorization::Bearer(&secret))).is_err(), "{url}");
            assert!(Client::request(Method::POST, url, Some(&body), None).is_err(), "{url}");
            assert!(Client::request(Method::GET, url, None, None).is_ok(), "an anonymous request: {url}");
        }
        for url in ["https://example.org/api", "http://localhost:8123/api", "http://127.0.0.1/api", "http://192.168.1.10/api", "http://10.0.0.2/api", "http://172.16.0.2/api", "http://169.254.1.2/api", "http://[::1]/api", "http://[fd00::1]/api", "http://[fe80::1]/api", "http://[::ffff:192.168.1.10]/api"] {
            assert!(Client::request(Method::POST, url, None, Some(Authorization::Bearer(&secret))).is_ok(), "{url}");
            assert!(Client::request(Method::POST, url, Some(&body), None).is_ok(), "{url}");
        }
    }

    /// HTTP status remains typed even when its user-facing error text changes.
    #[test]
    fn response_status_survives_translation_without_parsing_its_message() {
        for status in [404, 401, 503] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/api", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    assert_eq!(stream.read(&mut byte).unwrap(), 1);
                    bytes.extend(byte);
                }
                write!(stream, "HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            });
            let client = Client { agent: mandara_install::http::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).http_status_as_error(false).proxy(None).build().into() };
            let error = client.send_online(Client::request(Method::GET, &url, None, None).unwrap()).unwrap_err();
            assert_eq!(error.status, Some(status));
            assert!(!String::from(error).is_empty());
            server.join().unwrap();
        }
    }

    /// A redirect must not forward an API key to another endpoint.
    #[test]
    fn redirects_never_forward_an_authenticated_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0; 1024];
            while !buffer.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).unwrap();
                assert_ne!(n, 0);
                buffer.extend_from_slice(&chunk[..n]);
            }
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let secret = Secret::new("fixture-key".into()).unwrap();
        let client = Client { agent: mandara_install::http::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).max_redirects(0).http_status_as_error(false).proxy(None).build().into() };
        let request = Client::request(Method::GET, &url, None, Some(Authorization::Bearer(&secret))).unwrap();
        assert!(String::from(client.send_online(request).unwrap_err()).contains("redirected"));
        server.join().unwrap();
    }
}
