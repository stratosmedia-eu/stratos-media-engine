// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The APM header against the pinned reference ffprobe 8.1.3-1. The fixtures are made with `ffmpeg -f apm -c:a
//! adpcm_ima_apm`; the goldens are read with `-f apm`, and the first packet's `pos` is the data offset (100).

use sme_media::apm_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $channels:expr, $rate:expr, $duration:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/apm/", $name, ".apm"));
        let golden = include_str!(concat!("fixtures/apm/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, "adpcm_ima_apm", "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.duration_samples, $duration, "{}", $name);
        assert_eq!(header.bits_per_coded_sample, 4, "{}", $name);
        assert_eq!(header.data_offset, 100, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"adpcm_ima_apm\""), "{}", $name);
        assert!(
            golden.contains(&format!("\"channels\": {}", header.channels)),
            "{}",
            $name
        );
        assert!(
            golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)),
            "{}",
            $name
        );
        assert!(
            golden.contains(&format!("\"duration_ts\": {}", header.duration_samples)),
            "{}",
            $name
        );
        assert!(golden.contains("\"pos\": \"100\""), "{}", $name);
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("apm_mono_22050", 1, 22_050, 11_026);
    check!("apm_stereo_44100", 2, 44_100, 13_230);
}

#[test]
fn saved_samples_are_refused_like_the_reference() {
    let mut bytes = include_bytes!("fixtures/apm/apm_mono_22050.apm").to_vec();
    bytes[40..44].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
}
