// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Yamaha SMAF header against the pinned reference ffprobe 8.1.3-1 on files the reference's muxer wrote (`ffmpeg -c:a
//! adpcm_yamaha -f mmf`). The goldens hold the streams and the first packet: its `pos` is the data offset.

use sme_media::malformed::Error;
use sme_media::mmf_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $rate:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/smaf/", $name, ".mmf"));
        let golden = include_str!(concat!("fixtures/smaf/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, 1, "{}", $name);
        assert_eq!(header.bit_rate, ($rate as u64) * 4, "{}", $name);
        assert_eq!(header.data_offset, 92, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"adpcm_yamaha\""));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains("\"channels\": 1"));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("smaf_mono_4000", 4000);
    check!("smaf_mono_8000", 8000);
    check!("smaf_mono_22050", 22050);
    check!("smaf_mono_44100", 44100);
}

#[test]
fn a_file_without_mmmd_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
