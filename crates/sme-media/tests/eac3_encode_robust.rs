// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-05: unusual input to the E-AC-3 encoder: extreme and non-finite samples, every layout, rate and bit rate (one to six
//! blocks per frame), options the E-AC-3 encoder refuses or ignores, and its own output through our decoder. Nothing may
//! panic; a frame that cannot be fitted is an error, never a wrong stream.
use sme_media::ac3::decoder::{Ac3Decoder, DecoderOptions, Pcm, Precision as DecPrecision};
use sme_media::ac3::encoder::{Ac3Encoder, Codec, EncodeError, EncoderOptions, Precision, Samples};

const LAYOUTS: [u64; 12] = [0x4, 0x3, 0x7, 0x103, 0x107, 0x33, 0x603, 0x37, 0x607, 0xB, 0x60F, 0x3F];
const RATES: [u32; 3] = [48000, 44100, 32000];
const BIT_RATES: [u32; 9] = [
    0, 8_000, 32_000, 96_000, 448_000, 640_000, 1_500_000, 3_000_000, 6_000_000,
];

fn eac3(rate: u32, layout: u64) -> EncoderOptions {
    let mut o = EncoderOptions::new(Precision::Float, rate, layout);
    o.codec = Codec::Eac3;
    o
}

fn noise(channels: usize, samples: usize, seed: u32, scale: f32) -> Vec<Vec<f32>> {
    let mut s = seed.wrapping_mul(2_654_435_761) | 1;
    (0..channels)
        .map(|_| {
            (0..samples)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    (s as f32 / u32::MAX as f32 * 2.0 - 1.0) * scale
                })
                .collect()
        })
        .collect()
}

/// Encodes `frames` frames; `Err` from the encoder is returned.
fn encode(options: EncoderOptions, planes: &[Vec<f32>], frames: usize) -> Result<Vec<Vec<u8>>, EncodeError> {
    let mut enc = Ac3Encoder::new(options)?;
    let step = enc.frame_samples();
    let mut out = Vec::new();
    for n in 0..frames {
        let refs: Vec<&[f32]> = planes
            .iter()
            .map(|p| p.get(n * step..(n + 1) * step).unwrap_or(&[]))
            .collect();
        out.push(enc.encode_frame(Samples::Float(&refs))?);
    }
    Ok(out)
}

#[test]
fn every_layout_rate_and_bit_rate_encodes_or_is_refused() {
    for &layout in &LAYOUTS {
        for &rate in &RATES {
            for &bit_rate in &BIT_RATES {
                let mut o = eac3(rate, layout);
                o.bit_rate = bit_rate;
                // a long plane: the frame length depends on the bit rate (256 to 1536 samples)
                let planes = noise(layout.count_ones() as usize, 6 * 1536, 9, 0.5);
                match encode(o, &planes, 3) {
                    Ok(frames) => {
                        for f in frames {
                            assert_eq!(&f[..2], &[0x0b, 0x77]);
                        }
                    }
                    Err(EncodeError::Option(_) | EncodeError::BitAllocation) => {}
                    Err(other) => panic!("layout {layout:#x} rate {rate} bit rate {bit_rate}: {other}"),
                }
            }
        }
    }
}

#[test]
fn extreme_samples_never_panic() {
    let extremes = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e30,
        -1e30,
        1.0,
        -1.0,
        0.0,
        3.0,
    ];
    for &layout in &[0x4_u64, 0x3, 0x60F] {
        for &v in &extremes {
            let channels = layout.count_ones() as usize;
            let planes = vec![vec![v; 3 * 1536]; channels];
            let mut o = eac3(48000, layout);
            o.bit_rate = 448_000;
            let _ = encode(o, &planes, 3);
        }
    }
}

