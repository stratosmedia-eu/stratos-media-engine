// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-04: unusual input to the AC-3 encoders: extreme and non-finite samples, short and long planes, every layout and
//! bit rate, options out of range and in invalid combinations, and per-frame metadata. Nothing may panic; a frame that
//! cannot be fitted is an error, never a wrong stream.
use sme_media::ac3::encoder::{
    Ac3Encoder, EncodeError, EncoderOptions, Metadata, OPT_NONE, Precision, Samples, ServiceType,
};

const LAYOUTS: [u64; 12] = [0x4, 0x3, 0x7, 0x103, 0x107, 0x33, 0x603, 0x37, 0x607, 0xB, 0x60F, 0x3F];
const RATES: [u32; 3] = [48000, 44100, 32000];
const BIT_RATES: [u32; 6] = [0, 32_000, 96_000, 192_000, 448_000, 640_000];

fn encode(options: EncoderOptions, planes: &[Vec<f32>], frames: usize) -> Result<Vec<Vec<u8>>, EncodeError> {
    let mut enc = Ac3Encoder::new(options)?;
    let mut out = Vec::new();
    for n in 0..frames {
        let refs: Vec<&[f32]> = planes.iter().map(|p| &p[n * 1536..(n + 1) * 1536]).collect();
        let fixed: Vec<Vec<i32>> = planes
            .iter()
            .map(|p| {
                p[n * 1536..(n + 1) * 1536]
                    .iter()
                    .map(|&v| (v * 2_147_483_648.0) as i32)
                    .collect()
            })
            .collect();
        let fixed_refs: Vec<&[i32]> = fixed.iter().map(Vec::as_slice).collect();
        let samples = match options.precision {
            Precision::Float => Samples::Float(&refs),
            Precision::Fixed => Samples::Fixed(&fixed_refs),
        };
        out.push(enc.encode_frame(samples)?);
    }
    Ok(out)
}

