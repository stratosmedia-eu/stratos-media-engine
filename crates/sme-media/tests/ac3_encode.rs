// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-04: the AC-3 encoders against the reference FFmpeg (jellyfin-ffmpeg 8.1.3) on the cases of
//! `tests/fixtures/ac3/enc_cases.tsv`: the fixed-point encoder must write the reference's `ac3_fixed` bytes exactly, the
//! float encoder is compared with the reference's `ac3` output (see [`float_encoder_matches_the_reference_within_the_stated_tolerance`]).
//! Commands: `tests/fixtures/ac3/README.md`.
use sme_media::ac3::encoder::{Ac3Encoder, EncoderOptions, Metadata, Precision, Samples, ServiceType};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

/// One line of `enc_cases.tsv`.
struct Case {
    name: String,
    layout: u64,
    channels: usize,
    rate: u32,
    bit_rate: u32,
    options: Vec<String>,
}

fn mask(layout: &str) -> u64 {
    const FL: u64 = 1;
    const FR: u64 = 2;
    const FC: u64 = 4;
    const LFE: u64 = 8;
    const BL: u64 = 0x10;
    const BR: u64 = 0x20;
    const BC: u64 = 0x100;
    const SL: u64 = 0x200;
    const SR: u64 = 0x400;
    match layout {
        "mono" => FC,
        "stereo" => FL | FR,
        "2.1" => FL | FR | LFE,
        "3.0" => FL | FR | FC,
        "3.0(back)" => FL | FR | BC,
        "4.0" => FL | FR | FC | BC,
        "quad" => FL | FR | BL | BR,
        "quad(side)" => FL | FR | SL | SR,
        "3.1" => FL | FR | FC | LFE,
        "5.0" => FL | FR | FC | BL | BR,
        "5.0(side)" => FL | FR | FC | SL | SR,
        "4.1" => FL | FR | FC | LFE | BC,
        "5.1" => FL | FR | FC | LFE | BL | BR,
        "5.1(side)" => FL | FR | FC | LFE | SL | SR,
        other => panic!("layout {other}"),
    }
}

fn cases() -> Vec<Case> {
    std::fs::read_to_string(format!("{DIR}/enc_cases.tsv"))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let layout = mask(f[1]);
            Case {
                name: f[0].to_string(),
                layout,
                channels: layout.count_ones() as usize,
                rate: f[2].parse().unwrap(),
                bit_rate: f[3].parse().unwrap(),
                options: f[6].split_whitespace().map(str::to_string).collect(),
            }
        })
        .collect()
}

fn mode(v: &str) -> i32 {
    match v {
        "on" => 2,
        "off" => 1,
        "notindicated" => 0,
        "dpliiz" => 3,
        "large" => 1,
        "small" => 2,
        "ltrt" => 1,
        "loro" => 2,
        "dplii" => 3,
        "hdcd" => 1,
        "standard" => 0,
        other => other.parse().unwrap(),
    }
}

/// The encoder options a case's reference options mean.
fn options(case: &Case, precision: Precision) -> EncoderOptions {
    let mut o = EncoderOptions::new(precision, case.rate, case.layout);
    o.bit_rate = case.bit_rate;
    let mut m = Metadata::default();
    let mut args = case.options.iter();
    while let Some(key) = args.next() {
        let value = args.next().unwrap();
        let f = || value.parse::<f32>().unwrap();
        let i = || mode(value);
        match key.as_str() {
            "-dialnorm" => m.dialogue_level = i(),
            "-dsur_mode" => m.dolby_surround_mode = i(),
            "-mixing_level" => m.mixing_level = i(),
            "-room_type" => m.room_type = i(),
            "-stereo_rematrixing" => o.stereo_rematrixing = i() != 0,
            "-channel_coupling" => o.channel_coupling = i(),
            "-cpl_start_band" => o.cpl_start = i(),
            "-cutoff" => o.cutoff = value.parse().unwrap(),
            "-copyright" => m.copyright = i(),
            "-original" => m.original = i(),
            "-dheadphone_mode" => m.dolby_headphone_mode = i(),
            "-ad_conv_type" => m.ad_converter_type = i(),
            "-dmix_mode" => m.preferred_stereo_downmix = i(),
            "-center_mixlev" => m.center_mix_level = f(),
            "-surround_mixlev" => m.surround_mix_level = f(),
            "-loro_cmixlev" => m.loro_center_mix_level = f(),
            "-loro_surmixlev" => m.loro_surround_mix_level = f(),
            "-ltrt_cmixlev" => m.ltrt_center_mix_level = f(),
            "-ltrt_surmixlev" => m.ltrt_surround_mix_level = f(),
            "-dsurex_mode" => m.dolby_surround_ex_mode = i(),
            "-audio_service_type" => {
                o.service_type = match i() {
                    1 => ServiceType::Effects,
                    2 => ServiceType::VisuallyImpaired,
                    5 => ServiceType::Commentary,
                    8 => ServiceType::Karaoke,
                    other => panic!("service type {other}"),
                }
            }
            other => panic!("option {other}"),
        }
    }
    o.metadata = m;
    o
}

