// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! The AAC encoder against the reference built without SIMD on audio with eight short windows and temporal
//! noise shaping (`fixtures/aac_tns/`: the first frames of the loud synthetic DTS streams, as float PCM). With
//! one filter per short window the reference sums the band energies in three segments to pick the filter's direction;
//! the port used the two segments of the long window, which changed the TNS filter, the bits and so the rate control.
//! Each `.md5` lists the MD5 of every packet the reference wrote (`-cpuflags 0 -c:a aac -f framemd5`).

use sme_media::aac_enc::{AacEncoder, FRAME_SIZE};
use sme_media::md5;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/aac_tns")
}

fn packets(name: &str, mask: u64, channels: usize, bit_rate: i64) -> Vec<String> {
    let bytes = std::fs::read(dir().join(format!("{name}.f32"))).expect("pcm");
    let samples: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut encoder = AacEncoder::new(48000, mask, bit_rate).expect("encoder");
    let mut out = Vec::new();
    for frame in samples.chunks(FRAME_SIZE * channels) {
        let n = frame.len() / channels;
        let planes: Vec<Vec<f32>> = (0..channels)
            .map(|c| (0..n).map(|i| frame[i * channels + c]).collect())
            .collect();
        let refs: Vec<&[f32]> = planes.iter().map(Vec::as_slice).collect();
        if let Some(p) = encoder.encode(Some(&refs)).expect("encodes") {
            out.push(md5::hex(&p.data));
        }
    }
    while let Some(p) = encoder.encode(None).expect("drains") {
        out.push(md5::hex(&p.data));
    }
    out
}

fn expected(name: &str) -> Vec<String> {
    std::fs::read_to_string(dir().join(format!("{name}.md5")))
        .expect("md5")
        .lines()
        .map(|l| l.trim().to_owned())
        .collect()
}

#[test]
fn mono_packets_equal_the_references_across_short_window_tns() {
    assert_eq!(packets("mono_96k", 0x4, 1, 96_000), expected("mono_96k"));
}

#[test]
fn stereo_packets_equal_the_references_across_short_window_tns() {
    assert_eq!(packets("stereo_192k", 0x3, 2, 192_000), expected("stereo_192k"));
}

#[test]
fn surround_packets_equal_the_references_across_short_window_tns() {
    assert_eq!(packets("s51_384k", 0x3F, 6, 384_000), expected("s51_384k"));
}

/// The first frames of a downmixed noise signal at exactly 192 kb/s. The escape codebook's cost
/// uses `cbrtf`; glibc's is not the correctly rounded root, so with Rust's own `cbrt` one escape value was a unit in the last place
/// off, which tipped a rate-control comparison and moved one scalefactor.
#[test]
fn stereo_packets_equal_the_references_where_the_escape_cost_needs_glibcs_cbrtf() {
    assert_eq!(packets("stereo_192k_esc", 0x3, 2, 192_000), expected("stereo_192k_esc"));
}
