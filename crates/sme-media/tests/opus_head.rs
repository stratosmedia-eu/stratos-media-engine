// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! OpusHead mappings and extradata from MP4 dOps and Matroska CodecPrivate.
use sme_media::opus_head::parse;

fn opus_head_from_dops(mp4: &[u8]) -> Vec<u8> {
    let at = mp4.windows(4).position(|window| window == b"dOps").expect("dOps box");
    let size_start = at.checked_sub(4).expect("dOps size offset");
    let box_size = u32::from_be_bytes(mp4[size_start..size_start + 4].try_into().expect("box size")) as usize;
    assert!(box_size >= 8);
    let payload = mp4.get(at + 4..size_start + box_size).expect("dOps payload");
    assert!(payload.len() >= 11);
    let mut out = b"OpusHead".to_vec();
    out.push(payload[0].saturating_add(1)); // MOV dOps version 0 maps to OpusHead version 1.
    out.push(payload[1]);
    out.extend_from_slice(&u16::from_be_bytes(payload[2..4].try_into().expect("pre-skip")).to_le_bytes());
    out.extend_from_slice(&u32::from_be_bytes(payload[4..8].try_into().expect("input rate")).to_le_bytes());
    out.extend_from_slice(&i16::from_be_bytes(payload[8..10].try_into().expect("output gain")).to_le_bytes());
    out.push(payload[10]);
    out.extend_from_slice(&payload[11..]);
    out
}

#[test]
fn mp4_dops_and_matroska_codecprivate_match_reference_probe() {
    let mp4 = include_bytes!("fixtures/h264_opus.mp4");
    let matroska = include_bytes!("fixtures/h264_opus.mkv");
    let dops_head = opus_head_from_dops(mp4);
    let mkv_at = matroska
        .windows(8)
        .position(|window| window == b"OpusHead")
        .expect("CodecPrivate OpusHead");
    let mkv_head = matroska
        .get(mkv_at..mkv_at + 19)
        .expect("complete CodecPrivate OpusHead");

    for bytes in [&dops_head[..], mkv_head] {
        let parsed = parse(Some(bytes), 0).expect("fixture OpusHead");
        assert_eq!((parsed.channels, parsed.pre_skip), (2, 312));
        assert_eq!((parsed.input_sample_rate, parsed.output_gain), (48_000, 0));
        assert_eq!(
            (parsed.mapping_family, parsed.stream_count, parsed.coupled_count),
            (0, 1, 1)
        );
        assert_eq!(parsed.channel_map, &[0, 1]);
        assert_eq!((parsed.channel_layout_mask, parsed.channel_layout), (3, Some("stereo")));
    }
}

fn mapped(family: u8, channels: u8, streams: u8, coupled: u8, map: &[u8]) -> Vec<u8> {
    let mut data = b"OpusHead".to_vec();
    data.extend([1, channels, 0x38, 0x01, 0x80, 0xbb, 0, 0, 0, 0, family]);
    if family != 0 {
        data.extend([streams, coupled]);
        data.extend_from_slice(map);
    }
    data
}

#[test]
fn mapping_family_layouts_counts_and_entries() {
    let family1 = mapped(1, 6, 4, 2, &[0, 4, 1, 2, 3, 5]);
    let parsed = parse(Some(&family1), 0).unwrap();
    assert_eq!((parsed.channel_layout_mask, parsed.channel_layout), (0x3f, Some("5.1")));
    assert_eq!(parsed.channel_map, &[0, 4, 1, 2, 3, 5]);

    let family2 = mapped(2, 4, 4, 0, &[0, 1, 2, 3]);
    let parsed2 = parse(Some(&family2), 0).unwrap();
    assert_eq!(
        (parsed2.channel_layout_mask, parsed2.channel_layout),
        (0, Some("ambisonic 1"))
    );
    let ambisonic_stereo = mapped(2, 3, 1, 0, &[0, 0, 0]);
    let parsed_ambi_stereo = parse(Some(&ambisonic_stereo), 0).unwrap();
    assert_eq!(
        (
            parsed_ambi_stereo.channel_layout_mask,
            parsed_ambi_stereo.channel_layout
        ),
        (3, Some("ambisonic 0+stereo"))
    );
    let family255 = mapped(255, 1, 1, 0, &[u8::MAX]);
    let unspecified = parse(Some(&family255), 0).unwrap();
    assert_eq!((unspecified.channel_layout_mask, unspecified.channel_layout), (0, None));
    assert!(parse(Some(&mapped(1, 9, 1, 0, &[0; 9])), 0).is_err());
    assert!(parse(Some(&mapped(1, 1, 0, 0, &[0])), 0).is_err());
    assert!(parse(Some(&mapped(1, 1, 1, 2, &[0])), 0).is_err());
    assert!(parse(Some(&mapped(1, 1, 128, 128, &[0])), 0).is_err());
    assert!(parse(Some(&mapped(1, 1, 1, 0, &[1])), 0).is_err());
    assert!(parse(Some(&mapped(2, 5, 1, 0, &[0; 5])), 0).is_err());
    assert!(parse(Some(&mapped(2, 228, 1, 0, &[0; 228])), 0).is_err());
    assert!(parse(Some(&mapped(3, 2, 1, 0, &[0; 2])), 0).is_err());
}

#[test]
fn version_channel_and_truncation_refusals() {
    let base = mapped(0, 2, 1, 1, &[]);
    for end in 0..base.len() {
        assert!(parse(Some(&base[..end]), 0).is_err());
    }
    let mut bad = base.clone();
    bad[8] = 16;
    assert!(parse(Some(&bad), 0).is_err());
    bad = base.clone();
    bad[9] = 0;
    assert!(parse(Some(&bad), 0).is_err());
    bad[9] = 3;
    assert!(parse(Some(&bad), 0).is_err());
}

#[test]
fn family_one_seven_channels_is_ffmpegs_6_1_layout() {
    // OpusHead, version 1, 7 channels, family 1, 4 streams, 3 coupled, map 0..6 (vorbis_data.c: 5.1 + back centre).
    let mut head = b"OpusHead".to_vec();
    head.extend_from_slice(&[1, 7, 0, 0, 0x80, 0xbb, 0, 0, 0, 0, 1, 4, 3, 0, 1, 2, 3, 4, 5, 6]);
    let parsed = sme_media::opus_head::parse(Some(&head), 0).expect("valid family 1 header");
    assert_eq!(parsed.channel_layout_mask, 0x70f);
    assert_eq!(parsed.channel_layout, Some("6.1"));
}

#[test]
fn opus_sample_fmt_constant_is_fltp() {
    assert_eq!(sme_media::opus_head::SAMPLE_FMT, "fltp");
}
