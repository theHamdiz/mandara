//! Every thick-slider design paints its frames without allocating: the
//! press spring (and the Wavy design's wave phase) reuse the held slider's
//! entry, and the canvas-drawn pieces and wave dots are fixed arrays and
//! iterators turned straight into bounds. A slider that is its own
//! visualizer is held to the same.

use std::hint::black_box;
use std::time::{Duration, Instant};

use gpui::{ElementId, point, px};
use mandara_config::desktop::SliderVisualizerStyle;
use mandara_ui::slider::{PieceKind, SliderDesign, pill_pieces, press_state, progress_field, segment_pieces, sound_field, wave_dots};
use mandara_ui::slider_visualizer::{Field, Sound};

#[path = "support/allocations.rs"]
mod allocations;
use allocations::allocations;

/// Frames drawn per measurement (a long drag at 144 Hz).
const FRAMES: usize = 288;
/// One 144 Hz frame.
const FRAME: Duration = Duration::from_micros(6944);
/// Slider widths the shell draws: a mixer row and the sidebar.
const WIDTHS: [f32; 2] = [180.0, 360.0];

/// Everything one frame of `design` computes for painting, folded into a
/// number so nothing is optimised away.
fn frame(design: SliderDesign, key: &ElementId, now: Instant, width: f32, v: f32, rtl: bool) -> f32 {
    let press = press_state(key, true, design == SliderDesign::Wavy, now);
    let origin = point(px(8.0), px(4.0));
    let mut sum = press.amount + press.phase;
    match design {
        SliderDesign::Pill => {
            for piece in pill_pieces(width, v, press.amount) {
                let b = piece.bounds(origin, width, rtl);
                sum += f32::from(b.origin.x) + f32::from(piece.corners(rtl).top_left);
            }
        }
        SliderDesign::Segmented => {
            for piece in segment_pieces(width, v) {
                let b = piece.bounds(origin, width, rtl);
                sum += f32::from(b.size.width) + if let PieceKind::Fill { t1, .. } = piece.kind { t1 } else { 0.0 };
            }
        }
        SliderDesign::Wavy => {
            for (x, y) in wave_dots(width, v, true, press.amount, press.phase) {
                sum += if rtl { width - x } else { x } + y;
            }
        }
        // The divs of these two carry no per-frame geometry of their own.
        SliderDesign::Classic | SliderDesign::Continuous => sum += mandara_ui::slider::handle_width(&mandara_ui::slider::Size::Large.dims(), press.amount),
    }
    sum
}

#[test]
fn every_slider_design_paints_its_frames_without_allocating() {
    let start = Instant::now();
    for (n, design) in SliderDesign::ALL.into_iter().enumerate() {
        let key: ElementId = ("slider-allocations", n).into();
        // The press itself creates the slider's entry once.
        black_box(frame(design, &key, start, WIDTHS[0], 0.5, false));
        for width in WIDTHS {
            for rtl in [false, true] {
                let counted = allocations(|| {
                    for i in 0..FRAMES {
                        let v = i as f32 / FRAMES as f32;
                        black_box(frame(design, &key, start + FRAME * (i as u32 + 1), width, v, rtl));
                    }
                });
                assert_eq!(counted, (0, 0), "{design:?} at {width} px, rtl {rtl}: no allocation per frame");
            }
        }
        // Released, the entry settles and is dropped.
        let mut t = start + FRAME * (FRAMES as u32 + 1);
        while press_state(&key, false, design == SliderDesign::Wavy, t).moving {
            t += FRAME;
        }
    }
    // A positive control: collecting the same geometry does allocate.
    let control = allocations(|| {
        black_box(wave_dots(360.0, 0.8, true, 1.0, 0.5).collect::<Vec<_>>());
        black_box(segment_pieces(360.0, 0.5).collect::<Vec<_>>());
    });
    assert!(control.0 >= 2, "the counter sees allocations ({control:?})");
    eprintln!("slider designs: 0 allocations over {FRAMES} frames each; collecting control {control:?}");
}

/// A slider drawn from the sound: bars and wave, every design and the
/// progress slider, both directions, fading in and out as the levels move.
#[test]
fn a_slider_that_is_the_visualizer_draws_without_allocating() {
    let (mut most, mut frames) = (0, 0);
    let counted = allocations(|| {
        for style in SliderVisualizerStyle::ALL {
            for design in SliderDesign::ALL.into_iter().map(Some).chain([None]) {
                for (width, rtl) in WIDTHS.into_iter().flat_map(|w| [(w, false), (w, true)]) {
                    // At scale 1 and 2.
                    for (i, column) in (0..FRAMES).flat_map(|i| [(i, 1.0), (i, 0.5)]) {
                        let share = i as f32 / FRAMES as f32;
                        let sound = Sound { presence: (share * 4.0).min(1.0), ..Sound::sample(share * 2.0) };
                        let field = match design {
                            Some(design) => sound_field(width, share, design, design.uses_handle(), share, sound.presence),
                            None => progress_field(width, Some(share), i % 2 == 0, true, sound.presence),
                        };
                        let field = Field { column, ..field };
                        let mut pieces = 0;
                        for bit in field.pieces(style, sound) {
                            pieces += 1;
                            black_box(bit.left(width, rtl) + bit.h);
                        }
                        most = most.max(pieces);
                        frames += 1;
                    }
                }
            }
        }
    });
    assert_eq!(counted, (0, 0), "no allocation in {frames} frames");
    let widest = WIDTHS.into_iter().fold(0.0, f32::max);
    assert!(most as f32 <= 2.0 * widest, "{most} pieces: a wave has a column for each device pixel, and no more");
    eprintln!("slider as visualizer: 0 allocations over {frames} frames, at most {most} pieces; Sound {} B", std::mem::size_of::<Sound>());
}