fn noise(channels: usize, frames: usize, seed: u32, scale: f32) -> Vec<Vec<f32>> {
    let mut s = seed.wrapping_mul(2_654_435_761) | 1;
    (0..channels)
        .map(|_| {
            (0..frames * 1536)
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

#[test]
fn every_layout_rate_and_bit_rate_encodes_or_reports_a_bit_allocation_failure() {
    for &layout in &LAYOUTS {
        for &rate in &RATES {
            for &bit_rate in &BIT_RATES {
                for precision in [Precision::Fixed, Precision::Float] {
                    let mut o = EncoderOptions::new(precision, rate, layout);
                    o.bit_rate = bit_rate;
                    let planes = noise(layout.count_ones() as usize, 2, 7, 0.5);
                    match encode(o, &planes, 2) {
                        Ok(frames) => {
                            for f in frames {
                                assert_eq!(&f[..2], &[0x0b, 0x77]);
                            }
                        }
                        Err(EncodeError::BitAllocation) => {}
                        Err(other) => panic!("layout {layout:#x} rate {rate} bit rate {bit_rate}: {other}"),
                    }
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
        f32::MIN_POSITIVE,
        3.0,
    ];
    for &layout in &[0x4_u64, 0x3, 0x60F] {
        for precision in [Precision::Fixed, Precision::Float] {
            for &v in &extremes {
                let channels = layout.count_ones() as usize;
                let planes = vec![vec![v; 3 * 1536]; channels];
                let mut o = EncoderOptions::new(precision, 48000, layout);
                o.bit_rate = 448_000;
                let _ = encode(o, &planes, 3);
            }
            // alternating full-scale values
            let planes: Vec<Vec<f32>> = (0..layout.count_ones())
                .map(|_| (0..3 * 1536).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect())
                .collect();
            let mut o = EncoderOptions::new(precision, 48000, layout);
            o.bit_rate = 448_000;
            let _ = encode(o, &planes, 3);
        }
    }
    // the most negative fixed-point sample everywhere
    let mut enc = Ac3Encoder::new(EncoderOptions::new(Precision::Fixed, 48000, 0x3)).unwrap();
    let plane = vec![i32::MIN; 1536];
    for _ in 0..3 {
        let _ = enc.encode_frame(Samples::Fixed(&[&plane, &plane]));
    }
}

#[test]
fn a_frame_that_cannot_be_fitted_is_an_error() {
    // 5.1 noise at 32 kb/s has no room for even the side information and exponents
    let mut o = EncoderOptions::new(Precision::Fixed, 48000, 0x60F);
    o.bit_rate = 32_000;
    let planes = noise(6, 1, 3, 0.9);
    assert_eq!(encode(o, &planes, 1).unwrap_err(), EncodeError::BitAllocation);
}

#[test]
fn input_of_the_wrong_shape_is_refused() {
    let mut enc = Ac3Encoder::new(EncoderOptions::new(Precision::Float, 48000, 0x3)).unwrap();
    let plane = vec![0.0_f32; 1536];
    let long = vec![0.0_f32; 1537];
    assert!(matches!(
        enc.encode_frame(Samples::Float(&[&plane])),
        Err(EncodeError::Input(_))
    ));
    assert!(matches!(
        enc.encode_frame(Samples::Float(&[&plane, &long])),
        Err(EncodeError::Input(_))
    ));
    assert!(matches!(
        enc.encode_frame(Samples::Fixed(&[&[0; 1536], &[0; 1536]])),
        Err(EncodeError::Input(_))
    ));
    // a shorter last frame is padded with silence
    let short = vec![0.1_f32; 100];
    assert!(enc.encode_frame(Samples::Float(&[&short, &short])).is_ok());
}

#[test]
fn options_out_of_range_or_invalid_are_refused() {
    let base = EncoderOptions::new(Precision::Fixed, 48000, 0x3);
    let with = |f: &dyn Fn(&mut EncoderOptions)| {
        let mut o = base;
        f(&mut o);
        Ac3Encoder::new(o).err()
    };
    assert!(with(&|_| {}).is_none());
    assert!(matches!(with(&|o| o.sample_rate = 22050), Some(EncodeError::Option(_))));
    assert!(matches!(
        with(&|o| o.channel_layout = 0x1),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(
        with(&|o| o.channel_layout = 0x63F),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(
        with(&|o| o.metadata.dialogue_level = 0),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(
        with(&|o| o.metadata.mixing_level = 112),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(
        with(&|o| o.channel_coupling = 2),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(with(&|o| o.cpl_start = 16), Some(EncodeError::Option(_))));
    // room type without mixing level, mixing level below 80
    assert!(matches!(
        with(&|o| o.metadata.room_type = 1),
        Some(EncodeError::Option(_))
    ));
    assert!(matches!(
        with(&|o| {
            o.metadata.mixing_level = 79;
            o.metadata.room_type = 1;
        }),
        Some(EncodeError::Option(_))
    ));
    // service types that do not fit the channel count
    assert!(matches!(
        with(&|o| o.service_type = ServiceType::Commentary),
        Some(EncodeError::Option(_))
    ));
    let mono = EncoderOptions {
        service_type: ServiceType::Karaoke,
        ..EncoderOptions::new(Precision::Fixed, 48000, 0x4)
    };
    assert!(matches!(Ac3Encoder::new(mono), Err(EncodeError::Option(_))));
}

#[test]
fn bit_rates_are_rounded_to_the_nearest_ac3_rate_and_defaults_follow_the_channels() {
    let rate = |layout: u64, bit_rate: u32| {
        let mut o = EncoderOptions::new(Precision::Fixed, 48000, layout);
        o.bit_rate = bit_rate;
        Ac3Encoder::new(o).unwrap().bit_rate()
    };
    assert_eq!(rate(0x3, 190_000), 192_000);
    assert_eq!(rate(0x3, 1), 32_000);
    assert_eq!(rate(0x3, 10_000_000), 640_000);
    assert_eq!(rate(0x4, 0), 96_000);
    assert_eq!(rate(0x3, 0), 192_000);
    assert_eq!(rate(0x7, 0), 320_000);
    assert_eq!(rate(0x33, 0), 384_000);
    assert_eq!(rate(0x60F, 0), 448_000);
}

#[test]
fn per_frame_metadata_changes_the_next_frames() {
    let mut o = EncoderOptions::new(Precision::Fixed, 48000, 0x3);
    o.allow_per_frame_metadata = true;
    let mut enc = Ac3Encoder::new(o).unwrap();
    let plane = noise(2, 1, 5, 0.3);
    let samples = [
        plane[0].iter().map(|&v| (v * 2e9) as i32).collect::<Vec<_>>(),
        plane[1].iter().map(|&v| (v * 2e9) as i32).collect(),
    ];
    let refs: Vec<&[i32]> = samples.iter().map(Vec::as_slice).collect();
    let first = enc.encode_frame(Samples::Fixed(&refs)).unwrap();
    enc.set_metadata(Metadata {
        dialogue_level: -20,
        ..Metadata::default()
    })
    .unwrap();
    let second = enc.encode_frame(Samples::Fixed(&refs)).unwrap();
    // dialnorm is the 5 bits at bit 54 of a stereo frame: after the sync word, crc1, 2 + 6 + 5 + 3 + 3 + 2 + 1 bits
    let dialnorm = |f: &[u8]| (u16::from_be_bytes([f[6], f[7]]) >> 5) & 0x1f;
    assert_eq!(dialnorm(&first), 31);
    assert_eq!(dialnorm(&second), 20);
    // a bad value is refused and leaves the encoder as it was
    assert!(
        enc.set_metadata(Metadata {
            mixing_level: 70,
            room_type: 1,
            ..Metadata::default()
        })
        .is_err()
    );
    // without the option, metadata cannot change
    let mut fixed = Ac3Encoder::new(EncoderOptions::new(Precision::Fixed, 48000, 0x3)).unwrap();
    assert!(fixed.set_metadata(Metadata::default()).is_err());
    let _ = OPT_NONE;
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    #[test]
    fn random_samples_and_options_never_panic(
        seed in 0u32..1000,
        scale in 0.0f32..20.0,
        layout in 0usize..12,
        rate in 0usize..3,
        bit_rate in 0usize..6,
        coupling in -1i32..2,
        cpl_start in -1i32..16,
        cutoff in 0u32..30_000,
        remat in proptest::bool::ANY,
        float in proptest::bool::ANY,
    ) {
        let precision = if float { Precision::Float } else { Precision::Fixed };
        let mut o = EncoderOptions::new(precision, RATES[rate], LAYOUTS[layout]);
        o.bit_rate = BIT_RATES[bit_rate];
        o.channel_coupling = coupling;
        o.cpl_start = cpl_start;
        o.cutoff = cutoff;
        o.stereo_rematrixing = remat;
        let planes = noise(LAYOUTS[layout].count_ones() as usize, 3, seed, scale);
        let _ = encode(o, &planes, 3);
    }
}
