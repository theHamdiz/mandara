//! Boundary for live settings preview to the running shell.
//!
//! The GPUI Studio mirrors every edit over IPC. This first slice keeps the same
//! seam so the registry port can send real commands without changing the UI.

/// Sends one setting change to the running shell.
pub trait Preview {
    fn setting(&mut self, pointer: &str, value: &str);
}

/// Used until the IPC bridge is ported: no shell is required to open Studio.
#[derive(Default)]
pub struct NoopPreview;

impl Preview for NoopPreview {
    fn setting(&mut self, _pointer: &str, _value: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_preview_needs_no_running_shell() {
        let mut preview = NoopPreview;
        preview.setting("/bar/height", "30");
    }
}
