// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The VOC header against ffprobe 6.1.1 on files the FFmpeg muxer wrote (`ffmpeg -f voc`). The `.ffprobe.jsonc`
//! goldens hold `-show_streams -show_packets`; the first packet's `pos` is the offset of the first audio sample.

use sme_media::malformed::Error;
use sme_media::voc_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $codec:literal, $bits:expr, $offset:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/voc/", $name, ".voc"));
        let golden = include_str!(concat!("fixtures/voc/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.data_offset, $offset, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_sample)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        assert!(bytes.len() <= 65536);
        // Every prefix shorter than the first sample is an error, never a panic.
        for len in 0..usize::try_from(header.data_offset).unwrap() {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("voc_u8_mono_8000", 8000, 1, "pcm_u8", 8, 32);
    check!("voc_u8_stereo_11025", 11024, 2, "pcm_u8", 8, 40);
    check!("voc_s16le_mono_16000", 16000, 1, "pcm_s16le", 16, 42);
    check!("voc_s16le_stereo_22050", 22050, 2, "pcm_s16le", 16, 42);
    check!("voc_alaw_mono_8000", 8000, 1, "pcm_alaw", 8, 42);
    check!("voc_mulaw_mono_11025", 11025, 1, "pcm_mulaw", 8, 42);
}

#[test]
fn a_flipped_check_word_is_weak_but_still_parses() {
    let mut bytes = include_bytes!("fixtures/voc/voc_u8_mono_8000.voc").to_vec();
    bytes[24] ^= 0xFF;
    assert_eq!(probe_score(&bytes), 10);
    assert_eq!(parse(&bytes).unwrap().sample_rate, 8000);
}

#[test]
fn a_bad_header_size_is_unsupported() {
    let mut bytes = include_bytes!("fixtures/voc/voc_u8_mono_8000.voc").to_vec();
    bytes[20] = 0x20;
    assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
}
