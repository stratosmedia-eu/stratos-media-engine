// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Wave64 header against the pinned reference ffprobe 8.1.3-1 on files the reference's muxer wrote (`ffmpeg -f w64`, S33).
//! The goldens hold the stream and the first packet, whose `pos` is the start of the sample data.

use sme_media::malformed::Error;
use sme_media::w64_header::{PROBE_SCORE, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr, $duration:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/w64/", $name, ".w64"));
        let golden = include_str!(concat!("fixtures/w64/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert_eq!(header.format.codec_name, Some($codec), "{}", $name);
        assert_eq!(header.format.sample_rate, $rate, "{}", $name);
        assert_eq!(header.format.channels, $channels, "{}", $name);
        assert_eq!(header.format.bits_per_sample, $bits, "{}", $name);
        let (bits, channels): (u32, u32) = ($bits, $channels);
        assert_eq!(header.block_align, bits / 8 * channels, "{}", $name);
        assert_eq!(header.data_end, bytes.len() as u64, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", $codec)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", $rate)));
        assert!(golden.contains(&format!("\"channels\": {}", $channels)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", $bits)));
        assert!(golden.contains(&format!("\"duration_ts\": {}", $duration)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        // Every prefix is a result, never a panic.
        for len in 0..bytes.len().min(200) {
            let _ = parse(&bytes[..len]);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("w64_s16le_mono_8000", "pcm_s16le", 8000, 1, 16, 400);
    check!("w64_s16le_stereo_44100", "pcm_s16le", 44100, 2, 16, 2206);
    check!("w64_s24le_stereo_48000", "pcm_s24le", 48000, 2, 24, 2400);
    check!("w64_f32le_mono_22050", "pcm_f32le", 22050, 1, 32, 1103);
}

#[test]
fn fact_gives_the_duration() {
    let bytes = include_bytes!("fixtures/w64/w64_f32le_mono_22050.w64");
    assert_eq!(parse(bytes).unwrap().duration, Some(1103));
}

#[test]
fn a_cut_header_is_malformed() {
    let bytes = include_bytes!("fixtures/w64/w64_s16le_mono_8000.w64");
    for len in [0, 10, 39, 60, 90] {
        assert!(matches!(parse(&bytes[..len]), Err(Error::Malformed(_))), "{len}");
    }
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