#[test]
fn the_e_ac3_encoder_is_float_only_and_refuses_what_ffmpeg_refuses() {
    let mut o = eac3(48000, 0x3);
    o.precision = Precision::Fixed;
    assert!(matches!(Ac3Encoder::new(o), Err(EncodeError::Option(_))));
    // ad_conv_type and room_type need a mixing level
    let mut o = eac3(48000, 0x3);
    o.metadata.ad_converter_type = 1;
    assert!(matches!(Ac3Encoder::new(o), Err(EncodeError::Option(_))));
    // a bit rate that no frame size covers
    let mut o = eac3(48000, 0x3);
    o.bit_rate = 100_000_000;
    assert!(matches!(Ac3Encoder::new(o), Err(EncodeError::Option(_))));
    // the AC-3 mix levels are not E-AC-3 options: ignored, not an error
    let mut o = eac3(48000, 0x60F);
    o.metadata.center_mix_level = 0.707;
    assert!(Ac3Encoder::new(o).is_ok());
}

#[test]
fn the_frame_length_follows_the_bit_rate() {
    let samples = |bit_rate: u32| {
        let mut o = eac3(48000, 0x3);
        o.bit_rate = bit_rate;
        Ac3Encoder::new(o).unwrap().frame_samples()
    };
    assert_eq!(samples(192_000), 1536);
    assert_eq!(samples(1_000_000), 1536);
    assert_eq!(samples(1_500_000), 768);
    assert_eq!(samples(2_500_000), 512);
    assert_eq!(samples(5_000_000), 256);
}

#[test]
fn the_stream_decodes_to_the_input() {
    // a tone per channel over a little noise: the encoder can reproduce it well at this bit rate
    let floor = noise(6, 4 * 1536, 3, 0.01);
    let input: Vec<Vec<f32>> = floor
        .iter()
        .enumerate()
        .map(|(c, n)| {
            n.iter()
                .enumerate()
                .map(|(i, &v)| {
                    0.3 * (2.0 * std::f32::consts::PI * 440.0 * (c + 1) as f32 * i as f32 / 48000.0).sin() + v
                })
                .collect()
        })
        .collect();
    let mut o = eac3(48000, 0x60F);
    o.bit_rate = 640_000;
    let stream: Vec<u8> = encode(o, &input, 4).unwrap().concat();
    let mut decoder = Ac3Decoder::new(DecoderOptions {
        precision: DecPrecision::Float,
        ..DecoderOptions::default()
    })
    .unwrap();
    let (mut at, mut decoded) = (0, Vec::<Vec<f32>>::new());
    while at < stream.len() {
        let out = decoder.decode(&stream[at..]).unwrap();
        at += out.consumed;
        let frame = out.frame.unwrap();
        assert!(!frame.damaged);
        let Pcm::Float(planes) = frame.pcm else { panic!() };
        if decoded.is_empty() {
            decoded = vec![Vec::new(); planes.len()];
        }
        for (d, p) in decoded.iter_mut().zip(planes) {
            d.extend(p);
        }
    }
    assert_eq!(decoded.len(), 6);
    // the decoded audio carries the input's energy (the exact comparison with the reference is `eac3_encode.rs`)
    let energy = |planes: &[Vec<f32>]| {
        planes
            .iter()
            .flatten()
            .skip(1536)
            .map(|&v| f64::from(v).powi(2))
            .sum::<f64>()
    };
    let ratio = energy(&decoded) / energy(&input);
    assert!((0.5..2.0).contains(&ratio), "energy ratio {ratio}");
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    #[test]
    fn random_samples_and_options_never_panic(
        seed in 0u32..1000,
        scale in 0.0f32..20.0,
        layout in 0usize..12,
        rate in 0usize..3,
        bit_rate in 0usize..9,
        coupling in -1i32..2,
        cpl_start in -1i32..16,
        cutoff in 0u32..30_000,
        remat in proptest::bool::ANY,
    ) {
        let mut o = eac3(RATES[rate], LAYOUTS[layout]);
        o.bit_rate = BIT_RATES[bit_rate];
        o.channel_coupling = coupling;
        o.cpl_start = cpl_start;
        o.cutoff = cutoff;
        o.stereo_rematrixing = remat;
        let planes = noise(LAYOUTS[layout].count_ones() as usize, 3 * 1536, seed, scale);
        let _ = encode(o, &planes, 3);
    }
}
