// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The IRCAM header against the pinned reference ffprobe 8.1.3-1 on files the reference's muxer wrote (`ffmpeg -f ircam`),
//! and one big-endian file made by hand (the muxer writes only the little-endian tags). The goldens hold the streams and the
//! first packet: its `pos` is the header length, 1024.

use sme_media::ircam_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/ircam/", $name, ".ircam"));
        let golden = include_str!(concat!("fixtures/ircam/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.block_align, $bits * $channels / 8, "{}", $name);
        assert_eq!(header.data_offset, 1024, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_sample)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        // Every prefix shorter than the 16 fixed bytes is an error, never a panic.
        for len in 0..16 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("ircam_s16le_mono_8000", "pcm_s16le", 8000, 1, 16);
    check!("ircam_s16be_stereo_22050", "pcm_s16be", 22050, 2, 16);
    check!("ircam_f32le_mono_44100", "pcm_f32le", 44100, 1, 32);
    check!("ircam_alaw_mono_8000", "pcm_alaw", 8000, 1, 8);
    check!("ircam_s8_mono_16000", "pcm_s8", 16000, 1, 8);
    check!("ircam_s24le_stereo_48000", "pcm_s24le", 48000, 2, 24);
}

#[test]
fn a_file_without_an_ircam_magic_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
