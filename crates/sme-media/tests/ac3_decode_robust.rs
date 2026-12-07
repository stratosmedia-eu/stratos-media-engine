// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-02: hostile and unusual input to the AC-3 decoder (security.md): random bytes, flipped bits, truncation, byte
//! swapped streams, leading junk, E-AC-3 in the fixed-point decoder, options out of range. Nothing may panic or hang; damage is concealed.
use sme_media::ac3::decoder::{Ac3Decoder, DecodeError, DecoderOptions, Downmix, Pcm, Precision};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}/{name}")).unwrap()
}

fn options(precision: Precision) -> DecoderOptions {
    DecoderOptions {
        precision,
        ..DecoderOptions::default()
    }
}

/// The frames of a stream with their PCM (planar) as bytes, for comparing two decodes.
fn decode_stream(data: &[u8], opts: DecoderOptions) -> Vec<(Vec<u8>, bool)> {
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
        if let Some(f) = out.frame {
            let bytes = match &f.pcm {
                Pcm::Fixed(p) => p.iter().flatten().flat_map(|s| s.to_le_bytes()).collect(),
                Pcm::Float(p) => p.iter().flatten().flat_map(|s| s.to_le_bytes()).collect(),
            };
            frames.push((bytes, f.damaged));
        }
    }
    frames
}

#[test]
fn flipped_bits_never_panic_and_are_concealed_or_decoded() {
    let original = fixture("ac3_noise_51_cpl.ac3");
    // flip every 23rd bit of the first frame, one at a time (past the header: bit 56 on)
    for precision in [Precision::Float, Precision::Fixed] {
        let mut damaged_seen = false;
        for bit in (56..4800).step_by(23) {
            let mut data = original.clone();
            data[bit / 8] ^= 0x80 >> (bit % 8);
            let frames = decode_stream(&data, options(precision));
            damaged_seen |= frames.iter().any(|f| f.1);
        }
        assert!(damaged_seen, "some flips must be detected as damage");
    }
}

#[test]
fn every_truncation_of_a_frame_is_handled() {
    let original = fixture("ac3_noise_51_cpl.ac3");
    for len in 0..1800 {
        for precision in [Precision::Float, Precision::Fixed] {
            let mut decoder = Ac3Decoder::new(options(precision)).unwrap();
            match decoder.decode(&original[..len]) {
                Ok(out) => {
                    if let Some(frame) = out.frame {
                        // an incomplete frame is concealed, never silently accepted as good
                        assert!(frame.damaged || len >= 1792, "len {len}");
                    }
                }
                Err(DecodeError::Header(_)) => {}
                Err(other) => panic!("len {len}: {other}"),
            }
        }
    }
}

#[test]
fn byte_swapped_stream_decodes_like_the_original() {
    let original = fixture("ac3_noise_st_cpl.ac3");
    let swapped: Vec<u8> = original
        .chunks(2)
        .flat_map(|p| p.iter().rev().copied().collect::<Vec<_>>())
        .collect();
    for precision in [Precision::Float, Precision::Fixed] {
        assert_eq!(
            decode_stream(&swapped, options(precision)),
            decode_stream(&original, options(precision))
        );
    }
}

#[test]
fn leading_junk_up_to_ten_bytes_is_skipped_and_counted() {
    let original = fixture("ac3_noise_mono.ac3");
    let mut data = vec![0x12, 0x34, 0x56];
    data.extend_from_slice(&original);
    let mut decoder = Ac3Decoder::new(options(Precision::Fixed)).unwrap();
    let out = decoder.decode(&data).unwrap();
    assert!(out.frame.is_some());
    assert_eq!(out.consumed, 3 + 256, "junk plus the 256-byte frame");
    // junk further than 10 bytes: nothing decoded, the offset is reported
    let mut far = vec![0x00; 12];
    far.extend_from_slice(&original);
    let out = Ac3Decoder::new(options(Precision::Fixed))
        .unwrap()
        .decode(&far)
        .unwrap();
    assert!(out.frame.is_none());
    assert!(out.consumed > 10 && out.consumed <= 13);
}

