// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The codec2 header against the pinned reference ffprobe 8.1.3-1 on hand-built `.c2` headers (the reference's encoder needs
//! libcodec2 here). The goldens are read with `-f codec2`; the first packet's `pos` is the header length, 7.

use sme_media::codec2_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $mode:expr, $bit_rate:expr, $frame:expr, $align:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/codec2/", $name, ".c2"));
        let golden = include_str!(concat!("fixtures/codec2/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.mode, $mode, "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(header.frame_size, $frame, "{}", $name);
        assert_eq!(header.block_align, $align, "{}", $name);
        assert_eq!(header.data_offset, 7, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"codec2\""));
        assert!(golden.contains("\"sample_rate\": \"8000\""));
        assert!(golden.contains("\"channels\": 1"));
        assert!(golden.contains(&format!("\"bit_rate\": \"{}\"", header.bit_rate)));
        assert!(golden.contains("\"pos\": \"7\""));
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("codec2_mode_3200", 0, 3200, 160, 8);
    check!("codec2_mode_2400", 1, 2400, 160, 6);
    check!("codec2_mode_1300", 4, 1400, 320, 7);
    check!("codec2_mode_700c", 8, 800, 320, 4);
}

#[test]
fn a_file_without_the_magic_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
