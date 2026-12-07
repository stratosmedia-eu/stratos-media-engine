// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-03: hostile and unusual input to the E-AC-3 decoder (security.md): flipped bits in streams that use AHT, spectral
//! extension and dependent frames, every truncation of a frame, random bytes after a valid header, substreams the
//! decoder skips, and the output layout of dependent frames. Nothing may panic or hang; damage is concealed.
use sme_media::ac3::decoder::{Ac3Decoder, DecodeError, DecodedFrame, DecoderOptions, Downmix, Pcm, Precision};
use sme_media::ac3::header::parse_header;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}/{name}")).unwrap()
}

fn options() -> DecoderOptions {
    DecoderOptions::default()
}

/// Decodes a whole stream, returning the frames; stops at the first error.
fn decode_stream(data: &[u8], opts: DecoderOptions) -> Vec<DecodedFrame> {
    let mut decoder = Ac3Decoder::new(opts).unwrap();
    let (mut offset, mut frames) = (0, Vec::new());
    while offset < data.len() {
        let Ok(out) = decoder.decode(&data[offset..]) else {
            break;
        };
        if out.consumed == 0 {
            break;
        }
        offset += out.consumed;
        frames.extend(out.frame);
    }
    frames
}

/// Every E-AC-3 fixture whose name starts with `prefix`.
fn eac3_fixtures(prefix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(DIR)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with(prefix) && n.ends_with(".eac3"))
        .collect();
    names.sort();
    names
}

#[test]
fn the_fixed_point_decoder_refuses_e_ac3_like_ffmpeg_has_none() {
    let data = fixture("eac3_st_192k.eac3");
    let mut opts = options();
    opts.precision = Precision::Fixed;
    let err = Ac3Decoder::new(opts).unwrap().decode(&data).unwrap_err();
    assert!(matches!(err, DecodeError::Unsupported(_)), "{err}");
}

#[test]
fn flipped_bits_in_aht_spx_and_dependent_streams_never_panic_and_are_detected() {
    for name in [
        "eac3_synth_aht_51_gaq3.eac3",
        "eac3_synth_spx_aht_st.eac3",
        "eac3_synth_spx_51_wide.eac3",
        "eac3_synth_dep_71.eac3",
    ] {
        let original = fixture(name);
        let mut damaged_seen = false;
        for bit in (60..8 * original.len().min(2500)).step_by(173) {
            let mut data = original.clone();
            data[bit / 8] ^= 0x80 >> (bit % 8);
            damaged_seen |= decode_stream(&data, options()).iter().any(|f| f.damaged);
        }
        assert!(damaged_seen, "{name}: some flips must be detected as damage");
    }
}

#[test]
fn every_truncation_of_a_frame_is_handled() {
    for name in [
        "eac3_synth_spx_aht_st.eac3",
        "eac3_synth_dep_61.eac3",
        "eac3_noise_51_cpl.eac3",
    ] {
        let original = fixture(name);
        for len in 0..original.len().min(1900) {
            let mut decoder = Ac3Decoder::new(options()).unwrap();
            match decoder.decode(&original[..len]) {
                Ok(out) => {
                    if let Some(frame) = out.frame {
                        // an incomplete frame is concealed, never silently accepted as good
                        let size = usize::from(parse_header(&original).unwrap().frame_size);
                        assert!(frame.damaged || len >= size, "{name} len {len}");
                    }
                }
                Err(DecodeError::Header(_)) => {}
                Err(other) => panic!("{name} len {len}: {other}"),
            }
        }
    }
}

#[test]
fn an_additional_substream_is_refused_by_the_header_like_ffmpeg_parses_it() {
    let mut data = fixture("eac3_noise_st.eac3");
    data[2] |= 0x08; // substream id 1
    let err = Ac3Decoder::new(options()).unwrap().decode(&data).unwrap_err();
    assert_eq!(err, DecodeError::Header(sme_media::ac3::header::HeaderError::FrameType));
}

