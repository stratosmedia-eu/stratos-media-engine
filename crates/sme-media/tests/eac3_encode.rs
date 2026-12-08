// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-05: the E-AC-3 encoder against the reference FFmpeg (jellyfin-ffmpeg 8.1.3, `-c:a eac3`) on the cases of
//! `tests/fixtures/ac3/eenc_cases.tsv`. FFmpeg's E-AC-3 encoder is float only, so the stream is compared byte for byte where it
//! is identical and otherwise by the decoded audio ([`MIN_SNR_DB`]). Commands: `tests/fixtures/ac3/README.md`.
use sme_media::ac3::encoder::{
    Ac3Encoder, Codec, EncodeError, EncoderOptions, Metadata, Precision, Samples, ServiceType,
};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

/// The audio of an encoded stream must agree with the reference's to this many dB (measured minimum in the test below).
const MIN_SNR_DB: f64 = 100.0;

struct Case {
    name: String,
    layout: u64,
    channels: usize,
    rate: u32,
    bit_rate: u32,
    input: String,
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
    std::fs::read_to_string(format!("{DIR}/eenc_cases.tsv"))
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
                input: f[4].to_string(),
                options: f.get(5).unwrap_or(&"").split_whitespace().map(str::to_string).collect(),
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
fn options(case: &Case) -> EncoderOptions {
    let mut o = EncoderOptions::new(Precision::Float, case.rate, case.layout);
    o.codec = Codec::Eac3;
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
    let bytes = std::fs::read(format!("{DIR}/enc_{}.s16", case.input)).unwrap();
    let samples: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let per_channel = samples.len() / case.channels;
    (0..case.channels)
        .map(|c| (0..per_channel).map(|i| samples[i * case.channels + c]).collect())
        .collect()
}

/// Encodes the case's input; the last frame is passed short like FFmpeg's encode loop does.
fn encode(case: &Case) -> Result<Vec<u8>, EncodeError> {
    let planes = pcm(case);
    let mut encoder = Ac3Encoder::new(options(case))?;
    let step = encoder.frame_samples();
    let mut out = Vec::new();
    for n in 0..planes[0].len().div_ceil(step) {
        let range = n * step..((n + 1) * step).min(planes[0].len());
        let data: Vec<Vec<f32>> = planes
            .iter()
            .map(|p| p[range.clone()].iter().map(|&v| f32::from(v) / 32768.0).collect())
            .collect();
        let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        out.extend_from_slice(&encoder.encode_frame(Samples::Float(&refs))?);
    }
    Ok(out)
}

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

/// The float E-AC-3 encoder against the reference's `eac3`. A stream that is not byte-identical (the reference's transform is
/// SIMD, ours plain loops) must decode to the same audio within [`MIN_SNR_DB`]. Measured: 91 cases, 86 byte-identical; the other 5 differ in a few
/// mantissas (3 to 99 bytes) and decode to the reference's audio at 111.3 dB (`e_c51_2500k_2blk`), 116.6, 120.2, 128.2 and
/// 139.3 dB.
#[test]
fn e_ac3_encoder_matches_the_reference_within_the_stated_tolerance() {
    let scalar = std::env::var_os("SME_EAC3_SCALAR_GOLDENS").map(std::path::PathBuf::from);
    let directory = scalar.as_deref().unwrap_or_else(|| std::path::Path::new(DIR));
    let mut differing = Vec::new();
    let mut compared = 0;
    for case in cases() {
        let path = directory.join(format!("eenc_{}.eac3", case.name));
        let Ok(want) = std::fs::read(&path) else {
            // the reference refused this case: so must we
            assert!(encode(&case).is_err(), "{}: the reference refuses it", case.name);
            continue;
        };
        compared += 1;
        let got = encode(&case).unwrap_or_else(|e| panic!("{}: {e}", case.name));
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
    eprintln!(
        "E-AC-3: {} byte-identical, {} different of {compared}",
        compared - differing.len(),
        differing.len()
    );
    assert!(compared >= 80, "only {compared} cases compared");
    if scalar.is_some() {
        assert!(
            differing.is_empty(),
            "the scalar reference must match exactly: {differing:?}"
        );
        return;
    }
    // measured: 8 of 101 cases differ (float rounding, every one at 111 dB or more); a share, so that new cases can be
    // added without moving the line
    assert!(
        differing.len() * 10 <= compared,
        "the encoder should be identical on at least 90 % of the cases: {differing:?}"
    );
}
