// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! ASC fixtures and independently constructed signalling/truncation cases.
use sme_media::mpeg4audio::parse;
fn bits(fields: &[(u32, usize)]) -> Vec<u8> {
    let mut result = vec![];
    let mut pos = 0;
    for &(value, width) in fields {
        for shift in (0..width).rev() {
            if pos % 8 == 0 {
                result.push(0);
            }
            let last = result.last_mut().unwrap();
            *last |= u8::try_from((value >> shift) & 1).unwrap() << (7 - pos % 8);
            pos += 1;
        }
    }
    result
}
fn truncated(bytes: &[u8]) {
    for len in 0..bytes.len() {
        assert!(parse(&bytes[..len]).is_err(), "prefix {len}: {bytes:x?}");
    }
}
#[test]
fn container_configs_match_committed_probe_goldens() {
    let mp4 = include_bytes!("fixtures/h264_aac.mp4");
    let mkv = include_bytes!("fixtures/h264_aac.mkv");
    // esds DecoderSpecificInfo; CodecPrivate at offset 525 with a three-byte EBML header.
    for (bytes, golden) in [
        (
            &mp4[1139..1144],
            include_str!("../../../corpus/golden/fixtures-probe/h264_aac.mp4.probe.json"),
        ),
        (
            &mkv[528..533],
            include_str!("../../../corpus/golden/fixtures-probe/h264_aac.mkv.probe.json"),
        ),
    ] {
        let c = parse(bytes).unwrap();
        assert_eq!(c.profile_name(), Some("LC"));
        assert_eq!((c.sample_rate, c.channels), (8000, 1));
        assert_eq!(c.rfc6381_codec(), "mp4a.40.2");
        assert!(golden.contains(&format!("\"profile\": \"{}\"", c.profile_name().unwrap())));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", c.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", c.channels)));
    }
}
#[test]
fn explicit_sbr_ps_escape_and_sample_rate() {
    for object in [5, 29] {
        let bytes = bits(&[(object, 5), (7, 4), (1, 4), (4, 4), (2, 5), (0, 3)]);
        let c = parse(&bytes).unwrap();
        assert_eq!((c.object_type, c.sample_rate, c.channels), (2, 22050, 1));
        assert_eq!(c.extension_sample_rate, Some(44100));
        assert_eq!(c.sbr, Some(true));
        assert_eq!(c.profile_name(), Some(if object == 29 { "HE-AACv2" } else { "HE-AAC" }));
        assert_eq!(c.rfc6381_codec(), format!("mp4a.40.{object}"));
        truncated(&bytes);
    }
    let bytes = bits(&[(31, 5), (2, 6), (4, 4), (2, 4)]);
    assert_eq!(parse(&bytes).unwrap().object_type, 34);
    truncated(&bytes);
    let bytes = bits(&[(2, 5), (15, 4), (12345, 24), (2, 4), (4, 3)]);
    let c = parse(&bytes).unwrap();
    assert_eq!((c.sample_rate, c.frame_length_short), (12345, Some(true)));
    truncated(&bytes);
}
#[test]
fn implicit_sync_extension_and_disabled_sbr() {
    for (enabled, rate, ps, expected) in [(1, 4, 1, "HE-AACv2"), (1, 7, 0, "LC"), (0, 0, 1, "LC")] {
        let mut fields = vec![(2, 5), (7, 4), (1, 4), (0, 3), (0x2b7, 11), (5, 5), (enabled, 1)];
        if enabled != 0 {
            fields.extend([(rate, 4)]);
        }
        fields.extend([(0x548, 11), (ps, 1)]);
        assert_eq!(parse(&bits(&fields)).unwrap().profile_name(), Some(expected));
    }
    // As FFmpeg: a sync extension cut after its marker leaves the base config (AAC-LC, no SBR); only a cut base
    // header is malformed.
    let bytes = bits(&[
        (2, 5),
        (7, 4),
        (1, 4),
        (0, 3),
        (0x2b7, 11),
        (5, 5),
        (1, 1),
        (15, 4),
        (44100, 24),
    ]);
    assert!(parse(&bytes[..1]).is_err());
    for len in 2..bytes.len() {
        let config = parse(&bytes[..len]).expect("the base config stands");
        assert_eq!(
            (config.profile_name(), config.extension_sample_rate),
            (Some("LC"), None),
            "len {len}"
        );
    }
    let full = parse(&bytes).expect("complete");
    assert_eq!(
        (full.profile_name(), full.extension_sample_rate),
        (Some("HE-AAC"), Some(44100))
    );
    truncated(&[0x12, 0x10]);
    let eld = bits(&[(31, 5), (7, 6), (4, 4), (2, 4), (1, 1)]);
    assert_eq!(parse(&eld).unwrap().frame_length_short, Some(true));
    truncated(&eld);
}
#[test]
fn als_header_and_core_coder_delay_are_checked() {
    let bytes = bits(&[
        (31, 5),
        (4, 6),
        (4, 4),
        (2, 4),
        (0, 5),
        (0x414c5300, 32),
        (48000, 32),
        (100, 32),
        (5, 16),
    ]);
    let c = parse(&bytes).unwrap();
    assert_eq!(
        (c.object_type, c.sample_rate, c.channels, c.channel_configuration),
        (36, 48000, 6, 0)
    );
    truncated(&bytes);
    let bytes = bits(&[(2, 5), (4, 4), (2, 4), (0, 1), (1, 1), (123, 14), (0, 1)]);
    assert!(parse(&bytes).is_ok());
    truncated(&bytes);
}
