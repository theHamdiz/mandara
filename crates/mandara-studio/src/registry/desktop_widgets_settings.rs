//! Studio → Desktop → Widgets: the widget list's own settings
//! (`[desktop.widgets]`). Each widget's look and place are edited on the tab
//! itself (`app/desktop_widgets_page.rs`); these apply to the whole list.

use mandara_i18n::tk;
use serde_json::Value;

use super::{Control::Toggle, Section::Desktop, Setting, sd};

/// The settings' group on the tab (and in search results).
pub const WIDGETS: &str = tk("Widgets");

pub(super) fn entries() -> Vec<Setting> {
    vec![sd(
        Desktop,
        WIDGETS,
        "/desktop/widgets/animate_while_covered",
        tk("Animate while covered"),
        tk("Keep the widgets and their visualizers moving while tiled or fullscreen windows cover the desktop; off saves the GPU while they can't be seen"),
        Toggle,
        Value::from(false),
    )]
}
