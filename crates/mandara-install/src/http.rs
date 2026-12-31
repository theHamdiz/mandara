//! Mandara's HTTPS client settings.
//!
//! `ureq` is built without an encryption library of its own: from 3.6 on it
//! would bring AWS-LC, a large C library, beside the `ring` every other part
//! of Mandara uses. An agent without a provider fails at its first HTTPS
//! request, so every agent starts here.

use std::sync::{Arc, OnceLock};

use ureq::config::{Config, ConfigBuilder};
use ureq::tls::TlsConfig;
use ureq::typestate::AgentScope;

/// The encryption every connection of Mandara's uses, made once.
#[expect(deprecated, reason = "the note is about post-quantum key exchange, which needs AWS-LC, a C library built with cmake")]
pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())).clone()
}

/// Settings for a new agent, with `ring` as its encryption. Use this in place
/// of `ureq::Agent::config_builder()`.
pub fn config_builder() -> ConfigBuilder<AgentScope> {
    let tls = TlsConfig::builder().unversioned_rustls_crypto_provider(crypto()).build();
    Config::builder().tls_config(tls)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Settings made elsewhere have no encryption provider: the first HTTPS
    /// request would fail at run time, not while compiling.
    #[test]
    fn every_agent_takes_its_settings_from_here() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let mut folders = vec![root.join("crates")];
        let mut found = Vec::new();
        let made_elsewhere = [["ureq::Agent::", "config_builder()"].concat(), ["ureq::config::Config::", "builder()"].concat(), ["ureq::", "agent()"].concat(), ["ureq::", "get("].concat(), ["ureq::", "post("].concat()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("mandara-install/src/http.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if made_elsewhere.iter().any(|call| text.contains(call.as_str())) {
                        found.push(path);
                    }
                }
            }
        }
        assert!(found.is_empty(), "use `mandara_install::http::config_builder()`: {found:?}");
    }
}
