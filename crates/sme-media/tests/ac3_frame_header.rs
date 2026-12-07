// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-01: the codec's full frame header reader (`ac3::header`) against the probe's light reader (`ac3_header`) and
//! against the reference ffprobe captures, on every frame of the AC-3 and E-AC-3 fixtures.
use sme_media::ac3::defs::Eac3FrameType;
use sme_media::ac3::header::{HeaderError, find_syncword, parse_header};
use sme_media::ac3_header;

/// Splits a raw elementary stream into frames by walking the frame sizes the header gives.
fn frames(name: &str) -> Vec<(usize, Vec<u8>)> {
    let path = format!("{}/tests/fixtures/ac3/{name}", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(path).unwrap();
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let header = parse_header(&data[offset..]).unwrap();
        let size = usize::from(header.frame_size);
        out.push((offset, data[offset..offset + size].to_vec()));
        offset += size;
    }
    assert_eq!(offset, data.len(), "frames of {name} must tile the file exactly");
    out
}

#[test]
fn full_header_agrees_with_the_probe_on_every_frame() {
    for name in ["ac3_mono.ac3", "ac3_51.ac3", "eac3_mono.eac3", "eac3_51.eac3"] {
        let all = frames(name);
        assert!(all.len() > 4, "{name}: expected several frames");
        for (offset, frame) in all {
            let full = parse_header(&frame).unwrap();
            let probe = ac3_header::parse(&frame).unwrap();
            let context = format!("{name} @ {offset}");
            assert_eq!(u32::from(full.sync_word), probe.sync_word, "{context}");
            assert_eq!(u32::from(full.bitstream_id), probe.bitstream_id, "{context}");
            assert_eq!(full.sample_rate, probe.sample_rate, "{context}");
            assert_eq!(u32::from(full.frame_size), probe.frame_size, "{context}");
            assert_eq!(full.bit_rate, probe.bit_rate, "{context}");
            assert_eq!(u32::from(full.channel_mode), probe.channel_mode, "{context}");
            assert_eq!(full.lfe_on, probe.lfe, "{context}");
            assert_eq!(u32::from(full.channels), probe.channels, "{context}");
            assert_eq!(full.channel_layout, u64::from(probe.channel_layout_mask), "{context}");
            assert_eq!(u32::from(full.num_blocks), probe.num_blocks, "{context}");
            match probe.frame_type {
                None => assert_eq!(full.frame_type, Eac3FrameType::Ac3Convert, "{context}"),
                Some(code) => {
                    assert_eq!(
                        Some(full.frame_type),
                        Eac3FrameType::from_code(u8::try_from(code).unwrap()),
                        "{context}"
                    );
                    assert_eq!(Some(u32::from(full.substream_id)), probe.substream_id, "{context}");
                }
            }
            assert_eq!(full.channel_map_present, probe.channel_map.is_some(), "{context}");
            assert!(full.bits_read <= frame.len() * 8, "{context}");
        }
    }
}

#[test]
fn full_header_matches_the_reference_ffprobe_capture() {
    let cases = [
        ("ac3_mono.ac3", include_str!("fixtures/ac3/ac3_mono.ac3.probe.jsonc")),
        ("ac3_51.ac3", include_str!("fixtures/ac3/ac3_51.ac3.probe.jsonc")),
        (
            "eac3_mono.eac3",
            include_str!("fixtures/ac3/eac3_mono.eac3.probe.jsonc"),
        ),
        ("eac3_51.eac3", include_str!("fixtures/ac3/eac3_51.eac3.probe.jsonc")),
    ];
    for (name, golden) in cases {
        let first = &frames(name)[0].1;
        let h = parse_header(first).unwrap();
        assert!(
            golden.contains(&format!("\"sample_rate\":\"{}\"", h.sample_rate)),
            "{name}"
        );
        assert!(golden.contains(&format!("\"channels\":{}", h.channels)), "{name}");
        assert!(golden.contains(&format!("\"bit_rate\":\"{}\"", h.bit_rate)), "{name}");
        // An encoder-made stream has no mixing or language metadata worth keeping: defaults stay.
        assert_eq!(h.center_mix_level, 5, "{name}");
        assert_eq!(h.surround_mix_level, 6, "{name}");
    }
}

#[test]
fn syncword_search_finds_the_first_frame_after_junk() {
    let (_, frame) = &frames("ac3_51.ac3")[0];
    let mut stream = vec![0x12, 0x34, 0x56];
    stream.extend_from_slice(frame);
    let at = find_syncword(&stream).unwrap();
    assert!(parse_header(&stream[at..]).is_ok());
}

#[test]
fn every_prefix_of_a_header_is_refused_without_panic() {
    for name in ["ac3_51.ac3", "eac3_51.eac3"] {
        let (_, frame) = &frames(name)[0];
        let needed = parse_header(frame).unwrap().bits_read.div_ceil(8);
        for len in 0..needed {
            assert!(parse_header(&frame[..len]).is_err(), "{name} prefix {len}");
        }
        assert!(parse_header(&frame[..needed]).is_ok(), "{name} exact header");
    }
    assert_eq!(parse_header(&[0x0b, 0x77]), Err(HeaderError::Truncated));
}
