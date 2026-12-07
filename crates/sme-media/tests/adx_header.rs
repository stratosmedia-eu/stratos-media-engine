// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The ADX header against the pinned reference ffprobe 8.1.3-1 on files the reference's muxer wrote (`ffmpeg -c:a adpcm_adx
//! -f adx`). The `.ffprobe.jsonc` goldens hold `-show_streams -show_packets`; the first packet's `pos` is the header
//! size, the offset of the first block.

use sme_media::adx_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $bit_rate:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/adx/", $name, ".adx"));
        let golden = include_str!(concat!("fixtures/adx/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.codec_name, "adpcm_adx", "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bit_rate\": \"{}\"", header.bit_rate)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        // Every prefix shorter than the header is an error, never a panic.
        for len in 0..usize::try_from(header.data_offset).unwrap() {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("adx_mono_22050", 22050, 1, 99_225);
    check!("adx_stereo_44100", 44100, 2, 396_900);
    check!("adx_mono_8000", 8000, 1, 36_000);
    check!("adx_stereo_22050", 22050, 2, 198_450);
}
