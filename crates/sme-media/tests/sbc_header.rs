// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The SBC frame header against the pinned reference ffprobe 8.1.3-1 on files the reference's encoder wrote (`ffmpeg -c:a sbc
//! -f sbc`, and `-msbc 1` for mSBC). The `.ffprobe.jsonc` goldens hold the first two packets: the first packet's `size`
//! is the frame length and the second packet's `pos` is where the first frame ends.

use sme_media::malformed::Error;
use sme_media::sbc_header::parse;

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $samples:expr, $length:expr, $msbc:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/sbc/", $name, ".sbc"));
        let golden = include_str!(concat!("fixtures/sbc/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.frame_samples, $samples, "{}", $name);
        assert_eq!(header.frame_length, $length, "{}", $name);
        assert_eq!(header.msbc, $msbc, "{}", $name);
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"size\": \"{}\"", header.frame_length)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.frame_length)));
        // The next frame has the same layout (a constant bit pool), and starts where the first one ends.
        assert_eq!(parse(&bytes[header.frame_length..]).unwrap(), header, "{}", $name);
        // Every prefix shorter than the three header bytes is an error, never a panic.
        for len in 0..3 {
            assert!(
                matches!(parse(&bytes[..len]), Err(Error::Malformed(_))),
                "prefix {len} of {}",
                $name
            );
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("sbc_mono_16000", 16_000, 1, 128, 128, false);
    check!("sbc_mono_32000", 32_000, 1, 128, 64, false);
    check!("sbc_stereo_44100", 44_100, 2, 128, 47, false);
    check!("sbc_stereo_48000", 48_000, 2, 128, 43, false);
    check!("msbc_mono_16000", 16_000, 1, 120, 57, true);
}