#[test]
fn e_ac3_is_decoded_by_the_float_decoder_only() {
    // AC3-03: FFmpeg registers E-AC-3 only as a float decoder (`tests/eac3_decode.rs` compares it with the reference)
    let data = fixture("eac3_st_192k.eac3");
    let frame = Ac3Decoder::new(options(Precision::Float))
        .unwrap()
        .decode(&data)
        .unwrap()
        .frame
        .unwrap();
    assert!(!frame.damaged);
    let err = Ac3Decoder::new(options(Precision::Fixed))
        .unwrap()
        .decode(&data)
        .unwrap_err();
    assert!(matches!(err, DecodeError::Unsupported(_)), "{err}");
}

#[test]
fn flush_returns_to_the_state_of_a_new_decoder() {
    let data = fixture("ac3_noise_st_cpl.ac3");
    let fresh = decode_stream(&data, options(Precision::Float));
    let mut decoder = Ac3Decoder::new(options(Precision::Float)).unwrap();
    decoder.decode(&data).unwrap();
    decoder.flush().unwrap();
    let first = decoder.decode(&data).unwrap().frame.unwrap();
    let Pcm::Float(planes) = first.pcm else { panic!() };
    let bytes: Vec<u8> = planes.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(bytes, fresh[0].0);
}

#[test]
fn options_out_of_range_are_refused() {
    let bad = |o: DecoderOptions| Ac3Decoder::new(o).err();
    assert!(matches!(
        bad(DecoderOptions {
            drc_scale: 6.5,
            ..options(Precision::Float)
        }),
        Some(DecodeError::Option(_))
    ));
    assert!(matches!(
        bad(DecoderOptions {
            drc_scale: -0.1,
            ..options(Precision::Float)
        }),
        Some(DecodeError::Option(_))
    ));
    assert!(matches!(
        bad(DecoderOptions {
            target_level: -32,
            ..options(Precision::Float)
        }),
        Some(DecodeError::Option(_))
    ));
    assert!(matches!(
        bad(DecoderOptions {
            target_level: -20,
            ..options(Precision::Fixed)
        }),
        Some(DecodeError::Option(_))
    ));
    assert!(
        bad(DecoderOptions {
            drc_scale: 6.0,
            target_level: -31,
            ..options(Precision::Float)
        })
        .is_none()
    );
}

#[test]
fn downmix_changes_the_channel_count_only_when_there_is_something_to_mix() {
    let five = fixture("ac3_noise_51_lowbr.ac3");
    let stereo = fixture("ac3_noise_st_cpl.ac3");
    let count = |data: &[u8], d: Option<Downmix>| {
        let o = DecoderOptions {
            downmix: d,
            ..options(Precision::Fixed)
        };
        let f = Ac3Decoder::new(o).unwrap().decode(data).unwrap().frame.unwrap();
        let Pcm::Fixed(p) = f.pcm else { panic!() };
        p.len()
    };
    assert_eq!(count(&five, None), 6);
    assert_eq!(count(&five, Some(Downmix::Stereo)), 2);
    assert_eq!(count(&five, Some(Downmix::Mono)), 1);
    assert_eq!(count(&stereo, Some(Downmix::Stereo)), 2, "stereo stays stereo");
    assert_eq!(count(&stereo, Some(Downmix::Mono)), 1);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    #[test]
    fn random_bytes_after_a_valid_header_never_panic(tail in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
        // a 5.1 AC-3 header at 48 kHz, 448 kb/s, then noise: the block parser sees hostile data
        let mut data = vec![0x0b, 0x77, 0x00, 0x00, 0x1e, 0x40, 0xe1, 0xf0];
        data.extend_from_slice(&tail);
        for precision in [Precision::Float, Precision::Fixed] {
            let mut d = Ac3Decoder::new(options(precision)).unwrap();
            let _ = d.decode(&data);
            let _ = d.decode(&data);
        }
    }

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
        for precision in [Precision::Float, Precision::Fixed] {
            let _ = Ac3Decoder::new(options(precision)).unwrap().decode(&data);
        }
    }

    #[test]
    fn a_flipped_byte_in_any_fixture_never_panics(
        index in 0usize..7000,
        value in proptest::num::u8::ANY,
        which in 0usize..4,
    ) {
        let names = ["ac3_noise_51_cpl.ac3", "ac3_noise_st_cpl.ac3", "ac3_noise_quad.ac3", "ac3_51.ac3"];
        let mut data = fixture(names[which]);
        let at = index % data.len();
        data[at] = value;
        for precision in [Precision::Float, Precision::Fixed] {
            let _ = decode_stream(&data, DecoderOptions { downmix: Some(Downmix::Stereo), ..options(precision) });
        }
    }
}
