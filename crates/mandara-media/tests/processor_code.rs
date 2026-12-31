//! The hand-written code for this processor (AVX2, AVX-512, NEON) gives the
//! same pictures as the plain code.
//!
//! The decoder picks its code once per process and never leaves out what the
//! build targets, so one program can't compare the two. The pictures' digest
//! comes from a build without the `asm` feature; both kinds have to match it.

use mandara_media::{Demuxer, av1::{Av1Decoder, DecoderSettings}};
use sha2::{Digest as _, Sha256};

/// `clip.ivf` was made by the `make_test_clip` example (`320x192 6 24 2`).
const PICTURES: usize = 6;
/// Of every picture's BGRA bytes in order, from
/// `cargo test -p mandara-media --test processor_code` (no `asm`).
const DIGEST: &str = "5f722e4aa227e358e67098f5b2484f9cfaa269d71c911c2e20a8864afd66f939";

#[test]
fn processor_code_and_plain_code_decode_alike() {
    let clip = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/clip.ivf");
    let mut demux = Demuxer::open(clip.as_ref()).unwrap();
    let mut decoder = Av1Decoder::new(DecoderSettings::default()).unwrap();
    let mut pictures = Vec::new();
    while let Some(packet) = demux.next_packet().unwrap() {
        pictures.extend(decoder.decode(&packet.data, packet.pts).unwrap());
    }
    pictures.extend(decoder.drain().unwrap());
    assert_eq!(pictures.len(), PICTURES);
    let mut digest = Sha256::new();
    for picture in &pictures {
        digest.update(picture.to_bgra(false).unwrap().0);
    }
    let digest: String = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(digest, DIGEST, "a picture changed");
}