#[test]
fn a_dependent_frame_without_its_independent_frame_is_skipped() {
    let data = fixture("eac3_synth_dep_71.eac3");
    let first = usize::from(parse_header(&data).unwrap().frame_size);
    let rest = &data[first..];
    let dependent = parse_header(rest).unwrap();
    let out = Ac3Decoder::new(options()).unwrap().decode(rest).unwrap();
    assert!(out.frame.is_none());
    assert_eq!(out.consumed, usize::from(dependent.frame_size));
}

#[test]
fn a_dependent_frame_extends_the_layout_of_its_independent_frame() {
    // 5.1(side) plus a back left/right pair is 7.1; plus the back centre is 6.1
    for (name, mask, channels) in [
        ("eac3_synth_dep_71.eac3", 0x63F_u64, 8),
        ("eac3_synth_dep_61.eac3", 0x70F, 7),
    ] {
        let data = fixture(name);
        let first = parse_header(&data).unwrap();
        let frames = decode_stream(&data, options());
        assert_eq!(
            frames.len(),
            2,
            "{name}: each independent frame takes its dependent frame with it"
        );
        for frame in &frames {
            assert_eq!(frame.channel_layout, mask, "{name}");
            let Pcm::Float(planes) = &frame.pcm else { panic!() };
            assert_eq!(planes.len(), channels);
            assert!(!frame.damaged);
            assert!(frame.bit_rate > first.bit_rate, "the bit rate counts both frames");
        }
    }
}

#[test]
fn dependent_frames_downmix_to_the_requested_layout() {
    for (downmix, channels) in [(Downmix::Stereo, 2), (Downmix::Mono, 1)] {
        let frames = decode_stream(
            &fixture("eac3_synth_dep_71.eac3"),
            DecoderOptions {
                downmix: Some(downmix),
                ..options()
            },
        );
        assert_eq!(frames.len(), 2);
        let Pcm::Float(planes) = &frames[0].pcm else { panic!() };
        assert_eq!(planes.len(), channels);
    }
}

#[test]
fn consistent_noise_generation_is_deterministic_across_decoders() {
    // AHT zero-mantissa dithering and spectral extension noise both come from the seeded generator
    for name in [
        "eac3_synth_aht_51_gaq3.eac3",
        "eac3_synth_spx_st_atten.eac3",
        "eac3_synth_dep_71.eac3",
    ] {
        let data = fixture(name);
        let opts = DecoderOptions {
            cons_noisegen: true,
            ..options()
        };
        assert_eq!(decode_stream(&data, opts), decode_stream(&data, opts), "{name}");
        // decoding the second frame alone gives what decoding it after the first does
        let first = usize::from(parse_header(&data).unwrap().frame_size);
        let skipped = decode_stream(&data[first..], opts);
        let all = decode_stream(&data, opts);
        if name != "eac3_synth_dep_71.eac3" {
            // the transform has memory of the previous frame, but the noise does not: same frame count
            assert_eq!(skipped.len() + 1, all.len(), "{name}");
        }
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    #[test]
    fn random_bytes_after_a_valid_header_never_panic(tail in proptest::collection::vec(proptest::num::u8::ANY, 0..2048), which in 0usize..4) {
        // the bit stream information of real streams (mono, stereo, 5.1, 5.1 with AHT), then noise: the audio frame
        // syntax and the block parser see hostile data
        let names = ["eac3_noise_mono.eac3", "eac3_noise_st_cpl.eac3", "eac3_noise_51.eac3", "eac3_synth_aht_51_gaq3.eac3"];
        let mut data = fixture(names[which])[..12].to_vec();
        data.extend_from_slice(&tail);
        let mut d = Ac3Decoder::new(options()).unwrap();
        let _ = d.decode(&data);
        let _ = d.decode(&data);
    }

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
        let _ = Ac3Decoder::new(options()).unwrap().decode(&data);
    }

    #[test]
    fn a_flipped_byte_in_any_fixture_never_panics(index in 0usize..20_000, value in proptest::num::u8::ANY, which in 0usize..64) {
        let names = eac3_fixtures("eac3_");
        let mut data = fixture(&names[which % names.len()]);
        let at = index % data.len();
        data[at] = value;
        for downmix in [None, Some(Downmix::Stereo), Some(Downmix::Mono)] {
            let _ = decode_stream(&data, DecoderOptions { downmix, ..options() });
        }
    }
}
