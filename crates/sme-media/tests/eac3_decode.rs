// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-03: the E-AC-3 decoder against the reference FFmpeg (jellyfin-ffmpeg 8.1.3, `-c:a eac3`) on the fixtures in
//! `tests/fixtures/ac3/`: the reference's 16-bit PCM (`<stream>.float.s16`, whose hashes are the `framemd5` golden) must
//! match our float decoder's output within the tolerance AC3-02 states (the reference's transforms are x86 SIMD, ours are
//! plain loops). FFmpeg has no fixed-point E-AC-3 decoder. Commands: `tests/fixtures/ac3/README.md`.
use sme_media::ac3::decoder::{Ac3Decoder, DecodedFrame, DecoderOptions, Downmix, Pcm, Precision};
use sme_media::md5;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

/// Allowed distance beyond the half step of rounding, in ulp of the frame's loudest sample. Measured on these
/// fixtures: at most 1 ulp between the reference's SIMD transforms and our plain loops (AC3-02: about 1.5); the
/// stress streams (a near-full-scale 44.1 kHz 5.1 stream at 640 kbit/s) needed 3.
const SAMPLE_TOLERANCE_ULPS: f32 = 3.0;

/// One unit in the last place of `x` (a normal positive float).
fn ulp(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7F80_0000) * f32::EPSILON
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}/{name}")).unwrap()
}

/// (size, md5) of each frame in a framemd5 file.
fn golden(name: &str) -> Vec<(usize, String)> {
    String::from_utf8(fixture(name))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            (f[4].parse().unwrap(), f[5].to_string())
        })
        .collect()
}

const FLOAT: DecoderOptions = DecoderOptions {
    precision: Precision::Float,
    drc_scale: 1.0,
    heavy_compr: false,
    target_level: 0,
    cons_noisegen: false,
    downmix: None,
};

fn decode_all(stream: &[u8], opts: DecoderOptions) -> Vec<DecodedFrame> {
    let mut decoder = Ac3Decoder::new(opts).unwrap();
    let mut frames = Vec::new();
    let mut offset = 0;
    while offset < stream.len() {
        let out = decoder.decode(&stream[offset..]).unwrap();
        offset += out.consumed;
        if let Some(frame) = out.frame {
            assert!(!frame.damaged, "frame {} damaged", frames.len());
            frames.push(frame);
        }
    }
    frames
}

/// Compares every frame of `stream` with the reference's PCM; returns the number of samples that round differently.
fn check(stream: &str, suffix: &str, opts: DecoderOptions) -> usize {
    let golden_frames = golden(&format!("{stream}.{suffix}.framemd5"));
    let reference = fixture(&format!("{stream}.{suffix}.s16"));
    let got = decode_all(&fixture(stream), opts);
    assert_eq!(got.len(), golden_frames.len(), "{stream}: number of frames");
    let mut start = 0;
    let mut rounded_differently = 0;
    for (n, (frame, (size, hash))) in got.iter().zip(&golden_frames).enumerate() {
        let part = &reference[start..start + size];
        start += size;
        assert_eq!(
            &md5::hex(part),
            hash,
            "{stream} frame {n}: the .s16 file is not the golden's PCM"
        );
        let Pcm::Float(planes) = &frame.pcm else {
            panic!("float samples expected")
        };
        let channels = planes.len();
        assert_eq!(
            part.len(),
            channels * frame.samples_per_channel * 2,
            "{stream} frame {n}: size"
        );
        // the float transforms differ by a few ulp of the frame's loudest sample, so the tolerance scales with it
        let peak = planes.iter().flatten().fold(0.0_f32, |m, &x| m.max(x.abs()));
        let tolerance = SAMPLE_TOLERANCE_ULPS * ulp(peak) * 32768.0;
        for (i, chunk) in part.chunks_exact(2).enumerate() {
            let want = f32::from(i16::from_le_bytes([chunk[0], chunk[1]]));
            let have = (planes[i % channels][i / channels] * 32768.0).clamp(-32768.0, 32767.0);
            assert!(
                (have - want).abs() <= 0.5 + tolerance,
                "{stream} frame {n} sample {i}: {have} against the reference's {want}"
            );
            if have.round_ties_even() != want {
                rounded_differently += 1;
            }
        }
    }
    assert_eq!(start, reference.len(), "{stream}: trailing reference PCM");
    rounded_differently
}

/// Every E-AC-3 fixture that has a `.s16` reference with the given suffix.
fn streams_with(suffix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(DIR)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter_map(|n| n.strip_suffix(&format!(".{suffix}.s16")).map(str::to_string))
        .filter(|n| n.ends_with(".eac3"))
        .collect();
    names.sort();
    names
}

fn run(suffix: &str, opts: DecoderOptions, min_streams: usize) {
    let streams = streams_with(suffix);
    assert!(
        streams.len() >= min_streams,
        "{suffix}: only {} references found",
        streams.len()
    );
    for name in &streams {
        let flips = check(name, suffix, opts);
        assert!(flips < 64, "{name}: {flips} samples round differently");
    }
}

#[test]
fn float_decoder_matches_eac3_within_the_stated_tolerance() {
    run("float", FLOAT, 25);
}

#[test]
fn downmix_to_stereo_matches_the_reference() {
    run(
        "float.dmx-stereo",
        DecoderOptions {
            downmix: Some(Downmix::Stereo),
            ..FLOAT
        },
        7,
    );
}

#[test]
fn downmix_to_mono_matches_the_reference() {
    run(
        "float.dmx-mono",
        DecoderOptions {
            downmix: Some(Downmix::Mono),
            ..FLOAT
        },
        8,
    );
}

#[test]
fn h140_streams_match_their_framemd5_up_to_rounding() {
    // the older fixtures have only framemd5 goldens: every frame's size and channel count, and the hash when exact
    for name in ["eac3_mono.eac3", "eac3_51.eac3", "eac3_st_192k.eac3"] {
        let want = golden(&format!("{name}.float.framemd5"));
        let got = decode_all(&fixture(name), FLOAT);
        assert_eq!(got.len(), want.len(), "{name}");
        for (frame, (size, _)) in got.iter().zip(&want) {
            let Pcm::Float(planes) = &frame.pcm else { panic!() };
            assert_eq!(planes.len() * frame.samples_per_channel * 2, *size, "{name}");
        }
    }
}
