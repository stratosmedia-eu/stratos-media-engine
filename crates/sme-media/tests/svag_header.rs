// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Konami PS2 SVAG header against the pinned reference ffprobe 8.1.3-1. The reference has an SVAG demuxer but no
//! muxer, so the files are hand-built: a 0x800-byte header and a 16384-byte body of a byte pattern. The goldens are the
//! `ffprobe` values (`duration_ts`) and the `-show_entries packet=size` counts of those files.

use sme_media::svag_header::{parse, probe_score};

const BODY: u32 = 16_384;

/// An SVAG file with the given words and the byte-pattern body.
fn file(rate: u32, channels: u32, align: u32) -> Vec<u8> {
    let mut out = b"Svag".to_vec();
    for word in [BODY, rate, channels, align] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.resize(0x800, 0);
    out.extend((0..BODY).map(|i| (i % 256) as u8));
    out
}

#[test]
fn stereo_file_matches_the_reference() {
    // ffprobe: adpcm_psx, channels=2, sample_rate=44100, duration_ts=14336; packet sizes 512 x 32
    let bytes = file(44_100, 2, 16);
    let parsed = parse(&bytes).unwrap();
    assert_eq!((parsed.channels, parsed.sample_rate), (2, 44_100));
    assert_eq!(parsed.duration_samples, 14_336);
    assert_eq!(parsed.packet_size(), 32);
    assert_eq!(BODY / parsed.packet_size(), 512);
    assert_eq!(BODY % parsed.packet_size(), 0);
    assert_eq!(probe_score(&bytes), 100);
}

#[test]
fn mono_file_matches_the_reference() {
    // ffprobe: channels=1, sample_rate=22050, duration_ts=28672; packet sizes 1024 x 16
    let parsed = parse(&file(22_050, 1, 16)).unwrap();
    assert_eq!(parsed.duration_samples, 28_672);
    assert_eq!(BODY / parsed.packet_size(), 1024);
}

#[test]
fn eight_channel_file_matches_the_reference() {
    // ffprobe: channels=8, sample_rate=32000, duration_ts=3584; packet sizes 128 x 128
    let parsed = parse(&file(32_000, 8, 16)).unwrap();
    assert_eq!(parsed.duration_samples, 3_584);
    assert_eq!(parsed.packet_size(), 128);
    assert_eq!(BODY / parsed.packet_size(), 128);
}
