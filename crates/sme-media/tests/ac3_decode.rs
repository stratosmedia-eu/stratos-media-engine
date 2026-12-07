// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-02: the AC-3 decoder against the reference FFmpeg (jellyfin-ffmpeg 8.1.3) on every fixture in
//! `tests/fixtures/ac3/`: `framemd5` of the 16-bit PCM from `-c:a ac3_fixed` (must match exactly) and from `-c:a ac3`
//! (float: matches up to the last bits of the reference's x86 SIMD transforms, see [`SAMPLE_TOLERANCE`]), with the
//! decoder options `downmix`, `target_level` and `cons_noisegen`. Commands: `tests/fixtures/ac3/README.md`.
use sme_media::ac3::decoder::{Ac3Decoder, DecodedFrame, DecoderOptions, Downmix, Pcm, Precision};
use sme_media::md5;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ac3");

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

/// How close, in units of one 16-bit step, a float sample may lie to a rounding boundary for the reference to have
/// rounded it the other way, and the tolerance of the sample-by-sample comparison. The float decoders differ by up to
/// 1.5 ulp of the frame's loudest sample (measured at most 2.9e-3 steps on the fixtures with `-f f32le`; the reference's
/// transforms are x86 SIMD, ours are plain loops), so 6e-3 steps is a bound that still flags real errors.
const SAMPLE_TOLERANCE: f32 = 6e-3;
/// Fixtures without committed PCM (7-frame sines): up to this many samples per frame may be rounded the other way.
const MAX_FLIPS: usize = 4;

/// 16-bit planes as ffmpeg's resampler makes them: the fixed decoder's samples as they are, the float decoder's through
/// `av_clip_int16(lrintf(x * 32768))`; for float also the (interleaved position, other rounding) of every sample whose
/// float value is within 2e-3 steps of a rounding boundary.
fn to_s16(pcm: &Pcm) -> (Vec<Vec<i16>>, Vec<(usize, i16)>) {
    match pcm {
        Pcm::Fixed(p) => (p.clone(), Vec::new()),
        Pcm::Float(p) => {
            let mut near = Vec::new();
            let channels = p.len();
            let planes = p
                .iter()
                .enumerate()
                .map(|(c, plane)| {
                    plane
                        .iter()
                        .enumerate()
                        .map(|(i, &x)| {
                            let f = x * 32768.0;
                            let r = f.round_ties_even().clamp(-32768.0, 32767.0);
                            let other = if f > r { r + 1.0 } else { r - 1.0 };
                            if (f - (r + other) / 2.0).abs() < 2e-3 && (-32768.0..=32767.0).contains(&other) {
                                near.push((i * channels + c, other as i16));
                            }
                            r as i16
                        })
                        .collect()
                })
                .collect();
            (planes, near)
        }
    }
}

fn interleave(planes: &[Vec<i16>]) -> Vec<u8> {
    let samples = planes.first().map_or(0, Vec::len);
    let mut out = Vec::new();
    for i in 0..samples {
        for plane in planes {
            out.extend_from_slice(&plane[i].to_le_bytes());
        }
    }
    out
}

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

/// Every sample of `pcm` must lie within [`SAMPLE_TOLERANCE`] of the rounding that gave the reference's sample:
/// `|x * 32768 - reference| <= 0.5 + SAMPLE_TOLERANCE`. Returns how many samples were rounded differently.
fn tolerance_compare(stream: &str, frame: usize, pcm: &Pcm, reference: &[u8]) -> usize {
    let Pcm::Float(planes) = pcm else {
        panic!("float samples expected")
    };
    let channels = planes.len();
    let mut rounded_differently = 0;
    for (i, chunk) in reference.chunks_exact(2).enumerate() {
        let want = f32::from(i16::from_le_bytes([chunk[0], chunk[1]]));
        let have = (planes[i % channels][i / channels] * 32768.0).clamp(-32768.0, 32767.0);
        assert!(
            (have - want).abs() <= 0.5 + SAMPLE_TOLERANCE,
            "{stream} frame {frame} sample {i}: {have} against the reference's {want}"
        );
        if have.round_ties_even() != want {
            rounded_differently += 1;
        }
    }
    assert!(
        rounded_differently * 200 < reference.len() / 2,
        "{stream} frame {frame}: {rounded_differently} samples rounded differently"
    );
    rounded_differently
}

/// True if `bytes` hashes to `hash` after flipping the fewest (1 to [`MAX_FLIPS`]) of the near-boundary samples to
/// their other rounding. Returns the number of flips.
fn matches_up_to_rounding(bytes: &[u8], near: &[(usize, i16)], hash: &str) -> Option<usize> {
    /// Tries every choice of exactly `left` more flips from `near[from..]`.
    fn search(bytes: &mut [u8], near: &[(usize, i16)], from: usize, left: usize, hash: &str) -> bool {
        if left == 0 {
            return md5::hex(bytes) == hash;
        }
        for (k, &(pos, other)) in near.iter().enumerate().skip(from) {
            let saved = [bytes[2 * pos], bytes[2 * pos + 1]];
            bytes[2 * pos..2 * pos + 2].copy_from_slice(&other.to_le_bytes());
            if search(bytes, near, k + 1, left - 1, hash) {
                return true;
            }
            bytes[2 * pos..2 * pos + 2].copy_from_slice(&saved);
        }
        false
    }
    assert!(
        near.len() <= 400,
        "{} near-boundary samples: far more than float noise explains",
        near.len()
    );
    (1..=MAX_FLIPS).find(|&flips| search(&mut bytes.to_vec(), near, 0, flips, hash))
}

