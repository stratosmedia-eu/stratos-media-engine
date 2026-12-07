// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! WAV files with PCM and RIFF INFO tags: every fixture with a golden is answered byte for byte as the reference
//! ffprobe prints it (which has no start time for WAV); compressed codecs, a `bext` chunk, a data chunk that runs past the end of the file
//! and an INFO list with an empty value go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/riff")
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("golden")
}

/// The goldens keep ffprobe's four-space indentation; both sides are compared in two-space form.
fn two_spaces(text: &str) -> String {
    let mut out = String::new();
    let unit = text
        .lines()
        .nth(1)
        .map_or(2, |l| l.len() - l.trim_start_matches(' ').len())
        .max(1);
    for line in text.lines() {
        let body = line.trim_start_matches(' ');
        out.push_str(&" ".repeat((line.len() - body.len()) / unit * 2));
        out.push_str(body);
        out.push('\n');
    }
    out.replace("[\n\n  ]", "[]")
}

#[test]
fn pcm_wav_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "wav_pcm_s16le.wav",
        "wav_pcm_f32le.wav",
        "wav_pcm_s24le.wav",
        "wav_51_extensible.wav",
        "wav_info_tags.wav",
        "wav_u8_mono_8k.wav",
        "wav_s32_mono_8k.wav",
        "wav_f64_mono_8k.wav",
        "wav_u8_odd_length.wav",
        "wav_info_utf8.wav",
        "wav_bitexact_st_48k.wav",
        "wav_info_after_data.wav",
        "wav_info_same_key.wav",
        "wav_info_twice.wav",
        "wav_info_unknown_code.wav",
        "wav_fact_wrong.wav",
        "wav_junk_before_data.wav",
        "wav_data_unaligned.wav",
        "wav_51_s24_8k.wav",
        "wav_61_s16_8k.wav",
        "wav_61_mask0.wav",
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("served");
        let missing = missing_fields(&result, ALL);
        assert!(
            missing.is_empty(),
            "{name}: the gate refuses a served file: {missing:?}"
        );
        let size = std::fs::metadata(&path).expect("size").len();
        let ours = two_spaces(&write_json(&result, ALL, InputFile { filename: name, size }));
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn shapes_not_measured_are_left_to_ffprobe_with_a_reason() {
    for (name, reason) in [
        ("wav_alaw.wav", "uncompressed PCM"),
        ("wav_bext.wav", "bext"),
        ("wav_cut_data.wav", "past the end"),
        ("wav_info_empty.wav", "INFO"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
