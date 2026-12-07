// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! IVF with VP8, VP9 and AV1: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; other
//! timestamps, a slow time base, a frame count or size that disagrees with the file, a first frame that is not a key frame, 4:4:0 and RGB VP9
//! and a damaged AV1 sequence header go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/ivf")
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("golden")
}

/// The goldens keep ffprobe's four-space indentation or two spaces; both sides are compared in two-space form.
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
fn ivf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "av1_64.ivf",
        "ivf_av1_160x120_25fps.ivf",
        "ivf_av1_160x120_30fps.ivf",
        "ivf_av1_64x64_25fps.ivf",
        "ivf_av1_64x64_30fps.ivf",
        "ivf_s21_av1_10bit.ivf",
        "ivf_s21_av1_128x72.ivf",
        "ivf_s21_av1_24fps.ivf",
        "ivf_s21_av1_bt709.ivf",
        "ivf_s21_av1_full_range.ivf",
        "ivf_s21_av1_one_frame.ivf",
        "ivf_s21_vp8_10fps.ivf",
        "ivf_s21_vp8_16x16.ivf",
        "ivf_s21_vp8_2997fps.ivf",
        "ivf_s21_vp8_66x34.ivf",
        "ivf_s21_vp8_one_frame.ivf",
        "ivf_s21_vp8_profile1.ivf",
        "ivf_s21_vp8_profile3.ivf",
        "ivf_s21_vp9_16x16.ivf",
        "ivf_s21_vp9_320x180.ivf",
        "ivf_s21_vp9_420_12bit.ivf",
        "ivf_s21_vp9_422.ivf",
        "ivf_s21_vp9_444_10bit.ivf",
        "ivf_s21_vp9_bt709.ivf",
        "ivf_s21_vp9_full_range.ivf",
        "ivf_s21_vp9_one_frame.ivf",
        "ivf_s21_vp9_unreduced_tb.ivf",
        "ivf_vp8_160x120_25fps.ivf",
        "ivf_vp8_160x120_30fps.ivf",
        "ivf_vp8_64x64_25fps.ivf",
        "ivf_vp8_64x64_30fps.ivf",
        "ivf_vp9_160x120_25fps.ivf",
        "ivf_vp9_160x120_30fps.ivf",
        "ivf_vp9_64x64_25fps.ivf",
        "ivf_vp9_64x64_30fps.ivf",
        "vp8_64.ivf",
        "vp9_64.ivf",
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
        ("ivf_s21_av1_count_too_big.ivf", "fewer frames"),
        ("ivf_s21_av1_damaged_sequence.ivf", "scalability"),
        ("ivf_s21_av1_header_size_differs.ivf", "size is not"),
        ("ivf_s21_vp8_1fps.ivf", "slow time base"),
        ("ivf_s21_vp8_as_vp9.ivf", "first VP9 frame"),
        ("ivf_s21_vp8_cut_half.ivf", "past the end"),
        ("ivf_s21_vp8_slow_tb.ivf", "slow time base"),
        ("ivf_s21_vp8_trailing_junk.ivf", "after the last frame"),
        ("ivf_s21_vp9_440.ivf", "4:4:0"),
        ("ivf_s21_vp9_first_not_key.ivf", "first VP9 frame"),
        ("ivf_s21_vp9_pts_gap.ivf", "timestamps"),
        ("ivf_s21_vp9_rgb.ivf", "RGB"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
