// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The PVF header against the pinned reference ffprobe 8.1.3-1 on hand-written headers (the reference has no PVF muxer).
//! The goldens are read with `-f pvf`; the first packet's `pos` is the offset after the header line.

use sme_media::malformed::Error;
use sme_media::pvf_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr, $offset:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/pvf/", $name, ".pvf"));
        let golden = include_str!(concat!("fixtures/pvf/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.data_offset, $offset, "{}", $name);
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
    check!("pvf_mono_8000_16", "pcm_s16be", 8000, 1, 16, 15);
    check!("pvf_stereo_22050_16", "pcm_s16be", 22050, 2, 16, 16);
    check!("pvf_mono_44100_24", "pcm_s24be", 44100, 1, 24, 16);
    check!("pvf_mono_16000_8", "pcm_s8", 16000, 1, 8, 15);
}

#[test]
fn a_file_without_the_magic_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
