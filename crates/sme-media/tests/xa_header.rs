// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The XA header against the pinned reference ffprobe 8.1.3-1 on hand-built headers (the reference has no XA muxer).
//! The goldens hold the streams and the format; the values checked are the reference's.

use sme_media::malformed::Error;
use sme_media::xa_header::{PROBE_EXTENSION, parse, probe_score};

macro_rules! check {
    ($name:literal, $channels:expr, $rate:expr, $bit_rate:expr, $bits:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/xa/", $name, ".xa"));
        let golden = include_str!(concat!("fixtures/xa/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_EXTENSION, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"adpcm_ea_maxis_xa\""));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bit_rate\": \"{}\"", header.bit_rate)));
        // Every prefix shorter than the 24-byte header is an error, never a panic.
        for len in 0..24 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("xa_mono_22050_xa00", 1, 22050, 94_500, 16);
    check!("xa_stereo_44100_xai0", 2, 44100, 378_000, 16);
    check!("xa_stereo_8000_xaj0", 2, 8000, 68_571, 16);
    check!("xa_mono_11025_xa00_bits8", 1, 11025, 47_250, 8);
}

#[test]
fn a_file_without_an_xa_tag_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
