//! Chooses the greetd transport without tying the UI to one implementation.

use std::io;

use crate::greetd::{DemoGreetd, GreetdSocket, Request, Response, Transport};

pub enum GreeterTransport {
    Demo(DemoGreetd),
    Socket(GreetdSocket),
}

impl Transport for GreeterTransport {
    fn roundtrip(&mut self, request: &Request) -> io::Result<Response> {
        match self {
            Self::Demo(transport) => transport.roundtrip(request),
            Self::Socket(transport) => transport.roundtrip(request),
        }
    }
}

/// Whether this process is the real login screen.
///
/// greetd's socket is authoritative: a greeter started by greetd must never
/// fall back to the deliberately non-authenticating demo, even if the launcher
/// forgot the opt-in flag. The flag still lets a standalone run go live.
fn live_from(opt_in: bool, greetd_socket: bool) -> bool {
    opt_in || greetd_socket
}

pub fn is_live() -> bool {
    live_from(
        std::env::var_os("MANDARA_GREETER_LIVE").is_some(),
        std::env::var_os("GREETD_SOCK").is_some(),
    )
}

/// Live mode requires the opt-in flag or greetd's socket: a stray env var
/// must never make a preview talk to a real daemon.
pub fn from_env(live: bool) -> io::Result<GreeterTransport> {
    if live && is_live() {
        GreetdSocket::from_env().map(GreeterTransport::Socket)
    } else {
        Ok(GreeterTransport::Demo(DemoGreetd::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_opt_in_the_demo_daemon_is_used() {
        assert!(matches!(from_env(true).expect("demo transport"), GreeterTransport::Demo(_)));
        assert!(matches!(from_env(false).expect("demo transport"), GreeterTransport::Demo(_)));
    }

    #[test]
    fn greetd_socket_forces_live_over_the_demo() {
        assert!(!live_from(false, false), "a plain run stays in the demo");
        assert!(live_from(true, false), "the opt-in flag is enough");
        assert!(live_from(false, true), "a greetd-launched process is never the demo");
        assert!(live_from(true, true));
    }
}
