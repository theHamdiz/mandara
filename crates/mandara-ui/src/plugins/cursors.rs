//! Cursor themes: a gallery of open-source cursor themes to install,
//! preview and apply live (Studio → Themes → Cursor and the
//! `cursor list|install|apply|remove` commands, registered with
//! `system_admin`). Opt-in: switched off, Mandara leaves the cursor
//! configuration alone entirely — no cursor lines in the compositor
//! drop-in (`ShellConfig::effective_compositor`), no `~/.icons/default`,
//! no live `setcursor`.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = mandara_config::upgrade::CURSORS_ID;

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Cursor themes"), tk("Install, preview and apply cursor themes, live, with size and hiding options"), None).opt_in(), |_, _, _| PluginInstance::empty());
}
