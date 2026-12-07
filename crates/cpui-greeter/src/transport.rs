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

/// Live mode requires both the opt-in flag and greetd's socket: a stray env
/// var must never make a preview talk to a real daemon.
pub fn from_env(live: bool) -> io::Result<GreeterTransport> {
    if live && std::env::var_os("MANDARA_GREETER_LIVE").is_some() {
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
}
