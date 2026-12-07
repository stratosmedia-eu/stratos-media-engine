// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The SoX header against the pinned reference ffprobe 8.1.3-1 on files the reference's muxer wrote (`ffmpeg -c:a pcm_s32le|be
//! -f sox`, with and without `-metadata comment=hello`). The goldens hold the streams, the format and the first packet:
//! its `pos` is the offset of the first audio sample.

use sme_media::malformed::Error;
use sme_media::sox_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $offset:expr, $comment:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/sox/", $name, ".sox"));
        let golden = include_str!(concat!("fixtures/sox/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.bit_rate, ($rate as u64) * 32 * ($channels as u64), "{}", $name);
        assert_eq!(header.data_offset, $offset, "{}", $name);
        assert_eq!(header.comment, $comment, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"bit_rate\": \"{}\"", header.bit_rate)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        if !header.comment.is_empty() {
            assert!(golden.contains("\"comment\": \"hello\""));
        }
        // Every prefix shorter than the first sample is an error, never a panic.
        for len in 0..usize::try_from(header.data_offset).unwrap() {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("sox_mono_8000_le", "pcm_s32le", 8000, 1, 32, b"");
    check!("sox_stereo_22050_le", "pcm_s32le", 22050, 2, 32, b"");
    check!("sox_mono_22050_be", "pcm_s32be", 22050, 1, 32, b"");
    check!("sox_stereo_8000_be", "pcm_s32be", 8000, 2, 32, b"");
    check!("sox_mono_8000_le_comment", "pcm_s32le", 8000, 1, 40, b"hello");
    check!("sox_stereo_22050_le_comment", "pcm_s32le", 22050, 2, 40, b"hello");
    check!("sox_mono_22050_be_comment", "pcm_s32be", 22050, 1, 40, b"hello");
    check!("sox_stereo_8000_be_comment", "pcm_s32be", 8000, 2, 40, b"hello");
}

#[test]
fn a_file_that_is_not_sox_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
