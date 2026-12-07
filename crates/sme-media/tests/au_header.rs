// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The AU header against ffprobe 6.1.1 on files the FFmpeg muxer wrote (`ffmpeg -f au`). The `.ffprobe.jsonc`
//! goldens hold `-show_format -show_streams -show_packets`; the first packet's `pos` is the offset of the first sample.
//! `block_align` is not in ffprobe's output and is checked by the unit tests only.

use sme_media::au_header::{parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $codec:literal, $bits:expr, $bit_rate:expr, $duration:expr, $offset:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/au/", $name, ".au"));
        let golden = include_str!(concat!("fixtures/au/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.bits_per_sample, $bits, "{}", $name);
        assert_eq!(header.bit_rate, $bit_rate, "{}", $name);
        assert_eq!(header.duration_samples, Some($duration), "{}", $name);
        assert_eq!(header.data_offset, $offset, "{}", $name);
        assert_eq!(probe_score(bytes), 100, "{}", $name);
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", header.channels)));
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains(&format!("\"bits_per_sample\": {}", header.bits_per_sample)));
        assert!(golden.contains(&format!("\"bit_rate\": \"{}\"", header.bit_rate)));
        assert!(golden.contains(&format!("\"duration_ts\": {}", $duration)));
        assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
        assert!(bytes.len() <= 65536);
        for len in 0..usize::try_from(header.data_offset).unwrap() {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("au_s16be_mono_8000", 8000, 1, "pcm_s16be", 16, 128_000, 400, 32);
    check!("au_mulaw_stereo_8000", 8000, 2, "pcm_mulaw", 8, 128_000, 400, 32);
    check!("au_alaw_mono_11025", 11025, 1, "pcm_alaw", 8, 88_200, 551, 32);
    check!("au_f32be_stereo_22050", 22050, 2, "pcm_f32be", 32, 1_411_200, 1103, 32);
    check!("au_s8_mono_16000", 16000, 1, "pcm_s8", 8, 128_000, 800, 32);
    check!("au_s24be_mono_8000", 8000, 1, "pcm_s24be", 24, 192_000, 400, 32);
    check!("au_s32be_mono_8000", 8000, 1, "pcm_s32be", 32, 256_000, 400, 32);
    check!("au_f64be_mono_8000", 8000, 1, "pcm_f64be", 64, 512_000, 400, 32);
    check!(
        "au_s16be_stereo_44100_meta",
        44100,
        2,
        "pcm_s16be",
        16,
        1_411_200,
        2205,
        72
    );
}

#[test]
fn annotation_tags_match_reference_ffprobe() {
    let bytes = include_bytes!("fixtures/au/au_s16be_stereo_44100_meta.au");
    let golden = include_str!("fixtures/au/au_s16be_stereo_44100_meta.ffprobe.jsonc");
    let header = parse(bytes).unwrap();
    assert_eq!(
        header.metadata,
        vec![
            ("title", "Tone".to_owned()),
            ("artist", "Haiku".to_owned()),
            ("album", "Chain".to_owned()),
            ("genre", "Test".to_owned()),
        ]
    );
    for (key, value) in &header.metadata {
        assert!(golden.contains(&format!("\"{key}\": \"{value}\"")), "{key}");
    }
    // The `comment` key is not one the reference keeps, and ffprobe does not show it.
    assert!(!golden.contains("\"comment\": \"x\""));
}

#[test]
fn a_truncated_annotation_is_malformed() {
    let bytes = include_bytes!("fixtures/au/au_s16be_stereo_44100_meta.au");
    assert!(matches!(parse(&bytes[..40]), Err(Error::Malformed(_))));
}

#[test]
fn a_bad_magic_is_malformed() {
    let mut bytes = include_bytes!("fixtures/au/au_s16be_mono_8000.au").to_vec();
    bytes[0] = b'x';
    assert!(matches!(parse(&bytes), Err(Error::Malformed(m)) if m.offset == 0));
    assert_eq!(probe_score(&bytes), 0);
}
