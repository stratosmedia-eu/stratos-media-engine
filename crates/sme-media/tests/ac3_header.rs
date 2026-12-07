// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! Reference first-frame checks and hand-built sync header edge cases.
use sme_media::ac3_header::parse;
fn bits(fields: &[(u32, usize)]) -> Vec<u8> {
    let bit_count: usize = fields.iter().map(|(_, width)| width).sum();
    let mut bytes = vec![0; 7.max(bit_count.div_ceil(8))];
    let mut pos = 0;
    for &(value, width) in fields {
        for shift in (0..width).rev() {
            bytes[pos / 8] |= u8::try_from((value >> shift) & 1).unwrap() << (7 - pos % 8);
            pos += 1;
        }
    }
    bytes
}
fn ac3(rate: u32, size: u32, id: u32, mode: u32, lfe: u32) -> Vec<u8> {
    let mut fields = vec![(0xb77, 16), (0, 16), (rate, 2), (size, 6), (id, 5), (0, 3), (mode, 3)];
    if mode == 2 {
        fields.push((0, 2));
    } else {
        if mode & 1 != 0 && mode != 1 {
            fields.push((0, 2));
        }
        if mode & 4 != 0 {
            fields.push((0, 2));
        }
    }
    fields.push((lfe, 1));
    bits(&fields)
}
fn eac3(rate: u32, extra: u32, size: u32, kind: u32, sub: u32, id: u32) -> Vec<u8> {
    bits(&[
        (0xb77, 16),
        (kind, 2),
        (sub, 3),
        (size, 11),
        (rate, 2),
        (extra, 2),
        (7, 3),
        (1, 1),
        (id, 5),
    ])
}
fn truncations(bytes: &[u8]) {
    for len in 0..7 {
        assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
    }
}
#[test]
fn first_headers_match_reference_ffprobe() {
    macro_rules! check {
        ($name:literal, $channels:expr, $rate:expr, $layout:literal) => {{
            let bytes = include_bytes!(concat!("fixtures/ac3/", $name));
            let golden = include_str!(concat!("fixtures/ac3/", $name, ".probe.jsonc"));
            let h = parse(bytes).unwrap();
            assert_eq!((h.sample_rate, h.channels, h.bit_rate), (48000, $channels, $rate));
            assert_eq!(h.channel_layout(), Some($layout));
            assert_eq!(h.frame_size, $rate * 1536 / (8 * 48000));
            assert!(golden.contains(&format!("\"sample_rate\":\"{}\"", h.sample_rate)));
            assert!(golden.contains(&format!("\"channels\":{}", h.channels)));
            assert!(golden.contains(&format!("\"bit_rate\":\"{}\"", h.bit_rate)));
            assert!(golden.contains(concat!("\"channel_layout\":\"", $layout, "\"")));
            assert!(bytes.len() <= 65536);
            truncations(bytes);
        }};
    }
    check!("ac3_mono.ac3", 1, 96000, "mono");
    check!("ac3_51.ac3", 6, 384000, "5.1(side)");
    check!("eac3_mono.eac3", 1, 96000, "mono");
    check!("eac3_51.eac3", 6, 384000, "5.1(side)");
}
#[test]
fn reduced_rates_blocks_frame_types_and_ids() {
    for (code, expected) in [(0, 24000), (1, 22050), (2, 16000)] {
        let bytes = eac3(3, code, 383, 1, 0, 16);
        let h = parse(&bytes).unwrap();
        assert_eq!((h.sample_rate, h.num_blocks, h.frame_size), (expected, 6, 768));
        assert_eq!((h.frame_type, h.substream_id, h.channels), (Some(1), Some(0), 6));
        assert_eq!(h.bit_rate, 8 * 768 * expected / (6 * 256));
        truncations(&bytes);
    }
    for (code, blocks) in [(0, 1), (1, 2), (2, 3), (3, 6)] {
        for id in 11..=16 {
            let h = parse(&eac3(0, code, 383, 2, 0, id)).unwrap();
            assert_eq!((h.num_blocks, h.bitstream_id, h.frame_type), (blocks, id, Some(2)));
        }
    }
    for (id, rate, bitrate) in [
        (0, 32000, 128000),
        (8, 32000, 128000),
        (9, 16000, 64000),
        (10, 8000, 32000),
    ] {
        let h = parse(&ac3(2, 16, id, 7, 1)).unwrap();
        assert_eq!(
            (h.sample_rate, h.bit_rate, h.frame_size, h.channels),
            (rate, bitrate, 768, 6)
        );
        assert_eq!((h.frame_type, h.substream_id), (None, None));
    }
    for (size, expected) in [(36, 2786), (37, 2788)] {
        assert_eq!(parse(&ac3(1, size, 8, 7, 1)).unwrap().frame_size, expected);
    }
    for mode in 0..8 {
        for lfe in 0..2 {
            let h = parse(&ac3(0, 37, 8, mode, lfe)).unwrap();
            assert_eq!(h.channels, h.channel_layout_mask.count_ones());
        }
    }
}
fn dependent_map(channel_map: u32, substream_id: u32) -> Vec<u8> {
    bits(&[
        (0xb77, 16),
        (1, 2),
        (substream_id, 3),
        (383, 11),
        (0, 2),
        (0, 2),
        (7, 3),
        (1, 1),
        (16, 5),
        (0, 5),
        (0, 1),
        (1, 1),
        (channel_map, 16),
    ])
}

#[test]
fn eac3_metadata_rejects_substreams_and_oversized_dependent_maps() {
    assert!(parse(&eac3(0, 0, 383, 0, 1, 16)).is_err());
    assert!(parse(&dependent_map(1, 1)).is_err());
    assert!(parse(&dependent_map(0xffff, 0)).is_err());
    assert!(parse(&dependent_map(1, 0)[..8]).is_err());
    let accepted = parse(&dependent_map(1, 0)).unwrap();
    assert_eq!(accepted.substream_id, Some(0));
}

#[test]
fn malformed_sync_reserved_codes_and_small_frames() {
    let mut bad_sync = ac3(0, 0, 8, 1, 0);
    bad_sync[0] = 0;
    for bytes in [
        bad_sync,
        ac3(3, 0, 8, 1, 0),
        ac3(0, 38, 8, 1, 0),
        ac3(0, 0, 17, 1, 0),
        eac3(3, 3, 383, 0, 0, 16),
        eac3(0, 0, 383, 3, 0, 16),
        eac3(0, 0, 2, 0, 0, 16),
    ] {
        let error = parse(&bytes).unwrap_err();
        assert!(error.offset < 7);
        assert!(!error.reason.is_empty());
    }
    assert_eq!(parse(&eac3(0, 0, 3, 0, 0, 16)).unwrap().frame_size, 8);
}
