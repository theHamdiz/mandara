//! One finger on a desktop canvas: a tap, or a drag that moves what lies
//! under it. Pure: [`crate::shm_canvas`] feeds it `wl_touch` events.

/// How far a finger may wander and still tap, logical px.
const TAP_SLOP_PX: f64 = 10.0;

/// A finger dragged over a canvas: where it went down (the output's
/// `wl_output` global and the surface-local position, logical px) and how far
/// it has moved down since (negative: up).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Swipe {
    pub output: u32,
    pub x: f64,
    pub y: f64,
    pub dy: f64,
    /// The first report of this drag.
    pub begins: bool,
}

/// The finger being followed: the first one down. Others are ignored until
/// it is lifted.
#[derive(Debug, Default)]
pub(crate) struct Finger {
    down: Option<Down>,
    /// The newest unreported position of a drag.
    swipe: Option<Swipe>,
}

#[derive(Copy, Clone, Debug)]
struct Down {
    id: i32,
    output: u32,
    x: f64,
    y: f64,
    dragging: bool,
}

impl Finger {
    pub fn down(&mut self, id: i32, output: u32, x: f64, y: f64) {
        if self.down.is_none() {
            self.down = Some(Down { id, output, x, y, dragging: false });
        }
    }

    pub fn moved(&mut self, id: i32, x: f64, y: f64) {
        let Some(d) = self.down.as_mut().filter(|d| d.id == id) else { return };
        if !d.dragging && (x - d.x).hypot(y - d.y) <= TAP_SLOP_PX {
            return;
        }
        // Only the newest matters; its beginning is still to be told.
        let begins = !d.dragging || self.swipe.is_some_and(|s| s.begins);
        d.dragging = true;
        self.swipe = Some(Swipe { output: d.output, x: d.x, y: d.y, dy: y - d.y, begins });
    }

    /// The finger was lifted: where it tapped, unless it dragged.
    pub fn up(&mut self, id: i32) -> Option<(u32, f64, f64)> {
        let d = self.down.take_if(|d| d.id == id)?;
        (!d.dragging).then_some((d.output, d.x, d.y))
    }

    /// The compositor took the touch over (a gesture of its own): nothing
    /// was tapped.
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    pub fn take_swipe(&mut self) -> Option<Swipe> {
        self.swipe.take()
    }

    pub fn has_swipe(&self) -> bool {
        self.swipe.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_finger_taps_where_it_went_down() {
        let mut f = Finger::default();
        f.down(1, 7, 100.0, 200.0);
        f.moved(1, 104.0, 196.0);
        assert!(!f.has_swipe());
        assert_eq!(f.up(1), Some((7, 100.0, 200.0)));
        assert_eq!(f.up(1), None);
    }

    #[test]
    fn a_dragged_finger_moves_and_never_taps() {
        let mut f = Finger::default();
        f.down(1, 7, 100.0, 200.0);
        f.moved(1, 101.0, 180.0);
        f.moved(1, 101.0, 150.0);
        // Two moves between two looks: one report, still the first.
        assert_eq!(f.take_swipe(), Some(Swipe { output: 7, x: 100.0, y: 200.0, dy: -50.0, begins: true }));
        assert_eq!(f.take_swipe(), None);
        // Back to where it began is still a drag.
        f.moved(1, 100.0, 200.0);
        assert_eq!(f.take_swipe().map(|s| (s.dy, s.begins)), Some((0.0, false)));
        assert_eq!(f.up(1), None);
    }

    #[test]
    fn only_the_first_finger_counts_and_a_cancelled_one_does_nothing() {
        let mut f = Finger::default();
        f.down(1, 7, 100.0, 200.0);
        f.down(2, 7, 10.0, 20.0);
        f.moved(2, 10.0, 400.0);
        assert!(!f.has_swipe());
        assert_eq!(f.up(2), None);
        f.moved(1, 100.0, 300.0);
        f.cancel();
        assert!(!f.has_swipe());
        assert_eq!(f.up(1), None);
        f.down(3, 7, 1.0, 2.0);
        assert_eq!(f.up(3), Some((7, 1.0, 2.0)));
    }
}
