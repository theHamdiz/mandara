//! The images the wallpaper picker drew, so they leave GPUI's image cache
//! as soon as they cannot be on screen.
//!
//! `img(path)` keeps every decoded picture (and its atlas texture) until it
//! is evicted. The picker draws a different set of pictures for every
//! wallpaper it focuses: an Arc preview is up to [`super::PICKER_MAX_SIDE`]
//! px long (about 9 MB decoded), and holding an arrow through fifty
//! wallpapers kept every one of them until the picker closed. Each frame now
//! marks what it draws and what stays wanted around the focus; anything else
//! is handed back for eviction at the end of that frame. Marking costs a
//! hash lookup and allocates only for a picture drawn for the first time; a
//! frame that drew everything it remembers skips the sweep.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Retained {
    /// The frame being built.
    frame: u64,
    /// Every remembered picture and the last frame that drew or kept it.
    images: HashMap<PathBuf, u64>,
    /// How many of them the current frame drew or kept.
    current: usize,
}

impl Retained {
    /// Starts a frame: nothing is drawn or kept yet.
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.current = 0;
    }

    /// `path` is drawn this frame (remembered from now on).
    pub fn mark(&mut self, path: &Path) {
        if !self.touch(path) {
            self.images.insert(path.to_path_buf(), self.frame);
            self.current += 1;
        }
    }

    /// `path` is not drawn this frame but is still wanted (a neighbour of
    /// the focus, about to slide in): kept if it was drawn before.
    pub fn keep(&mut self, path: &Path) {
        self.touch(path);
    }

    fn touch(&mut self, path: &Path) -> bool {
        let Some(seen) = self.images.get_mut(path) else { return false };
        if *seen != self.frame {
            *seen = self.frame;
            self.current += 1;
        }
        true
    }

    /// Moves every picture this frame neither drew nor kept into `out` (to
    /// be evicted); nothing to do when the frame drew all it remembers.
    pub fn sweep(&mut self, out: &mut Vec<PathBuf>) {
        if self.images.len() <= self.current {
            return;
        }
        let frame = self.frame;
        out.extend(self.images.extract_if(|_, seen| *seen != frame).map(|(path, _)| path));
    }

    /// Every remembered picture (the picker is going).
    pub fn drain(&mut self) -> impl Iterator<Item = PathBuf> + '_ {
        self.current = 0;
        self.images.drain().map(|(path, _)| path)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_keeps_what_it_draws_and_keeps_and_lets_go_of_the_rest() {
        let mut r = Retained::default();
        let mut out = Vec::new();
        r.begin_frame();
        for p in ["a", "b", "c"] {
            r.mark(Path::new(p));
        }
        r.mark(Path::new("a"));
        r.sweep(&mut out);
        assert!(out.is_empty() && r.len() == 3, "all drawn");

        r.begin_frame();
        r.mark(Path::new("a"));
        r.keep(Path::new("b"));
        r.keep(Path::new("never-drawn"));
        r.sweep(&mut out);
        assert_eq!(out, [PathBuf::from("c")], "not drawn nor kept");
        assert_eq!(r.len(), 2, "keeping never adds a picture");

        out.clear();
        let mut all: Vec<PathBuf> = r.drain().collect();
        all.sort();
        assert_eq!(all, [PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(r.len(), 0);
    }

    /// Stepping through many wallpapers (an arrow held down) the picker
    /// keeps only the pictures of the frame on screen. The focus moves a
    /// slot every two frames while the spring trails further and further
    /// behind, then catches up. Each frame draws the thumbnails of the
    /// window around the focus that are on screen (keeping the others), the
    /// large pictures of the one or two wallpapers the spring is between
    /// (the Arc preview), and keeps the focus's and its neighbours'.
    #[test]
    fn pictures_stay_bounded_while_stepping_through_many_wallpapers() {
        const N: usize = 200;
        const REACH: usize = 6;
        let thumb = |i: usize| PathBuf::from(format!("thumb-{i}"));
        let large = |i: usize| PathBuf::from(format!("large-{i}"));
        let mut r = Retained::default();
        let mut evicted = Vec::new();
        let mut most = 0;
        let mut offset = 0.0f32;
        let mut frame = |selected: usize, offset: f32, r: &mut Retained, evicted: &mut Vec<PathBuf>| {
            r.begin_frame();
            for slot in selected.saturating_sub(REACH)..=(selected + REACH).min(N - 1) {
                if (slot as f32 - offset).abs() > REACH as f32 - 1.0 {
                    r.keep(&thumb(slot));
                } else {
                    r.mark(&thumb(slot));
                }
            }
            let base = offset.floor() as usize;
            r.mark(&large(base));
            if offset > base as f32 && base + 1 < N {
                r.mark(&large(base + 1));
            }
            for slot in selected.saturating_sub(1)..=(selected + 1).min(N - 1) {
                r.keep(&large(slot));
            }
            r.sweep(evicted);
            most = most.max(r.len());
        };
        for selected in 0..N {
            for _ in 0..2 {
                offset = (offset + 0.35).min(selected as f32);
                frame(selected, offset, &mut r, &mut evicted);
            }
        }
        assert!(offset < (N - 50) as f32, "the spring trailed far behind: {offset}");
        while offset < (N - 1) as f32 {
            offset = (offset + 0.35).min((N - 1) as f32);
            frame(N - 1, offset, &mut r, &mut evicted);
        }
        // The window's thumbnails, two large pictures under the spring and
        // three around the focus.
        assert!(most <= 2 * REACH + 1 + 5, "at most {most} pictures held");
        let larges_held = r.drain().filter(|p| p.to_string_lossy().starts_with("large")).count();
        assert!(larges_held <= 3, "{larges_held} large pictures held");
        let larges_released = evicted.iter().filter(|p| p.to_string_lossy().starts_with("large")).count();
        assert!(larges_released >= N - 3, "every passed large picture was let go: {larges_released}");
        let mut unique = evicted.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), evicted.len(), "each picture is evicted once per time it was drawn");
    }
}
