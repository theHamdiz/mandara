//! Stash on the shell surface: the edge catchers and the shake detector.
//!
//! **Edge catchers** are hairline strips in the shell surface's input region
//! (no surface of their own) along the edges you enabled in Studio. Wayland
//! has no "drags only" input region, so a strip takes clicks too; it is two
//! logical pixels thick (`CATCHER_THICKNESS_PX`), leaves a gap at each end
//! (wider at hot corners),
//! skips stretches shared with another output, is never drawn on an edge
//! another feature uses (`mandara_config::stash::catcher_states`) and is
//! gone while a fullscreen window shows on that output. A drag reaching a
//! strip springs a shelf open there, under the pointer, and the drop lands
//! in it; dropping on the strip itself lands there too.
//!
//! **Shake**: [`shake_hook`] follows the pointer events a surface already
//! receives (motion, and drags over it) with a cheap pure detector
//! ([`mandara_core::shake`]); nothing is registered while shaking is off.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, DragMoveEvent, ExternalData, ExternalPaths, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Styled, Window, canvas, div, px};
use mandara_config::stash::{self as cfg_stash, Rect, ScreenEdge};
use mandara_core::InputMaskRegistry;
use mandara_core::shake::ShakeDetector;

use super::{Origin, running};

/// One spring per edge and drag: a second arrival this soon is the same drag.
const SPRING_COOLDOWN: Duration = Duration::from_millis(1500);

thread_local! {
    /// Output names handed to shake hooks and catcher strips.
    static NAMES: RefCell<Vec<gpui::SharedString>> = const { RefCell::new(Vec::new()) };
    /// Shake detectors, one per window that feeds them, alongside their reset epoch.
    static DETECTORS: RefCell<Vec<(gpui::WindowId, ShakeDetector, u64)>> = const { RefCell::new(Vec::new()) };
    /// When each edge last sprang a shelf.
    static SPRUNG: RefCell<[Option<Instant>; 4]> = const { RefCell::new([None; 4]) };
    /// The strips worked out for each output, with what they depend on.
    static STRIPS: RefCell<Vec<Strips>> = const { RefCell::new(Vec::new()) };
}

/// The output's name, shared (no copy per render).
fn shared_name(monitor: &str) -> gpui::SharedString {
    NAMES.with_borrow_mut(|names| match names.iter().find(|n| n.as_ref() == monitor) {
        Some(n) => n.clone(),
        None => {
            let n: gpui::SharedString = monitor.to_string().into();
            names.push(n.clone());
            n
        }
    })
}

/// Catcher strips with every input they were worked out from (the config
/// snapshot by identity, the output, its surface and the output layout).
struct Strips {
    /// Weak: keeps the snapshot's address from being reused while cached.
    config: std::sync::Weak<mandara_config::ShellConfig>,
    monitor: String,
    surface: (f32, f32),
    outputs: Vec<mandara_core::OutputGeometry>,
    rects: EdgeRects,
}

type EdgeRects = smallvec::SmallVec<[(ScreenEdge, Rect); 4]>;

/// The strips kept for `monitor`, when everything they came from holds.
fn kept(strips: &[Strips], config: &std::sync::Arc<mandara_config::ShellConfig>, monitor: &str, surface: (f32, f32), outputs: &[mandara_core::OutputGeometry]) -> Option<EdgeRects> {
    strips
        .iter()
        .find(|s| s.monitor == monitor)
        .filter(|s| std::ptr::eq(s.config.as_ptr(), std::sync::Arc::as_ptr(config)) && s.surface == surface && s.outputs == outputs)
        .map(|s| s.rects.clone())
}

/// Keeps `new` in place of its output's older strips; those of outputs that
/// are gone go too.
fn keep(strips: &mut Vec<Strips>, new: Strips) {
    strips.retain(|s| s.monitor != new.monitor && new.outputs.iter().any(|o| o.name == s.monitor));
    strips.push(new);
}

