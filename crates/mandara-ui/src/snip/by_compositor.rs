//! Window screenshots the compositor takes itself. Niri reports no position
//! for tiled windows, so Mandara can't crop them out of a screen capture:
//! Niri captures the window into a private file instead, and Mandara reads
//! it back and saves, copies, pipes and announces it like its own captures.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::App;
use mandara_compositor::{CompositorBackend, CompositorKind};
use mandara_config::workflow::ScreenshotSettings;

/// The compositor, when it captures windows itself and Mandara knows no
/// window's position. Makes no request.
pub(crate) fn compositor(cx: &App) -> Option<Arc<dyn CompositorBackend>> {
    let hub = crate::hub::hub(cx).read(cx);
    let compositor = hub.compositor.clone()?;
    let placed = hub.clients.iter().chain(hub.focused.iter()).any(|w| w.geometry.is_some());
    (compositor.captures_windows() && !placed).then_some(compositor)
}

/// The compositor, when it picks the window under the pointer itself (Niri):
/// it alone knows where its tiled windows are, so Mandara's overlay would
/// have nothing to highlight. Makes no request.
pub(crate) fn picker(cx: &App) -> Option<Arc<dyn CompositorBackend>> {
    crate::hub::hub(cx).read(cx).compositor.clone().filter(|compositor| compositor.kind() == CompositorKind::Niri)
}

/// Picks a window with the compositor's own pointer pick, then captures it
/// by id and delivers it like any other screenshot. The pick waits for a
/// click, far longer than an IPC reply lives, so the work runs detached:
/// the finished capture is announced like any other (a cancelled pick says
/// nothing).
pub(crate) fn pick(compositor: Arc<dyn CompositorBackend>, cx: &mut App) {
    let shot = ScreenshotSettings::from_plugins(&crate::state::config(cx).read(cx).get().plugins);
    cx.spawn(async move |cx| {
        let result: Result<Option<String>, String> = cx
            .background_executor()
            .spawn(async move {
                match capture_picked(compositor.as_ref(), shot.cursor)? {
                    // Niri copies the capture itself, so the result always counts as
                    // copied - the same effective flag the direct window path uses.
                    Some(image) => mandara_services::screenshot::deliver_with(&image, &shot, shot.save, true).map(|result| Some(mandara_services::screenshot::describe(&result))),
                    None => Ok(None),
                }
            })
            .await;
        cx.update(|cx| match result {
            Ok(Some(message)) => super::report(Ok(message), cx),
            Ok(None) => {}
            Err(err) => super::report(Err(err), cx),
        });
    })
    .detach();
}

/// Where the compositor writes the capture for Mandara to read: a private
/// folder of the session's runtime directory, removed with the value.
fn scratch() -> Result<tempfile::TempDir, String> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    tempfile::Builder::new().prefix("mandara-window-").tempdir_in(base).map_err(|e| e.to_string())
}

/// Captures window `id` (the focused one when `None`). Blocks: call it on
/// a worker.
pub(crate) fn capture(compositor: &dyn CompositorBackend, id: Option<u64>, pointer: bool) -> Result<image::RgbaImage, String> {
    let dir = scratch()?;
    let path = dir.path().join("window.png");
    compositor.capture_window(id, pointer, &path).map_err(|e| format!("{e:#}"))?;
    let image = image::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(image.into_rgba8())
}

/// Captures the window the user picks with the pointer, or `None` when the
/// pick is cancelled. Blocks: call it on a worker.
pub(crate) fn capture_picked(compositor: &dyn CompositorBackend, pointer: bool) -> Result<Option<image::RgbaImage>, String> {
    let Some(id) = compositor.pick_window().map_err(|e| format!("{e:#}"))? else {
        return Ok(None);
    };
    capture(compositor, Some(id), pointer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;

    use anyhow::Result;
    use mandara_compositor::{ClientInfo, CompositorEvent, MonitorInfo, NavigationModel};

    /// Writes a 3×2 PNG where it is asked to, or fails.
    struct Shooter { asked: Mutex<Option<(Option<u64>, bool, PathBuf)>>, fail: bool, picked: Option<u64> }
    impl CompositorBackend for Shooter {
        fn kind(&self) -> CompositorKind { CompositorKind::Niri }
        fn captures_windows(&self) -> bool { true }
        fn pick_window(&self) -> Result<Option<u64>> { Ok(self.picked) }
        fn capture_window(&self, id: Option<u64>, pointer: bool, path: &Path) -> Result<PathBuf> {
            *self.asked.lock().unwrap() = Some((id, pointer, path.to_path_buf()));
            if self.fail { anyhow::bail!("niri said no"); }
            image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255])).save(path)?;
            Ok(path.to_path_buf())
        }
        fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent> { unreachable!() }
        fn get_navigation_state(&self) -> Result<Vec<(String, NavigationModel)>> { unreachable!() }
        fn get_active_client(&self) -> Result<Option<ClientInfo>> { unreachable!() }
        fn get_all_clients(&self) -> Result<Vec<ClientInfo>> { unreachable!() }
        fn get_monitors(&self) -> Result<Vec<MonitorInfo>> { unreachable!() }
        fn select_primary(&self, _: &str, _: u32) -> Result<()> { unreachable!() }
        fn toggle_secondary(&self, _: &str, _: u32) -> Result<()> { unreachable!() }
        fn move_client_to(&self, _: Option<u64>, _: u32) -> Result<()> { unreachable!() }
        fn toggle_client_tag(&self, _: Option<u64>, _: u32) -> Result<()> { unreachable!() }
        fn cycle_layout(&self, _: &str) -> Result<()> { unreachable!() }
        fn dispatch_raw(&self, _: &str, _: &[&str]) -> Result<()> { unreachable!() }
        fn reload_config(&self) -> Result<()> { unreachable!() }
    }

    #[test]
    fn the_compositors_capture_is_read_and_its_folder_removed() {
        let shooter = Shooter { asked: Mutex::default(), fail: false, picked: None };
        let image = capture(&shooter, Some(4), true).unwrap();
        assert_eq!((image.dimensions(), image.get_pixel(2, 1).0), ((3, 2), [1, 2, 3, 255]));
        let (id, pointer, path) = shooter.asked.lock().unwrap().take().unwrap();
        assert_eq!((id, pointer), (Some(4), true));
        assert!(path.is_absolute(), "niri refuses relative paths");
        assert!(!path.parent().unwrap().exists(), "the private folder is gone");
    }

    #[test]
    fn a_refused_capture_says_why_and_leaves_nothing() {
        let shooter = Shooter { asked: Mutex::default(), fail: true, picked: None };
        assert_eq!(capture(&shooter, None, false).unwrap_err(), "niri said no");
        let (_, _, path) = shooter.asked.lock().unwrap().take().unwrap();
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn a_picked_window_is_captured_by_id() {
        let shooter = Shooter { asked: Mutex::default(), fail: false, picked: Some(4) };
        let image = capture_picked(&shooter, true).unwrap().expect("the pick was made");
        assert_eq!(image.dimensions(), (3, 2));
        let (id, pointer, _) = shooter.asked.lock().unwrap().take().unwrap();
        assert_eq!((id, pointer), (Some(4), true));
    }

    #[test]
    fn a_cancelled_pick_captures_nothing() {
        let shooter = Shooter { asked: Mutex::default(), fail: false, picked: None };
        assert!(capture_picked(&shooter, true).unwrap().is_none());
        assert!(shooter.asked.lock().unwrap().is_none(), "no capture was asked for");
    }
}
