// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The AST header against the pinned reference ffprobe 8.1.3-1 (H263). The goldens are read with `-f ast`; the first
//! packet's `pos` is the data offset. The three `ast_pcm16_*` files are made with `ffmpeg -f ast` (16-bit planar PCM);
//! the three `_hand` files are built around the reference header (ADPCM AFC tag, an unknown tag, a zero duration).

use sme_media::ast_header::{DATA_OFFSET, PROBE_STRONG, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $codec:literal, $rate:expr, $channels:expr, $duration:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/ast/", $name, ".ast"));
        let golden = include_str!(concat!("fixtures/ast/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, Some($codec), "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(u32::from(header.channels), $channels, "{}", $name);
        assert_eq!(header.duration_samples, $duration, "{}", $name);
        assert_eq!(header.bits_per_sample, 16, "{}", $name);
        assert_eq!(header.data_offset, DATA_OFFSET, "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_STRONG, "{}", $name);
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
            golden.contains(&format!("\"duration_ts\": {}", header.duration_samples)),
            "{}",
            $name
        );
        assert!(
            golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)),
            "{}",
            $name
        );
    }};
}

#[test]
fn pcm_headers_match_reference_ffprobe() {
    check!("ast_pcm16_planar_mono_48000", "pcm_s16be_planar", 48_000, 1, 12_000);
    check!("ast_pcm16_planar_stereo_32000", "pcm_s16be_planar", 32_000, 2, 8_000);
    check!("ast_pcm16_planar_4ch_22050", "pcm_s16be_planar", 22_050, 4, 4_410);
}

#[test]
fn hand_built_headers_match_reference_ffprobe() {
    check!("ast_adpcm_afc_tag_hand", "adpcm_afc", 48_000, 1, 24_000);
    check!("ast_zero_duration_hand", "pcm_s16be_planar", 48_000, 1, 0);
}

#[test]
fn unknown_tag_has_no_codec_like_the_reference() {
    // The reference reads this header; its JSON has no codec_name for the unknown codec (compact output says `unknown`).
    let bytes = include_bytes!("fixtures/ast/ast_unknown_tag_hand.ast");
    let golden = include_str!("fixtures/ast/ast_unknown_tag_hand.ffprobe.jsonc");
    let header = parse(bytes).unwrap();
    assert_eq!(header.codec_name, None);
    assert!(!golden.contains("\"codec_name\""));
    assert!(golden.contains("\"codec_type\": \"audio\""));
    assert_eq!(header.sample_rate, 48_000);
}

#[test]
fn headers_outside_the_served_fields_are_refused_like_the_reference() {
    // Depth 8 is "Invalid data found" in the reference: here SME cannot read it yet (Unsupported).
    let mut eight_bit = include_bytes!("fixtures/ast/ast_pcm16_planar_mono_48000.ast").to_vec();
    eight_bit[10..12].copy_from_slice(&8u16.to_be_bytes());
    assert!(matches!(parse(&eight_bit), Err(Error::Unsupported(_))));
}