/// The catcher strips of `monitor`'s shell surface (`surface`: its logical
/// size), each in the input region, springing a shelf on a drag.
pub fn catchers(monitor: &str, surface: (f32, f32), mask: &InputMaskRegistry, cx: &mut App) -> Vec<AnyElement> {
    if !running(cx) {
        return Vec::new();
    }
    let cfg = crate::state::config(cx).read(cx).snapshot();
    // Most renders end here: no catcher switched on (a borrowed read).
    if !cfg_stash::edge_flags(&cfg).iter().any(|on| *on) {
        return Vec::new();
    }
    // Never over a fullscreen game or video.
    if cx.try_global::<crate::hub::GlobalHub>().is_some_and(|hub| crate::bar::autohide::coverage(hub.0.read(cx), monitor).1) {
        return Vec::new();
    }
    let Some(outputs) = cx.try_global::<crate::overlays::Outputs>().map(|o| &o.0) else { return Vec::new() };
    // Strips are worked out once per output, config, output layout and
    // surface size.
    let hit = STRIPS.with_borrow(|s| kept(s, &cfg, monitor, surface, outputs));
    let rects = match hit {
        Some(rects) => rects,
        None => {
            let ctx = super::edge_context(cx);
            let active = cfg_stash::catcher_states(&cfg, ctx).map(|s| s.is_active());
            let layout: Vec<Rect> = outputs.iter().filter(|o| o.has_size()).map(|o| Rect::new(o.x as f32, o.y as f32, o.width as f32, o.height as f32)).collect();
            let here = outputs.iter().find(|o| o.name == monitor).map_or(Rect::new(0.0, 0.0, surface.0, surface.1), |o| Rect::new(o.x as f32, o.y as f32, surface.0, surface.1));
            let rects = cfg_stash::catcher_rects(here, &layout, active, |c| cfg_stash::corner_gap(&cfg, c, ctx));
            tracing::info!("stash: edge catchers on {monitor}: {:?}", rects.iter().map(|(e, r)| (e.id(), r.x, r.y, r.w, r.h)).collect::<Vec<_>>());
            let outputs = outputs.clone();
            STRIPS.with_borrow_mut(|s| keep(s, Strips { config: std::sync::Arc::downgrade(&cfg), monitor: monitor.to_string(), surface, outputs, rects: rects.clone() }));
            rects
        }
    };
    let monitor = shared_name(monitor);
    rects
        .into_iter()
        .map(|(edge, r)| {
            let (m1, m2, m3, m4) = (monitor.clone(), monitor.clone(), monitor.clone(), monitor.clone());
            div()
                .id(("stash-catcher", edge.index()))
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .on_drag_move::<ExternalPaths>(move |e: &DragMoveEvent<ExternalPaths>, _, cx| arrive(&m1, edge, e.bounds.contains(&e.event.position), e.event.position, cx))
                .on_drag_move::<ExternalData>(move |e: &DragMoveEvent<ExternalData>, _, cx| arrive(&m2, edge, e.bounds.contains(&e.event.position), e.event.position, cx))
                .on_drop(move |paths: &ExternalPaths, window, cx| {
                    if let Some(id) = shelf_for_drop(&m3, edge, window, cx) {
                        super::drop_paths(id, paths, None, cx);
                    }
                })
                .on_drop(move |data: &ExternalData, window, cx| {
                    if let Some(id) = shelf_for_drop(&m4, edge, window, cx) {
                        super::drop_data(id, data, None, cx);
                    }
                })
                .child(mask.region())
                .into_any_element()
        })
        .collect()
}

/// A drag moved over a catcher: the first arrival springs a shelf there.
fn arrive(monitor: &str, edge: ScreenEdge, inside: bool, at: gpui::Point<gpui::Pixels>, cx: &mut App) {
    if !inside {
        return;
    }
    let now = Instant::now();
    let fresh = SPRUNG.with_borrow_mut(|s| {
        let slot = &mut s[edge.index()];
        if slot.is_some_and(|t| now.duration_since(t) < SPRING_COOLDOWN) {
            return false;
        }
        *slot = Some(now);
        true
    });
    if fresh {
        tracing::info!("stash: a drag reached the {} edge of {monitor}", edge.id());
        super::new_shelf(Some(monitor.to_string()), Some((f32::from(at.x), f32::from(at.y))), Origin::Edge(edge), cx);
    }
}