fn pcm(case: &Case) -> Vec<Vec<i16>> {
    let bytes = std::fs::read(format!("{DIR}/enc_{}.s16", case.name)).unwrap();
    let samples: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let per_channel = samples.len() / case.channels;
    (0..case.channels)
        .map(|c| (0..per_channel).map(|i| samples[i * case.channels + c]).collect())
        .collect()
}

/// Encodes the case's input; returns the stream.
fn encode(case: &Case, precision: Precision) -> Vec<u8> {
    let planes = pcm(case);
    let mut encoder = Ac3Encoder::new(options(case, precision)).unwrap();
    let mut out = Vec::new();
    // like FFmpeg's encode loop, a partial last frame is passed short and the encoder pads it with silence
    let frames = planes[0].len().div_ceil(1536);
    for n in 0..frames {
        let range = n * 1536..((n + 1) * 1536).min(planes[0].len());
        let frame = match precision {
            Precision::Fixed => {
                let data: Vec<Vec<i32>> = planes
                    .iter()
                    .map(|p| p[range.clone()].iter().map(|&v| i32::from(v) << 16).collect())
                    .collect();
                let refs: Vec<&[i32]> = data.iter().map(Vec::as_slice).collect();
                encoder.encode_frame(Samples::Fixed(&refs)).unwrap()
            }
            Precision::Float => {
                let data: Vec<Vec<f32>> = planes
                    .iter()
                    .map(|p| p[range.clone()].iter().map(|&v| f32::from(v) / 32768.0).collect())
                    .collect();
                let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
                encoder.encode_frame(Samples::Float(&refs)).unwrap()
            }
        };
        out.extend_from_slice(&frame);
    }
    out
}

