//! One finger on a desktop canvas: a tap, or a drag that moves what lies
//! under it. Pure: [`crate::shm_canvas`] feeds it `wl_touch` events.

/// How far a finger may wander and still tap, logical px.
const TAP_SLOP_PX: f64 = 10.0;

/// A finger dragged over a canvas: where it went down (the output's
/// `wl_output` global and the surface-local position, logical px) and how far
/// it has moved right and down since (negative: left and up).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Swipe {
    pub output: u32,
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    /// The first report of this drag.
    pub begins: bool,
}

/// A finger on a touchscreen: the screen's `wl_touch` and the finger's number
/// there. Every screen counts from its own zero.
pub(crate) type Contact = (u32, i32);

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
    id: Contact,
    output: u32,
    x: f64,
    y: f64,
    dragging: bool,
}

impl Finger {
    pub fn down(&mut self, id: Contact, output: u32, x: f64, y: f64) {
        if self.down.is_none() {
            self.down = Some(Down { id, output, x, y, dragging: false });
        }
    }

    pub fn moved(&mut self, id: Contact, x: f64, y: f64) {
        let Some(d) = self.down.as_mut().filter(|d| d.id == id) else { return };
        if !d.dragging && (x - d.x).hypot(y - d.y) <= TAP_SLOP_PX {
            return;
        }
        // Only the newest matters; its beginning is still to be told.
        let begins = !d.dragging || self.swipe.is_some_and(|s| s.begins);
        d.dragging = true;
        self.swipe = Some(Swipe { output: d.output, x: d.x, y: d.y, dx: x - d.x, dy: y - d.y, begins });
    }

    /// The finger was lifted: where it tapped, unless it dragged.
    pub fn up(&mut self, id: Contact) -> Option<(u32, f64, f64)> {
        let d = self.down.take_if(|d| d.id == id)?;
        (!d.dragging).then_some((d.output, d.x, d.y))
    }

    /// Touchscreen `device` is gone, or the compositor took its touches over
    /// (a gesture of its own): its finger never lifts, and tapped nothing.
    pub fn lost(&mut self, device: u32) {
        if self.down.is_some_and(|d| d.id.0 == device) {
            *self = Self::default();
        }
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

    const SCREEN: u32 = 9;

    #[test]
    fn a_still_finger_taps_where_it_went_down() {
        let mut f = Finger::default();
        f.down((SCREEN, 1), 7, 100.0, 200.0);
        f.moved((SCREEN, 1), 104.0, 196.0);
        assert!(!f.has_swipe());
        assert_eq!(f.up((SCREEN, 1)), Some((7, 100.0, 200.0)));
        assert_eq!(f.up((SCREEN, 1)), None);
    }

    #[test]
    fn a_dragged_finger_moves_and_never_taps() {
        let mut f = Finger::default();
        f.down((SCREEN, 1), 7, 100.0, 200.0);
        f.moved((SCREEN, 1), 101.0, 180.0);
        f.moved((SCREEN, 1), 101.0, 150.0);
        // Two moves between two looks: one report, still the first.
        assert_eq!(f.take_swipe(), Some(Swipe { output: 7, x: 100.0, y: 200.0, dx: 1.0, dy: -50.0, begins: true }));
        assert_eq!(f.take_swipe(), None);
        // Back to where it began is still a drag.
        f.moved((SCREEN, 1), 100.0, 200.0);
        assert_eq!(f.take_swipe().map(|s| (s.dy, s.begins)), Some((0.0, false)));
        assert_eq!(f.up((SCREEN, 1)), None);
    }

    #[test]
    fn only_the_first_finger_counts_and_a_cancelled_one_does_nothing() {
        let mut f = Finger::default();
        f.down((SCREEN, 1), 7, 100.0, 200.0);
        f.down((SCREEN, 2), 7, 10.0, 20.0);
        f.moved((SCREEN, 2), 10.0, 400.0);
        assert!(!f.has_swipe());
        assert_eq!(f.up((SCREEN, 2)), None);
        f.moved((SCREEN, 1), 100.0, 300.0);
        f.lost(SCREEN);
        assert!(!f.has_swipe());
        assert_eq!(f.up((SCREEN, 1)), None);
        f.down((SCREEN, 3), 7, 1.0, 2.0);
        assert_eq!(f.up((SCREEN, 3)), Some((7, 1.0, 2.0)));
    }

    #[test]
    fn a_screen_that_goes_away_takes_only_its_own_finger() {
        const OTHER: u32 = 10;
        let mut f = Finger::default();
        f.down((SCREEN, 0), 7, 100.0, 200.0);
        // The same number on another screen is another finger.
        f.moved((OTHER, 0), 100.0, 400.0);
        assert!(!f.has_swipe());
        assert_eq!(f.up((OTHER, 0)), None);
        f.lost(OTHER);
        assert_eq!(f.up((SCREEN, 0)), Some((7, 100.0, 200.0)));
        // Unplugged with a finger down: the next one is followed.
        f.down((SCREEN, 0), 7, 100.0, 200.0);
        f.moved((SCREEN, 0), 100.0, 300.0);
        f.lost(SCREEN);
        assert!(!f.has_swipe());
        f.down((OTHER, 0), 7, 1.0, 2.0);
        assert_eq!(f.up((OTHER, 0)), Some((7, 1.0, 2.0)));
    }
}
