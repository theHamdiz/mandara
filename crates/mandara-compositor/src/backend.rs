//! The compositor abstraction every Mandara surface talks to.

use std::path::PathBuf;

use anyhow::Result;
use mandara_config::compositor::{BorderColors, CompositorConfig, Emitted, ManagedConfig, Target, emit, existing_chords, write_generated};

use crate::model::{ClientInfo, CompositorEvent, CompositorKind, LiveBind, MonitorInfo, NavigationModel, OverviewStep};

pub trait CompositorBackend: Send + Sync {
    fn kind(&self) -> CompositorKind;

    /// `(major, minor)` of the running compositor, where it reports one
    /// (gates version-specific config such as Niri 26.04's blur).
    fn version(&self) -> Option<(u32, u32)> {
        None
    }

    /// Starts persistent event streams.
    fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent>;

    /// Navigation state per monitor name.
    fn get_navigation_state(&self) -> Result<Vec<(String, NavigationModel)>>;
    fn get_active_client(&self) -> Result<Option<ClientInfo>>;
    fn get_all_clients(&self) -> Result<Vec<ClientInfo>>;
    fn get_monitors(&self) -> Result<Vec<MonitorInfo>>;

    /// Focus a workspace, or view a single MangoWM tag.
    fn select_primary(&self, monitor: &str, id: u32) -> Result<()>;

    /// Moves window focus to the next (`forward`) or previous window on
    /// `monitor`'s active workspace, in the compositor's own order. `false` where it has
    /// no such order: the caller steps through the window list instead.
    fn focus_window_step(&self, _monitor: &str, _forward: bool) -> Result<bool> {
        Ok(false)
    }

    /// MangoWM `toggleview` (composite views); focus elsewhere.
    fn toggle_secondary(&self, monitor: &str, id: u32) -> Result<()>;
    fn move_client_to(&self, client_id: Option<u64>, id: u32) -> Result<()>;
    /// MangoWM `toggletag`; plain move elsewhere.
    fn toggle_client_tag(&self, client_id: Option<u64>, tag: u32) -> Result<()>;
    fn cycle_layout(&self, monitor: &str) -> Result<()>;
    fn dispatch_raw(&self, cmd: &str, args: &[&str]) -> Result<()>;
    fn reload_config(&self) -> Result<()>;

    /// Reloads for a change that leaves the monitors alone. Only Hyprland up
    /// to 0.54 can skip them; everywhere else this is a full reload, so
    /// callers still keep the live arrangement themselves.
    fn reload_config_only(&self) -> Result<()> {
        self.reload_config()
    }

    /// Lets the user pick a window with the pointer and returns its id.
    /// Backends without a picker answer `None`.
    fn pick_window(&self) -> Result<Option<u64>> {
        Ok(None)
    }

    /// Switches to the next keyboard layout. MangoWM's dispatcher by
    /// default; Niri, Hyprland and Umbriel override it with their own
    /// requests.
    fn switch_keyboard_layout(&self) -> Result<()> {
        self.dispatch_raw("switch_keyboard_layout", &[])
    }

    /// Switches to keyboard layout `index` (from 0, in switching order),
    /// `ahead` switches after the active one; `None` when it isn't known
    /// which one is active. A compositor without a request for one layout
    /// is taken there switch by switch.
    fn select_keyboard_layout(&self, index: usize, ahead: Option<usize>) -> Result<()> {
        let Some(ahead) = ahead else { anyhow::bail!("layout {index}: the active layout isn't known") };
        (0..ahead).try_for_each(|_| self.switch_keyboard_layout())
    }

    /// The shortcuts the running compositor holds, where its config can't be
    /// read as a file. Asks the compositor: call it off the UI thread.
    fn live_binds(&self) -> Result<Vec<LiveBind>> {
        Ok(Vec::new())
    }

