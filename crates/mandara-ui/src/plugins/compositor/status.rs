//! Inspect filesystem-backed startup state away from the UI thread.

// AI agents: follow the rules for plugin code in docs/performance.md.

use mandara_compositor::CompositorKind;
use mandara_plugins::Output;
use serde_json::json;

/// `managed`: whether Mandara writes this compositor's drop-in now (the
/// plugin is on, "Manage compositor drop-in" is on, and the compositor
/// reads a drop-in at all). `missing_access`: what the compositor doesn't
/// let Mandara see yet, and how to change that (Jay).
pub(super) fn pending(kind: CompositorKind, managed: bool, missing_access: Option<&'static str>) -> Output {
    super::pending(move || {
        let target = kind.target();
        Ok(json!({
            "compositor": kind,
            "managed": managed,
            "user_config": target.user_config(),
            "generated": target.generated_file(),
            "generated_exists": target.generated_file().exists(),
            "included": mandara_config::compositor::include_installed(target),
            "include_line": target.include_line(),
            "hint": missing_access.map(mandara_i18n::tr),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_defers_inspection_and_preserves_the_command_reply() {
        let Output::Pending(reply) = pending(CompositorKind::Cosmic, false, None) else {
            panic!("filesystem inspection must not run in the command handler");
        };
        let body = reply.recv_blocking().unwrap().unwrap();
        let report: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(report["compositor"], "Cosmic");
        assert_eq!(report["managed"], false);
        assert_eq!(report["included"], true, "COSMIC needs no config include");
        assert!(report["user_config"].is_string());
        assert!(report["generated"].is_string());
        assert!(report["generated_exists"].is_boolean());
        assert!(report["include_line"].is_string());
        assert!(report["hint"].is_null());
    }
}