/// The shelf a drop on the strip itself goes to: the one it just sprang,
/// else a new one there.
fn shelf_for_drop(monitor: &str, edge: ScreenEdge, window: &Window, cx: &mut App) -> Option<u64> {
    let latest = super::entity_ref(cx).and_then(|e| {
        let s = e.read(cx);
        s.state.shelves.iter().rev().find(|sh| s.ui.get(&sh.id).is_some_and(|u| u.origin == Some(Origin::Edge(edge)))).map(|sh| sh.id)
    });
    latest.or_else(|| {
        let at = window.mouse_position();
        super::new_shelf(Some(monitor.to_string()), Some((f32::from(at.x), f32::from(at.y))), Origin::Edge(edge), cx)
    })
}

/// Follows pointer motion on this window for the shake gesture: `monitor`
/// is its output, `origin` where the window sits on it.
pub fn shake_hook(monitor: &str, origin: (f32, f32)) -> Option<impl IntoElement> {
    mandara_core::shake::current_tuning()?;
    let monitor = shared_name(monitor);
    Some(
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let m1 = monitor.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Capture {
                        let allowed = mandara_core::shake::can_feed_pointer(e.pressed_button.is_some(), cx.has_active_drag());
                        if allowed {
                            feed_point(&m1, origin, f32::from(e.position.x), f32::from(e.position.y), window, cx);
                        } else {
                            reset_window(window.window_handle().window_id());
                        }
                    }
                });
                let m2 = monitor.clone();
                window.on_mouse_event(move |e: &gpui::FileDropEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    match e {
                        gpui::FileDropEvent::Entered { position, .. }
                        | gpui::FileDropEvent::DataEntered { position, .. }
                        | gpui::FileDropEvent::Pending { position } => {
                            feed_point(&m2, origin, f32::from(position.x), f32::from(position.y), window, cx);
                        }
                        gpui::FileDropEvent::Exited
                        | gpui::FileDropEvent::Ended
                        | gpui::FileDropEvent::Delivered
                        | gpui::FileDropEvent::Submit { .. } => {
                            reset_window(window.window_handle().window_id());
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0(),
    )
}

fn step_detector(det: &mut ShakeDetector, det_epoch: &mut u64, global_epoch: u64, allowed: bool, x: f32, y: f32, now: Instant, tuning: &mandara_core::shake::ShakeTuning) -> bool {
    if !allowed {
        *det_epoch = global_epoch;
        det.reset();
        return false;
    }
    if *det_epoch != global_epoch {
        *det_epoch = global_epoch;
        det.reset();
    }
    det.feed(x, y, now, tuning)
}

fn reset_window(id: gpui::WindowId) {
    let global_epoch = mandara_core::shake::reset_epoch();
    DETECTORS.with_borrow_mut(|d| {
        if let Some((_, det, epoch)) = d.iter_mut().find(|(w, _, _)| *w == id) {
            *epoch = global_epoch;
            det.reset();
        }
    });
}

fn feed_point(monitor: &str, origin: (f32, f32), x: f32, y: f32, window: &Window, cx: &mut App) {
    let Some(tuning) = mandara_core::shake::current_tuning() else { return };
    let id = window.window_handle().window_id();
    let global_epoch = mandara_core::shake::reset_epoch();
    let fired = DETECTORS.with_borrow_mut(|d| {
        let at = match d.iter().position(|(w, _, _)| *w == id) {
            Some(at) => at,
            None => {
                // Detectors of closed windows go (a handful at most).
                d.retain(|(w, _, _)| cx.windows().iter().any(|h| h.window_id() == *w));
                d.push((id, ShakeDetector::new(), global_epoch));
                d.len() - 1
            }
        };
        let (_, det, epoch) = &mut d[at];
        step_detector(det, epoch, global_epoch, true, x, y, Instant::now(), &tuning)
    });
    if fired {
        super::shake_at(monitor, (origin.0 + x, origin.1 + y), cx);
    }
}

/// Forgets every shake detector (Stash stopped).
pub fn reset() {
    DETECTORS.with_borrow_mut(|d| {
        d.clear();
        d.shrink_to_fit();
    });
    STRIPS.with_borrow_mut(|s| {
        s.clear();
        s.shrink_to_fit();
    });
    NAMES.with_borrow_mut(|n| {
        n.clear();
        n.shrink_to_fit();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two outputs keep their own strips; a changed layout or a replaced
    /// config works them out again, and an unplugged output's go.
    #[test]
    fn each_output_keeps_its_strips() {
        use std::sync::Arc;
        let config = Arc::new(mandara_config::ShellConfig::default());
        let output = |name: &str| mandara_core::OutputGeometry { name: name.into(), width: 1920, height: 1080, ..Default::default() };
        let both = [output("DP-1"), output("DP-2")];
        let surface = (1920.0, 1080.0);
        let strips = |monitor: &str, outputs: &[mandara_core::OutputGeometry]| Strips { config: Arc::downgrade(&config), monitor: monitor.into(), surface, outputs: outputs.to_vec(), rects: EdgeRects::new() };
        let mut all = Vec::new();
        keep(&mut all, strips("DP-1", &both));
        keep(&mut all, strips("DP-2", &both));
        for _ in 0..2 {
            assert!(kept(&all, &config, "DP-1", surface, &both).is_some());
            assert!(kept(&all, &config, "DP-2", surface, &both).is_some());
        }
        assert!(kept(&all, &config, "DP-1", (1280.0, 720.0), &both).is_none());
        assert!(kept(&all, &Arc::new((*config).clone()), "DP-1", surface, &both).is_none(), "another config snapshot");
        let one = [output("DP-1")];
        assert!(kept(&all, &config, "DP-1", surface, &one).is_none(), "another layout");
        keep(&mut all, strips("DP-1", &one));
        assert_eq!(all.iter().map(|s| s.monitor.as_str()).collect::<Vec<_>>(), ["DP-1"]);
    }

    #[test]
    fn bare_pointer_motion_resets_and_never_fires_without_hold_or_drag() {
        let tuning = mandara_core::shake::ShakeSensitivity::Normal.tuning().unwrap();
        let mut det = ShakeDetector::new();
        let mut epoch = 0;
        let t0 = Instant::now();
        let mut k = 0u64;
        // Simulate an interrupted held stroke followed by bare pointer motion:
        // bare motion must reset any accumulated stroke so resuming never completes it.
        for w in [100.0f32, 220.0, 100.0].windows(2) {
            for i in 0..8 {
                let x = w[0] + (w[1] - w[0]) * i as f32 / 8.0;
                assert!(!step_detector(&mut det, &mut epoch, 0, true, x, 300.0, t0 + Duration::from_millis(k * 8), &tuning));
                k += 1;
            }
        }
        assert!(!step_detector(&mut det, &mut epoch, 0, false, 150.0, 300.0, t0 + Duration::from_millis(k * 8), &tuning));
        k += 1;
        for w in [220.0f32, 100.0, 220.0].windows(2) {
            for i in 0..8 {
                let x = w[0] + (w[1] - w[0]) * i as f32 / 8.0;
                assert!(!step_detector(&mut det, &mut epoch, 0, true, x, 300.0, t0 + Duration::from_millis(k * 8), &tuning));
                k += 1;
            }
        }
        // Only a fresh uninterrupted held/dragged shake fires.
        let mut fired = 0;
        for w in [100.0f32, 220.0, 100.0, 220.0, 100.0, 220.0].windows(2) {
            for i in 0..8 {
                let x = w[0] + (w[1] - w[0]) * i as f32 / 8.0;
                if step_detector(&mut det, &mut epoch, 0, true, x, 300.0, t0 + Duration::from_millis(k * 8 + 2000), &tuning) {
                    fired += 1;
                }
                k += 1;
            }
        }
        assert_eq!(fired, 1);
    }
}