    /// Whether the compositor captures windows itself
    /// ([`CompositorBackend::capture_window`]): for compositors that report
    /// no window positions to crop by (Niri, for tiled windows). Makes no
    /// request, so it can be asked on the UI thread.
    fn captures_windows(&self) -> bool {
        false
    }

    /// Captures window `id` (the focused one when `None`) with the
    /// compositor's own screenshot, as a PNG at the absolute `path`, and
    /// returns where it was written.
    fn capture_window(&self, _id: Option<u64>, _show_pointer: bool, _path: &std::path::Path) -> Result<std::path::PathBuf> {
        anyhow::bail!("this compositor doesn't capture windows itself")
    }

    /// Window `id` with where it is on the screen right now, for compositors
    /// whose window list leaves that out (Niri, which knows it only for some
    /// windows). `None` when it can't say. Asks the compositor: call it off
    /// the UI thread.
    fn locate_window(&self, _id: u64) -> Result<Option<ClientInfo>> {
        Ok(None)
    }

    /// Closes the compositor's own overview, or moves focus inside it.
    /// Nothing on compositors without one; Niri and Umbriel override it.
    fn overview(&self, _step: OverviewStep) -> Result<()> {
        Ok(())
    }

    /// Applies a cursor theme / size to the cursor the compositor is drawing
    /// right now. Nothing by default: MangoWM and Niri re-read the drop-in's
    /// cursor lines when they reload; Hyprland only reads its `env` lines
    /// for apps started later, so it overrides this with `setcursor`.
    fn apply_cursor(&self, _theme: Option<&str>, _size: Option<u32>) -> Result<()> {
        Ok(())
    }

    /// What the person still has to allow before this compositor shows
    /// Mandara its workspaces and windows, translated by the caller. Makes
    /// no request; `None` while that isn't known.
    fn missing_access(&self) -> Option<&'static str> {
        None
    }

    /// Config dialect this compositor reads.
    fn target(&self) -> Target {
        self.kind().target()
    }

    /// Emits and writes the generated drop-in, skipping binds the user
    /// already owns. Returns the file and the emitter report.
    fn sync_managed_config(&self, config: &CompositorConfig, borders: Option<BorderColors>) -> Result<(PathBuf, Emitted)> {
        write_dropin(self.target(), config, borders, self.version())
    }
}

/// Emits and writes `target`'s drop-in, skipping binds the user already
/// owns (and options the config doctor found `version` rejects). Used by the
/// live sync, `mandara setup` and Studio's Config doctor.
pub fn write_dropin(target: Target, config: &CompositorConfig, borders: Option<BorderColors>, version: Option<(u32, u32)>) -> Result<(PathBuf, Emitted)> {
    if target == Target::Scroll {
        // Which looks it takes decides what is written.
        mandara_config::compositor::scroll_has_blur();
    }
    let managed = ManagedConfig { config, borders, existing_chords: existing_chords(target)?, mandara_bin: mandara_binary(), version, user_autostarts: mandara_config::compositor::user_autostarts(target) };
    let emitted = emit(target, &managed);
    let path = write_generated(target, &emitted)?;
    Ok((path, emitted))
}

/// The command keybinds use to reach Mandara. An installed `mandara` on
/// `PATH` is preferred (it survives upgrades); otherwise the running
/// binary's path — minus the ` (deleted)` suffix Linux appends once the file
/// has been replaced by a rebuild — shell-quoted when needed.
pub fn mandara_binary() -> String {
    // Always an absolute path: the compositor starts the shell (and runs
    // its binds) with the login session's PATH, which often lacks
    // ~/.local/bin even when this shell's PATH has it.
    let on_path = std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join("mandara")).find(|p| p.is_file() && p.is_absolute()));
    let exe = on_path.unwrap_or_else(mandara_config::paths::self_exe).display().to_string();
    if exe == "mandara" {
        return exe;
    }
    if exe.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        exe
    } else {
        format!("'{}'", exe.replace('\'', "'\\''"))
    }
}