#[test]
fn fixed_encoder_is_byte_exact_with_ac3_fixed() {
    let mut failures = Vec::new();
    let all = cases();
    for case in &all {
        let want = std::fs::read(format!("{DIR}/enc_{}.fixed.ac3", case.name)).unwrap();
        let got = encode(case, Precision::Fixed);
        if got != want {
            let first = got.iter().zip(&want).position(|(a, b)| a != b);
            failures.push(format!(
                "{}: {} bytes against {}, first difference at {first:?}",
                case.name,
                got.len(),
                want.len()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
}

/// Decodes a stream with our float decoder to interleaved samples.
fn decode_float(stream: &[u8]) -> Vec<f32> {
    use sme_media::ac3::decoder::{Ac3Decoder, DecoderOptions, Pcm, Precision as DecPrecision};
    let mut d = Ac3Decoder::new(DecoderOptions {
        precision: DecPrecision::Float,
        ..DecoderOptions::default()
    })
    .unwrap();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < stream.len() {
        let r = d.decode(&stream[at..]).unwrap();
        at += r.consumed;
        let frame = r.frame.unwrap();
        assert!(!frame.damaged);
        let Pcm::Float(planes) = frame.pcm else { panic!() };
        for i in 0..frame.samples_per_channel {
            out.extend(planes.iter().map(|p| p[i]));
        }
    }
    out
}

/// The float encoder against the reference's `ac3`. FFmpeg's transform is SIMD and ours plain loops, so a mantissa can
/// round the other way. Streams that are byte-identical are asserted identical; for the others the decoded audio of both
/// streams must agree to [`MIN_SNR_DB`]. Measured: two cases differ, `rv_chirp_51_640` (7 bytes, 128.2 dB) and
/// `rv_st_norematrix` (near-identical channels, 16 of 1536 bytes, 130.3 dB); all others are identical.
#[test]
fn float_encoder_matches_the_reference_within_the_stated_tolerance() {
    const MIN_SNR_DB: f64 = 100.0;
    let mut differing = Vec::new();
    for case in cases() {
        let want = std::fs::read(format!("{DIR}/enc_{}.float.ac3", case.name)).unwrap();
        let got = encode(&case, Precision::Float);
        assert_eq!(got.len(), want.len(), "{}: length", case.name);
        if got == want {
            continue;
        }
        let diff = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        let (a, b) = (decode_float(&got), decode_float(&want));
        let signal: f64 = b.iter().map(|&x| f64::from(x).powi(2)).sum();
        let error: f64 = a
            .iter()
            .zip(&b)
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
            .sum();
        let snr = 10.0 * (signal / error.max(1e-30)).log10();
        eprintln!("{}: {diff} bytes differ, decoded SNR {snr:.1} dB", case.name);
        assert!(
            snr >= MIN_SNR_DB,
            "{}: {diff} bytes differ, decoded SNR {snr} dB",
            case.name
        );
        differing.push(case.name);
    }
    assert!(
        differing.len() <= 3,
        "the float encoder should be identical on nearly all cases: {differing:?}"
    );
}

#[test]
fn the_streams_decode_to_the_input_and_the_two_encoders_agree_on_the_audio() {
    use sme_media::ac3::decoder::{Ac3Decoder, DecoderOptions, Pcm, Precision as DecPrecision};
    for name in ["st_corr_192k", "c51_448k_corr", "mono_tones_96k"] {
        let case = cases().into_iter().find(|c| c.name == name).unwrap();
        let input = pcm(&case);
        let decode = |stream: &[u8]| -> Vec<Vec<i16>> {
            let mut d = Ac3Decoder::new(DecoderOptions {
                precision: DecPrecision::Fixed,
                ..DecoderOptions::default()
            })
            .unwrap();
            let mut planes: Vec<Vec<i16>> = Vec::new();
            let mut at = 0;
            while at < stream.len() {
                let out = d.decode(&stream[at..]).unwrap();
                at += out.consumed;
                let frame = out.frame.unwrap();
                assert!(!frame.damaged, "{name}");
                let Pcm::Fixed(p) = frame.pcm else { panic!() };
                if planes.is_empty() {
                    planes = vec![Vec::new(); p.len()];
                }
                for (dst, src) in planes.iter_mut().zip(p) {
                    dst.extend(src);
                }
            }
            planes
        };
        let fixed = decode(&encode(&case, Precision::Fixed));
        let float = decode(&encode(&case, Precision::Float));
        assert_eq!(fixed.len(), case.channels.max(1));
        // the encoder delays by 256 samples; compare the audio after the first frame's start-up against the input
        let (mut signal, mut error) = (0.0_f64, 0.0_f64);
        for (c, plane) in fixed.iter().enumerate() {
            for i in 1536..plane.len() {
                let reference = f64::from(input[c][i - 256]);
                signal += reference * reference;
                error += (f64::from(plane[i]) - reference).powi(2);
            }
        }
        assert!(
            signal / error.max(1.0) > 4.0,
            "{name}: signal to error {}",
            signal / error.max(1.0)
        );
        // the float and fixed-point encoders round differently, but their streams carry the same audio
        let (mut a, mut d) = (0.0_f64, 0.0_f64);
        for (x, y) in fixed.iter().flatten().zip(float.iter().flatten()) {
            a += f64::from(*x).powi(2);
            d += (f64::from(*x) - f64::from(*y)).powi(2);
        }
        assert!(
            a / d.max(1.0) > 100.0,
            "{name}: the float stream decodes to other audio ({})",
            a / d.max(1.0)
        );
    }
}
