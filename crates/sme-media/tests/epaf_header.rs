// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The EPAF header against the pinned reference ffprobe 8.1.3-1 on hand-built headers (the reference has no EPAF muxer).
//! The goldens are read with `-f epaf`; the first packet's `pos` is the header length, 2048.

use sme_media::epaf_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/epaf/", $name, ".epaf"));
        let golden = include_str!(concat!("fixtures/epaf/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.block_align, $bits * $channels / 8, "{}", $name);
        assert_eq!(header.data_offset, 2048, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_sample)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        for len in 0..24 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("epaf_le_s16_mono_8000", "pcm_s16le", 8000, 1, 16);
    check!("epaf_le_s8_stereo_22050", "pcm_s8", 22050, 2, 8);
    check!("epaf_be_s16_stereo_11025", "pcm_s16be", 11025, 2, 16);
    check!("epaf_be_s8_mono_44100", "pcm_s8", 44100, 1, 8);
}

#[test]
fn a_file_without_the_tag_is_malformed_by_the_reader() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