/// Checks every frame of `stream` against the golden. The fixed decoder must match exactly. The float decoder matches
/// exactly, or up to [`SAMPLE_TOLERANCE`] against the reference's PCM (`<golden>.s16`, committed for the new
/// fixtures), or up to the rounding of a few boundary samples (the older, longer fixtures). Returns the number of
/// frames that were not exact.
fn check(stream: &str, golden_file: &str, opts: DecoderOptions) -> usize {
    let want = golden(golden_file);
    let got = decode_all(&fixture(stream), opts);
    assert_eq!(got.len(), want.len(), "{stream}: number of frames");
    let reference_pcm = golden_file
        .strip_suffix(".framemd5")
        .filter(|_| opts.precision == Precision::Float)
        .and_then(|stem| std::fs::read(format!("{DIR}/{stem}.s16")).ok());
    let mut inexact = 0;
    let mut offset = 0;
    for (n, (frame, (size, hash))) in got.iter().zip(&want).enumerate() {
        let (planes, near) = to_s16(&frame.pcm);
        let bytes = interleave(&planes);
        assert_eq!(bytes.len(), *size, "{stream} frame {n}: size");
        let start = offset;
        offset += bytes.len();
        if &md5::hex(&bytes) == hash {
            continue;
        }
        assert_eq!(
            opts.precision,
            Precision::Float,
            "{stream} frame {n}: the fixed decoder must be bit exact"
        );
        inexact += 1;
        if let Some(reference) = &reference_pcm {
            let part = &reference[start..offset];
            assert_eq!(&md5::hex(part), hash, "{stream}: the .s16 file is not the golden's PCM");
            tolerance_compare(stream, n, &frame.pcm, part);
        } else {
            let flips = matches_up_to_rounding(&bytes, &near, hash).unwrap_or_else(|| {
                panic!(
                    "{stream} frame {n}: md5 differs beyond rounding of {} boundary samples",
                    near.len()
                )
            });
            assert!((1..=MAX_FLIPS).contains(&flips));
        }
    }
    inexact
}

/// Every AC-3 fixture that has a golden with the given suffix (for example `fixed` for `x.ac3.fixed.framemd5`).
fn streams_with(suffix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(DIR)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter_map(|n| n.strip_suffix(&format!(".{suffix}.framemd5")).map(str::to_string))
        .filter(|n| n.ends_with(".ac3"))
        .collect();
    names.sort();
    names
}

fn run(suffix: &str, opts: DecoderOptions, min_streams: usize) -> usize {
    let streams = streams_with(suffix);
    assert!(
        streams.len() >= min_streams,
        "{suffix}: only {} goldens found",
        streams.len()
    );
    streams
        .iter()
        .map(|name| check(name, &format!("{name}.{suffix}.framemd5"), opts))
        .sum()
}

const FIXED: DecoderOptions = DecoderOptions {
    precision: Precision::Fixed,
    drc_scale: 1.0,
    heavy_compr: false,
    target_level: 0,
    cons_noisegen: false,
    downmix: None,
};
const FLOAT: DecoderOptions = DecoderOptions {
    precision: Precision::Float,
    ..FIXED
};

#[test]
fn fixed_decoder_is_bit_exact_with_ac3_fixed() {
    assert_eq!(run("fixed", FIXED, 17), 0);
}

#[test]
fn float_decoder_matches_ac3_within_the_stated_tolerance() {
    let inexact = run("float", FLOAT, 17);
    eprintln!("float: {inexact} frames were not bit exact but within tolerance");
}

#[test]
fn downmix_to_stereo_and_mono_matches_the_reference() {
    for (layout, mode) in [("stereo", Downmix::Stereo), ("mono", Downmix::Mono)] {
        run(
            &format!("fixed.dmx-{layout}"),
            DecoderOptions {
                downmix: Some(mode),
                ..FIXED
            },
            9,
        );
        run(
            &format!("float.dmx-{layout}"),
            DecoderOptions {
                downmix: Some(mode),
                ..FLOAT
            },
            9,
        );
    }
}

#[test]
fn target_level_scales_by_the_dialogue_normalisation() {
    run(
        "float.target-20",
        DecoderOptions {
            target_level: -20,
            ..FLOAT
        },
        1,
    );
}

#[test]
fn consistent_noise_generation_seeds_from_the_frame() {
    run(
        "fixed.noisegen",
        DecoderOptions {
            cons_noisegen: true,
            ..FIXED
        },
        1,
    );
    run(
        "float.noisegen",
        DecoderOptions {
            cons_noisegen: true,
            ..FLOAT
        },
        1,
    );
}
