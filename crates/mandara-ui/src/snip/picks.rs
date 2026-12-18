//! Window picks on one frozen output. The preview and export share the same gaps.

use super::Rect;

#[derive(Default)]
pub(super) struct Picks {
    pub(super) windows: Vec<Rect>,
    pub(super) bounds: Option<Rect>,
    pub(super) gaps: Vec<Rect>,
    /// An explicit deselection must not silently re-enable hover capture.
    cleared: bool,
}

impl Picks {
    pub(super) fn from_selection(selection: Option<Rect>, windows: &[(String, Rect)]) -> Self {
        let mut picks = Self::default();
        if let Some(r) = selection.filter(|r| windows.iter().any(|(_, window)| window == r)) {
            picks.toggle(r);
        }
        picks
    }

    /// The picks Window mode starts with. Nothing is picked, so hovering
    /// previews only the window under the pointer, unless the overlay was
    /// opened on the focused window and that selection is still untouched.
    pub(super) fn on_switch(selection: Option<Rect>, preselected: Option<Rect>, windows: &[(String, Rect)]) -> Self {
        Self::from_selection(selection.filter(|r| preselected == Some(*r)), windows)
    }

    pub(super) fn candidate(&self, hover: impl FnOnce() -> Option<Rect>) -> Option<Rect> {
        if self.cleared { None } else { self.bounds.or_else(hover) }
    }

    pub(super) fn toggle(&mut self, window: Rect) {
        if let Some(i) = self.windows.iter().position(|r| *r == window) {
            self.windows.swap_remove(i);
        } else {
            self.windows.push(window);
        }
        self.cleared = self.windows.is_empty();
        self.bounds = self.windows.iter().copied().reduce(|a, b| {
            Rect::from_points((a.x.min(b.x), a.y.min(b.y)), ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h)))
        });
        self.gaps.clear();
        if self.windows.len() < 2 {
            return;
        }
        self.gaps.extend(self.bounds);
        for &picked in &self.windows {
            // Only split the previous gaps. New strips already exclude this pick.
            for i in (0..self.gaps.len()).rev() {
                let g = self.gaps[i];
                let (x, y) = (g.x.max(picked.x), g.y.max(picked.y));
                let (right, bottom) = (g.x + g.w, g.y + g.h);
                let (end, base) = (right.min(picked.x + picked.w), bottom.min(picked.y + picked.h));
                if x >= end || y >= base {
                    continue;
                }
                self.gaps.swap_remove(i);
                self.gaps.extend([
                    Rect { h: y - g.y, ..g },
                    Rect { y: base, h: bottom - base, ..g },
                    Rect { x: g.x, y, w: x - g.x, h: base - y },
                    Rect { x: end, y, w: right - end, h: base - y },
                ].into_iter().filter(|r| r.w > 0.0 && r.h > 0.0));
            }
        }
    }
}

/// Match crop's output-relative edge rounding, including clipped windows.
pub(super) fn mask(image: &mut image::RgbaImage, bounds: Rect, scale: f32, gaps: &[Rect]) {
    let edge = |v: f32| (v * scale).round() as u32;
    let (width, height) = image.dimensions();
    let x = |v| edge(v).saturating_sub(edge(bounds.x)).min(width);
    let y = |v| edge(v).saturating_sub(edge(bounds.y)).min(height);
    let spans = gaps.iter().map(|r| (x(r.x), x(r.x + r.w), y(r.y), y(r.y + r.h)));
    for (left, right, top, bottom) in spans {
        for row in top..bottom {
            for col in left..right {
                image.put_pixel(col, row, image::Rgba([0; 4]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_toggle_independently_including_the_last_one() {
        let left = Rect::from_points((0., 0.), (40., 50.));
        let right = Rect::from_points((60., 0.), (100., 50.));
        let mut picks = Picks::default();
        picks.toggle(right);
        assert_eq!(picks.bounds, Some(right));
        picks.toggle(right);
        assert_eq!(picks.bounds, None);
        picks.toggle(left);
        picks.toggle(right);
        assert_eq!(picks.bounds, Some(Rect::from_points((0., 0.), (100., 50.))));
        assert_eq!(picks.gaps, [Rect::from_points((40., 0.), (60., 50.))]);
        picks.toggle(left);
        assert_eq!(picks.windows, [right]);
        assert!(picks.gaps.is_empty());
    }

    #[test]
    fn hover_is_a_shortcut_until_the_user_makes_an_explicit_choice() {
        let left = Rect::from_points((0., 0.), (40., 50.));
        let right = Rect::from_points((60., 0.), (100., 50.));
        let windows = [(String::new(), left), (String::new(), right)];
        let region = Rect::from_points((0., 0.), (20., 20.));
        let fresh = Picks::from_selection(Some(region), &windows);
        assert_eq!(fresh.candidate(|| Some(right)), Some(right));
        let mut picks = Picks::from_selection(Some(left), &windows);
        assert_eq!(picks.candidate(|| Some(right)), Some(left));
        picks.toggle(left);
        assert_eq!(picks.candidate(|| Some(left)), None);
        picks.toggle(right);
        assert_eq!(picks.candidate(|| Some(left)), Some(right));
    }

    #[test]
    fn window_mode_starts_empty_unless_opened_on_the_focused_window() {
        let editor = Rect::from_points((0., 0.), (40., 50.));
        let terminal = Rect::from_points((60., 0.), (100., 50.));
        let windows = [(String::new(), editor), (String::new(), terminal)];
        // A remembered region that happens to match the editor exactly
        // (it was last captured through `screenshot window`) is not a pick.
        let fresh = Picks::on_switch(Some(editor), None, &windows);
        assert!(fresh.windows.is_empty());
        assert_eq!(fresh.candidate(|| Some(terminal)), Some(terminal));
        let mut picks = fresh;
        picks.toggle(terminal);
        assert_eq!(picks.windows, [terminal]);
        picks.toggle(editor);
        assert_eq!(picks.bounds, Some(Rect::from_points((0., 0.), (100., 50.))));
        picks.toggle(terminal);
        assert_eq!(picks.windows, [editor]);
        // Opened on the focused window: that untouched selection is picked.
        let focused = Picks::on_switch(Some(editor), Some(editor), &windows);
        assert_eq!(focused.windows, [editor]);
        // Moved or resized since, it is not.
        let moved = Rect::from_points((1., 0.), (40., 50.));
        assert!(Picks::on_switch(Some(moved), Some(editor), &windows).windows.is_empty());
    }

    #[test]
    fn overlapping_windows_leave_only_unpicked_pixels_transparent() {
        let mut picks = Picks::default();
        picks.toggle(Rect::from_points((-1., 1.), (3., 4.)));
        picks.toggle(Rect::from_points((2., 3.), (6., 7.)));
        let mut image = image::RgbaImage::from_pixel(9, 9, image::Rgba([255; 4]));
        mask(&mut image, picks.bounds.unwrap(), 1.5, &picks.gaps);
        for (x, y, pixel) in image.enumerate_pixels() {
            let picked = (x < 5 && y < 4) || (x >= 3 && y >= 3);
            assert_eq!(pixel.0, if picked { [255; 4] } else { [0; 4] });
        }
    }
}
