// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The ALP header against the pinned reference ffprobe 8.1.3-1. The `.tun` and `.pcm` fixtures are made with
//! `ffmpeg -f alp -c:a adpcm_ima_alp`; the goldens are read with `-f alp`, and the first packet's `pos` is the data offset.

use sme_media::alp_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $bit_rate:expr, $pos:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/alp/", $name, ".", "alp"));
        let golden = include_str!(concat!("fixtures/alp/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, "adpcm_ima_alp", "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(u32::from(header.channels), $channels, "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(header.data_offset, $pos, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"adpcm_ima_alp\""), "{}", $name);
        assert!(
            golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)),
            "{}",
            $name
        );
        assert!(
            golden.contains(&format!("\"channels\": {}", header.channels)),
            "{}",
            $name
        );
        assert!(golden.contains("\"bits_per_sample\": 4"), "{}", $name);
        assert!(
            golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)),
            "{}",
            $name
        );
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("alp_tun_mono_22050", 22_050, 1, 88_200, 16);
    check!("alp_tun_stereo_22050", 22_050, 2, 176_400, 16);
    check!("alp_pcm_mono_44100", 44_100, 1, 176_400, 20);
    check!("alp_pcm_stereo_32000", 32_000, 2, 256_000, 20);
    check!("alp_pcm_mono_8000", 8_000, 1, 32_000, 20);
}

#[test]
fn sample_rate_above_44100_is_refused_like_the_reference() {
    let mut bytes = include_bytes!("fixtures/alp/alp_pcm_mono_44100.alp").to_vec();
    bytes[16..20].copy_from_slice(&48_000u32.to_le_bytes());
    assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
}
