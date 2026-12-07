// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The NIST SPHERE header against the pinned reference ffprobe 8.1.3-1 on hand-written headers (the reference has no NIST
//! muxer). The goldens hold the streams and the first packet: its `pos` is the header size, the audio offset.

use sme_media::malformed::Error;
use sme_media::nist_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/nist/", $name, ".nist"));
        let golden = include_str!(concat!("fixtures/nist/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.block_align, $bits * $channels / 8, "{}", $name);
        assert_eq!(header.data_offset, 1024, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_sample)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("nist_pcm16_mono_8000_le", "pcm_s16le", 8000, 1, 16);
    check!("nist_pcm16_stereo_22050_be", "pcm_s16be", 22050, 2, 16);
    check!("nist_ulaw_mono_8000", "pcm_mulaw", 8000, 1, 8);
    check!("nist_alaw_stereo_8000", "pcm_alaw", 8000, 2, 8);
    check!("nist_pcm24_mono_48000_le", "pcm_s24le", 48000, 1, 24);
    check!("nist_pcm8_mono_8000", "pcm_s8", 8000, 1, 8);
}

#[test]
fn a_file_without_the_magic_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
