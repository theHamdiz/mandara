//! The hand-written code for this processor (AVX2, AVX-512, NEON) gives the
//! same pictures as the plain code. Alone in its file: the choice is one for
//! the whole process.

#[path = "../examples/clipgen/mod.rs"]
mod clipgen;

use mandara_media::{Demuxer, av1::{Av1Decoder, DecoderSettings}};
use rav1d::src::cpu::rav1d_set_cpu_flags_mask;

fn pictures(path: &std::path::Path) -> Vec<Vec<u8>> {
    let mut demux = Demuxer::open(path).unwrap();
    let mut decoder = Av1Decoder::new(DecoderSettings::default()).unwrap();
    let mut out = Vec::new();
    while let Some(packet) = demux.next_packet().unwrap() {
        out.extend(decoder.decode(&packet.data, packet.pts).unwrap());
    }
    out.extend(decoder.drain().unwrap());
    out.iter().map(|picture| picture.to_bgra(false).unwrap().0).collect()
}

#[test]
fn processor_code_and_plain_code_decode_alike() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.ivf");
    let spec = clipgen::ClipSpec { width: 320, height: 192, fps: 24, frames: 12, detail: 2, webm: false, speed: 10 };
    clipgen::write_clip(&path, &spec).unwrap();
    let fast = pictures(&path);
    rav1d_set_cpu_flags_mask(0);
    let plain = pictures(&path);
    assert_eq!(fast.len(), 12);
    assert!(fast == plain, "the processor's own code changed a picture");
}
