// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Westwood AUD header against the pinned reference ffprobe 8.1.3-1 (H264). The goldens are read with `-f wsaud`; each
//! file is one header and one chunk, built by hand (the reference has no AUD muxer). The first packet's `pos` is the
//! chunk's data, 8 bytes after the header's `data_offset` (the chunk preamble).

use sme_media::malformed::Error;
use sme_media::wsaud_header::{PROBE_SCORE, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $bits:expr, $bit_rate:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/wsaud/", $name, ".aud"));
        let golden = include_str!(concat!("fixtures/wsaud/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bits_per_coded_sample, $bits, "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(header.data_offset, 12, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", $codec)), "{}", $name);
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
        assert!(
            golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_coded_sample)),
            "{}",
            $name
        );
        // SND1 packets carry no position in the reference (`pos=N/A`); IMA packets start 8 bytes past the header.
        if header.codec_name != "westwood_snd1" {
            assert!(
                golden.contains(&format!("\"pos\": \"{}\"", header.data_offset + 8)),
                "{}",
                $name
            );
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("wsaud_ima_mono_22050", "adpcm_ima_ws", 22_050, 1, 4, 88_200);
    check!("wsaud_ima_stereo_44100", "adpcm_ima_ws", 44_100, 2, 4, 352_800);
    check!("wsaud_snd1_mono_11025", "westwood_snd1", 11_025, 1, 0, 0);
}

#[test]
fn stereo_snd1_is_refused_like_the_reference() {
    // The reference fails with "Not yet implemented in FFmpeg, patches welcome" on this header.
    let mut bytes = include_bytes!("fixtures/wsaud/wsaud_snd1_mono_11025.aud").to_vec();
    bytes[10] = 1;
    assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
}
