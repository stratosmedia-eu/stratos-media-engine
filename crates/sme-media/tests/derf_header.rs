// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Xilam DERF header against the pinned reference ffprobe 8.1.3-1. The reference has a DERF demuxer but no muxer,
//! so the files are hand-built: a 12-byte header and a 16384-byte body of a byte pattern. The goldens are the `ffprobe` values
//! (`duration_ts`, the probe score 66 from `-v debug`, and the first packet at byte 12).

use sme_media::derf_header::{PROBE_SCORE, parse, probe_score};

const BODY: u32 = 16_384;

/// A DERF file with the given channel count and the byte-pattern body.
fn file(channels: u32) -> Vec<u8> {
    let mut out = b"DERF".to_vec();
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&BODY.to_le_bytes());
    out.extend((0..BODY).map(|i| (i % 256) as u8));
    out
}

#[test]
fn mono_file_matches_the_reference() {
    // ffprobe: derf_dpcm, channels=1, sample_rate=22050, duration_ts=16384; probed with score 66; first packet at 12
    let bytes = file(1);
    let parsed = parse(&bytes).unwrap();
    assert_eq!((parsed.channels, parsed.sample_rate), (1, 22_050));
    assert_eq!(parsed.duration_samples, 16_384);
    assert_eq!(parsed.data_offset, 12);
    assert_eq!(probe_score(&bytes), PROBE_SCORE);
    assert_eq!(PROBE_SCORE, 66);
}

#[test]
fn stereo_file_matches_the_reference() {
    // ffprobe: channels=2, duration_ts=8192
    assert_eq!(parse(&file(2)).unwrap().duration_samples, 8_192);
}

#[test]
fn refused_channel_counts_are_the_references_refusals() {
    // ffprobe on the reference: "Invalid data found when processing input" for channels 0 and 3
    assert!(parse(&file(0)).is_err());
    assert!(parse(&file(3)).is_err());
    assert_eq!(probe_score(&file(3)), 0);
}
